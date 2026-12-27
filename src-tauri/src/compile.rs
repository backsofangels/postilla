//! Turns the article into a PDF with the programs of the MiKTeX installed on the computer, or on
//! macOS, without it, with those of MacTeX.

use std::collections::BTreeMap;
use std::env::{self, consts};
use std::ffi::OsString;
use std::fs::{self, File};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Mutex;
use std::time::SystemTime;

use flate2::read::GzDecoder;
use serde::Serialize;

use crate::project::{Error, MAX_BYTES, read_bounded, relative, resolve, walk};
use crate::synctex::{self, Place};
use crate::tools::{Runner, inside, plain, program, search_path};

/// The only place MacTeX is taken from: a TeX Live on the search path does not compile.
pub const MACTEX: &str = "/Library/TeX/texbin";
const OLDEST_TEXLIVE: u16 = 2023;
const LUALATEX_SETTING: &str = "lualatex";
const MAX_PASSES: usize = 5;
/// The files LaTeX writes for its own next pass.
const PASS_FILES: &[&str] = &["aux", "bbl", "bcf", "ind", "lof", "lot", "nav", "out", "toc"];
/// The name of the files LaTeX writes. A fixed one avoids trouble with spaces and accents.
const OUTPUT: &str = "postilla-output";
/// Remembers what the bibliography was made from.
const BIBLIOGRAPHY_KEY: &str = "bibliography.key";
const MAX_LOG_BYTES: u64 = 4 * 1024 * 1024;
/// shortcut: a project can hold a `.synctex.gz` that unpacks without end, so only this much
/// is read. Raise it if a real document ever has more SyncTeX data.
const MAX_SYNCTEX_BYTES: u64 = 256 * 1024 * 1024;
/// The same, for the compressed file.
const MAX_SYNCTEX_FILE: u64 = 64 * 1024 * 1024;

/// Whether LuaLaTeX was turned on for this computer. Its file is in the config folder of the app.
/// Missing or unreadable means off.
pub fn lualatex_allowed(config: &Path) -> bool {
    fs::read(config.join(LUALATEX_SETTING)).is_ok_and(|value| value == b"on")
}

pub fn allow_lualatex(config: &Path, allow: bool) -> Result<(), Error> {
    let file = config.join(LUALATEX_SETTING);
    if allow {
        fs::create_dir_all(config)?;
        fs::write(file, "on")?;
    } else if let Err(error) = fs::remove_file(file)
        && error.kind() != io::ErrorKind::NotFound
    {
        return Err(error.into());
    }
    Ok(())
}

/// What the user allows. The web side cannot say either of them.
#[derive(Clone, Copy)]
pub struct Allowed<'a> {
    /// Whether the open project may run code, asked when the run starts.
    pub project: &'a dyn Fn() -> bool,
    /// The config folder of the app: whether LuaLaTeX is on is read there when the run starts.
    pub config: &'a Path,
}

/// MiKTeX is told apart by its own control programs, which no other distribution has.
/// shortcut: on Unix a shared folder like /usr/bin could hold these next to the engines of another
/// distribution. Check where each link leads if MiKTeX is ever supported there.
fn is_miktex(folder: &Path) -> bool {
    ["miktex", "initexmf"].iter().all(|name| program(folder, name).is_file())
}

/// The folder of MiKTeX that compiles. Nothing is started to find it, and nothing that is in the
/// project or reached through a relative entry counts.
fn find_miktex(folders: &[PathBuf], root: Option<&Path>) -> Option<PathBuf> {
    let root = match root {
        Some(root) => Some(root.canonicalize().ok()?),
        None => None,
    };
    let usable = |folder: &&PathBuf| {
        folder.is_absolute() && is_miktex(folder) && ["pdflatex", "miktex"].iter().all(|n| runnable(folder, n, root.as_deref()))
    };
    folders.iter().find(usable).cloned()
}

/// The folder whose programs compile: MiKTeX, or on macOS without it a MacTeX recent enough.
/// `os` is `env::consts::OS` and `mactex` is `MACTEX`.
fn find_engine(folders: &[PathBuf], os: &str, mactex: &Path, root: Option<&Path>) -> Option<PathBuf> {
    if let Some(miktex) = find_miktex(folders, root) {
        return Some(miktex);
    }
    let root = match root {
        Some(root) => Some(root.canonicalize().ok()?),
        None => None,
    };
    let usable = os == "macos" && recent_texlive(mactex) && runnable(mactex, "pdflatex", root.as_deref());
    usable.then(|| mactex.to_owned())
}

/// Told without starting anything, by where `folder` really is: `.../texlive/2026/bin/<platform>`.
/// BasicTeX, in `texlive/2026basic`, is left out on purpose: it lacks too many packages.
fn recent_texlive(folder: &Path) -> bool {
    let Ok(real) = folder.canonicalize() else {
        return false;
    };
    let mut parts = real.components().rev().skip(1).map(|part| part.as_os_str().to_str());
    let [bin, year, texlive] = std::array::from_fn(|_| parts.next().flatten());
    let year = year.filter(|y| y.len() == 4).and_then(|y| y.parse::<u16>().ok());
    bin == Some("bin") && texlive == Some("texlive") && year.is_some_and(|y| y >= OLDEST_TEXLIVE)
}

/// There, and not part of the project. `root` is canonical.
fn runnable(folder: &Path, name: &str, root: Option<&Path>) -> bool {
    let file = program(folder, name);
    file.is_file() && root.is_none_or(|root| !inside(&file, root))
}

/// The state, "ready", "other" for a LaTeX that does not compile, or "missing", and the name of the
/// LaTeX it is about: "miktex", "mactex" or, on macOS with neither, "either". Nothing is started.
pub fn miktex_state(folders: &[PathBuf], os: &str, mactex: &Path, root: Option<&Path>) -> (&'static str, &'static str) {
    if let Some(bin) = find_engine(folders, os, mactex, root) {
        return ("ready", if is_miktex(&bin) { "miktex" } else { "mactex" });
    }
    // Apps started from the Finder do not have MacTeX on their PATH.
    let mactex = (os == "macos").then(|| mactex.to_owned());
    let root = root.and_then(|root| root.canonicalize().ok());
    let other = folders.iter().chain(&mactex).any(|folder| {
        folder.is_absolute() && !is_miktex(folder) && runnable(folder, "pdflatex", root.as_deref())
    });
    (if other { "other" } else { "missing" }, if os == "macos" { "either" } else { "miktex" })
}

/// Where the programs look for those they start by name: their own folder first.
fn child_path(bin: &Path, folders: &[PathBuf], root: &Path) -> Vec<PathBuf> {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_owned());
    // On Windows a TeX folder holds nothing else, so another distribution is left out entirely:
    // MiKTeX must not borrow from it a program it lacks. On Unix that could drop /usr/bin.
    let other_tex = |folder: &Path| {
        cfg!(windows) && !is_miktex(folder) && ["pdflatex", "kpsewhich"].iter().any(|n| program(folder, n).is_file())
    };
    let rest = folders.iter().filter(|f| f.is_absolute() && !inside(f, &root) && !other_tex(f));
    [bin.to_owned()].into_iter().chain(rest.cloned()).collect()
}

fn source(file: &Path) -> String {
    // Lossy is fine here: this text is only searched, never written back.
    // A project is read before it is trusted: a huge file counts as empty.
    let text = String::from_utf8_lossy(&read_bounded(file, MAX_BYTES).unwrap_or_default()).into_owned();
    // A BOM would hide what is on the first line.
    text.strip_prefix('\u{feff}').map(str::to_owned).unwrap_or(text)
}

/// A name that a command line could read as an option or as a command is refused.
pub(crate) fn is_main(file: &Path) -> bool {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    file.extension().is_some_and(|e| e.eq_ignore_ascii_case("tex"))
        && !name.starts_with('-')
        && !name.contains(['"', '\\', '$', '`', '&', '|', ';', '<', '>', '%'])
        && source(file).lines().any(|line| line.trim_start().starts_with("\\documentclass"))
}

/// Whether `source` names `file` between braces, as `\\input`, `\\include` and `\\bibliography` do.
fn mentions(source: &str, file: &Path) -> bool {
    let wanted = file.with_extension("").to_string_lossy().replace('\\', "/");
    source.split('{').skip(1).filter_map(|rest| rest.split_once('}')).any(|(names, _)| {
        names.split(',').any(|name| {
            let name = name.trim().trim_start_matches("./");
            name == wanted || name.rsplit_once('.').is_some_and(|(stem, _)| stem == wanted)
        })
    })
}

/// The value of a `% !TEX key = value` comment, which other LaTeX editors already use.
/// Only the keys ignore case: the value can be a path.
fn magic<'a>(source: &'a str, keys: &[&str]) -> Option<&'a str> {
    source.trim_start_matches('\u{feff}').lines().take(20).find_map(|line| {
        let comment = line.trim_start().strip_prefix('%')?.trim_start();
        let tag = comment.get(..4)?;
        let (key, value) = comment[4..].split_once('=')?;
        let wanted = tag.eq_ignore_ascii_case("!tex") && keys.iter().any(|k| key.trim().eq_ignore_ascii_case(k));
        wanted.then(|| value.trim())
    })
}

/// The document named by `% !TEX root` in the open file, relative to its folder. One step only.
fn declared_main(root: &Path, current: &Path) -> Option<PathBuf> {
    let value = magic(&source(current), &["root"])?.replace('\\', "/");
    // Even looking up `\\server` or `C:x` reaches outside the project, so this comes first.
    let relative = |c| matches!(c, Component::Normal(_) | Component::CurDir | Component::ParentDir);
    if !Path::new(&value).components().all(relative) {
        return None;
    }
    let folder = current.parent()?.strip_prefix(root).ok()?;
    let main = resolve(root, folder.join(value).to_str()?).ok()?;
    is_main(&main).then_some(main)
}

/// The document to compile while the user edits `path`: the one the file names, or that file if it
/// is a whole document, otherwise one in the closest folder above it. With several there, the best
/// is the one that uses the file, then the one already `shown`, then `main.tex`.
fn find_main(root: &Path, path: &str, shown: &str) -> Result<PathBuf, Error> {
    let current = resolve(root, path)?;
    if let Some(main) = declared_main(root, &current) {
        return Ok(main);
    }
    if is_main(&current) {
        return Ok(current);
    }
    for folder in current.ancestors().skip(1).take_while(|folder| folder.starts_with(root)) {
        let mut mains: Vec<_> =
            fs::read_dir(folder)?.flatten().map(|item| item.path()).filter(|p| is_main(p)).collect();
        let inside = current.strip_prefix(folder).unwrap_or(&current);
        mains.sort_by_cached_key(|p| {
            let is_shown = relative(root, p).is_ok_and(|p| p == shown);
            (!mentions(&source(p), inside), !is_shown, p.file_stem() != Some("main".as_ref()), p.clone())
        });
        if let Some(main) = mains.into_iter().next() {
            return Ok(main);
        }
    }
    Err(Error::NoMain)
}

/// The program the main file asks for, from a closed list: it becomes a command.
fn requested_program(source: &str) -> &'static str {
    match magic(source, &["program", "ts-program"]).map(str::to_ascii_lowercase).as_deref() {
        Some("xelatex") => "xelatex",
        Some("lualatex") => "lualatex",
        _ => "pdflatex",
    }
}

/// `\include` writes next to the included file, so the build folder needs the same folders.
fn mirror_folders(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for item in fs::read_dir(from)?.flatten() {
        let hidden = item.file_name().to_string_lossy().starts_with('.');
        // file_type does not follow links, so this always ends.
        if !hidden && item.file_type()?.is_dir() {
            mirror_folders(&item.path(), &to.join(item.file_name()))?;
        }
    }
    Ok(())
}

fn hash(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// When these files stop changing, the PDF is final.
fn fingerprint(out: &Path) -> BTreeMap<PathBuf, u64> {
    let mut found = BTreeMap::new();
    walk(out, &mut |file| {
        let extension = file.extension().unwrap_or_default().to_string_lossy();
        if PASS_FILES.contains(&&*extension) {
            found.insert(file.to_owned(), hash(fs::read(file).unwrap_or_default()));
        }
    });
    found
}

/// An interrupted run, or a mistake now corrected, can leave text that LaTeX cannot read back.
fn clean(out: &Path) {
    for file in fingerprint(out).keys() {
        let _ = fs::remove_file(file);
    }
    let _ = fs::remove_file(out.join(BIBLIOGRAPHY_KEY));
}

fn modified(file: &Path) -> Option<SystemTime> {
    fs::metadata(file).and_then(|data| data.modified()).ok()
}

/// Changes when the article cites something else, or when a `.bib` file changes.
fn bibliography_key(job: &Job, biber: bool) -> String {
    let mut parts = Vec::new();
    if biber {
        // Written by LaTeX itself: whole, or a change past a limit would be missed.
        parts.push(format!("{:x}", hash(fs::read(job.out.join(OUTPUT).with_added_extension("bcf")).unwrap_or_default())));
    } else {
        walk(&job.out, &mut |file| {
            if file.extension().is_some_and(|e| e == "aux") {
                let text = source(file);
                let used = |line: &&str| line.starts_with("\\citation") || line.starts_with("\\bib");
                parts.extend(text.lines().filter(used).map(str::to_owned));
            }
        });
    }
    walk(job.root, &mut |file| {
        if file.extension().is_some_and(|e| e.eq_ignore_ascii_case("bib")) {
            parts.push(format!("{file:?} {:?}", modified(file)));
        }
    });
    format!("{:016x}", hash(parts))
}

fn read_log(file: &Path) -> String {
    let mut bytes = Vec::new();
    if let Ok(file) = File::open(file) {
        let _ = file.take(MAX_LOG_BYTES).read_to_end(&mut bytes);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[derive(Debug, Serialize)]
pub struct Outcome {
    /// The compiled document, relative to the project.
    main: String,
    ok: bool,
    /// Whether this run wrote a PDF, which can also happen with errors.
    pdf: bool,
    /// A program this article needs and the computer does not have.
    missing_tool: Option<&'static str>,
    log: String,
    /// Nothing ran: the user has not said that the project can be trusted.
    needs_permission: bool,
    /// Nothing ran: the article asks for LuaLaTeX, which is off.
    lualatex_off: bool,
}

/// A line of a file of the project.
#[derive(Debug, PartialEq, Serialize)]
pub struct Source {
    /// Relative to the project.
    pub path: String,
    pub line: usize,
}

/// Runs one compilation at a time and can stop it.
#[derive(Default)]
pub struct Compiler {
    turn: Mutex<()>,
    process: Runner,
    /// The last PDF written, the folder of its main file and the name of that file.
    pdf: Mutex<Option<(PathBuf, PathBuf, String)>>,
    /// What belongs to the PDF on screen: a later compilation changes the files, not this.
    shown: Mutex<Shown>,
}

#[derive(Default)]
struct Shown {
    /// The folder of the main file, which SyncTeX names start from.
    folder: PathBuf,
    /// The compressed SyncTeX data, empty if there is none.
    synctex: Vec<u8>,
    /// The name of the main file.
    main: String,
    /// The PDF itself, empty if none was shown yet.
    pdf: Vec<u8>,
}

impl Shown {
    fn data(&self) -> impl BufRead {
        BufReader::new(GzDecoder::new(self.synctex.as_slice()).take(MAX_SYNCTEX_BYTES))
    }
}

/// The project file that SyncTeX data calls `name`, if there is one.
fn synctex_file(root: &Path, folder: &Path, name: &str) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    // By its words only, so that a network name is never looked at: `resolve` does the rest.
    let full = plain(&folder.join(name));
    let file = resolve(root, full.strip_prefix(plain(root)).ok()?.to_str()?).ok()?;
    file.is_file().then_some(file)
}

/// Where a document is and where its build files go: never inside the user's project.
struct Job<'a> {
    root: &'a Path,
    /// The folder of MiKTeX or MacTeX that every program comes from.
    bin: PathBuf,
    /// The search path those programs get.
    path: OsString,
    folder: PathBuf,
    name: String,
    out: PathBuf,
}

impl Compiler {
    pub fn main_file(root: &Path, path: &str, shown: &str) -> Result<String, Error> {
        relative(root, &find_main(root, path, shown)?)
    }

    pub fn compile(
        &self,
        root: &Path,
        path: &str,
        shown: &str,
        allowed: Allowed<'_>,
        cache: &Path,
    ) -> Result<Outcome, Error> {
        self.compile_with(&search_path(), root, path, shown, allowed, cache)
    }

    fn compile_with(
        &self,
        folders: &[PathBuf],
        root: &Path,
        path: &str,
        shown: &str,
        allowed: Allowed<'_>,
        cache: &Path,
    ) -> Result<Outcome, Error> {
        let _turn = self.turn.lock().unwrap();
        self.process.start();
        let main = find_main(root, path, shown)?;
        let bin = find_engine(folders, consts::OS, Path::new(MACTEX), Some(root)).ok_or(Error::NoEngine)?;
        let requested = requested_program(&source(&main));
        // LuaLaTeX lets a document run code. Compiling a project runs what it says, so before the
        // yes of the user nothing starts.
        // Read after `start`, as the permission of the project: whoever takes one away does it and then stops,
        // so one of the two is seen.
        let lualatex_off = requested == "lualatex" && !lualatex_allowed(allowed.config);
        let trusted = (allowed.project)();
        if lualatex_off || !trusted {
            return Ok(Outcome {
                main: relative(root, &main)?,
                ok: false,
                pdf: false,
                missing_tool: None,
                log: String::new(),
                needs_permission: !lualatex_off,
                lualatex_off,
            });
        }
        let folder = main.parent().ok_or(Error::Io)?;
        let text = |part: Option<&std::ffi::OsStr>| part.and_then(|p| p.to_str()).map(str::to_owned);
        let job = Job {
            root,
            path: env::join_paths(child_path(&bin, folders, root)).map_err(|_| Error::Io)?,
            bin,
            folder: plain(folder),
            name: text(main.file_name()).ok_or(Error::Io)?,
            // One folder for each program: they cannot read each other's pass files.
            out: plain(cache).join(format!("{:016x}", hash((&main, requested)))),
        };
        mirror_folders(folder, &job.out)?;

        let pdf = job.out.join(OUTPUT).with_added_extension("pdf");
        let before = modified(&pdf);
        let result = self.run_latex(&job, requested);
        if let Err(Error::Stopped) = result {
            clean(&job.out);
        }
        let (ok, missing_tool, log) = result?;
        let written = modified(&pdf).is_some_and(|now| Some(now) != before);
        *self.pdf.lock().unwrap() = pdf.is_file().then(|| (pdf, job.folder.clone(), job.name.clone()));
        let main = relative(root, &main)?;
        Ok(Outcome { main, ok, pdf: written, missing_tool, log, needs_permission: false, lualatex_off: false })
    }

    pub fn read_pdf(&self) -> Result<Vec<u8>, Error> {
        let (pdf, folder, main) = self.pdf.lock().unwrap().clone().ok_or(Error::Missing)?;
        let bytes = fs::read(&pdf)?;
        // Without SyncTeX data the PDF is shown all the same.
        let synctex = read_bounded(&pdf.with_extension("synctex.gz"), MAX_SYNCTEX_FILE).unwrap_or_default();
        *self.shown.lock().unwrap() = Shown { folder, synctex, main, pdf: bytes.clone() };
        Ok(bytes)
    }

    /// The PDF that `read_pdf` gave last, with the name to save it as.
    pub fn shown_pdf(&self) -> Result<(String, Vec<u8>), Error> {
        let shown = self.shown.lock().unwrap();
        if shown.pdf.is_empty() {
            return Err(Error::Missing);
        }
        let name = Path::new(&shown.main).with_extension("pdf").to_string_lossy().into_owned();
        Ok((name, shown.pdf.clone()))
    }

    /// Where line `line` of `path` is in the PDF that `read_pdf` gave last.
    pub fn find_in_pdf(&self, root: &Path, path: &str, line: usize) -> Result<Option<Place>, Error> {
        let file = resolve(root, path)?;
        let shown = self.shown.lock().unwrap();
        let is_file = |name: &str| synctex_file(root, &shown.folder, name).as_ref() == Some(&file);
        Ok(synctex::find(shown.data(), is_file, line))
    }

    /// The source of what is at that point of the PDF that `read_pdf` gave last. Nothing for what the
    /// user did not write: files of packages or of LaTeX itself, and hidden ones.
    pub fn find_in_source(&self, root: &Path, page: usize, x: f64, y: f64) -> Option<Source> {
        let shown = self.shown.lock().unwrap();
        let (name, line) = synctex::find_source(shown.data(), page, x, y)?;
        let file = synctex_file(root, &shown.folder, &name)?;
        let path = relative(root, &file).ok()?;
        let extension = file.extension().unwrap_or_default();
        let generated = PASS_FILES.iter().any(|e| extension.eq_ignore_ascii_case(e));
        let hidden = path.split('/').any(|part| part.starts_with('.'));
        (!generated && !hidden).then_some(Source { path, line })
    }

    pub fn stop(&self) {
        self.process.stop();
    }

    fn run(&self, command: &mut Command, job: &Job) -> Result<Output, Error> {
        self.process.run(prepare(command).env("PATH", &job.path))
    }

    /// Repeats LaTeX until its own files stop changing, with the bibliography and index in between.
    /// shortcut: no glossaries and no latexmkrc, use latexmk when an article needs them.
    fn run_latex(
        &self,
        job: &Job,
        latex: &'static str,
    ) -> Result<(bool, Option<&'static str>, String), Error> {
        let file = |extension: &str| job.out.join(format!("{OUTPUT}.{extension}"));
        let mut before = fingerprint(&job.out);
        let mut missing_tool = None;
        let mut ok = false;
        let mut cleaned = false;
        for _ in 0..MAX_PASSES {
            let started = SystemTime::now();
            let mut command = latex_command(job, latex);
            ok = match self.run(&mut command, job) {
                Err(Error::Missing) => return Ok((false, Some(latex), String::new())),
                result => result?.status.success(),
            };
            let written = |extension| modified(&file(extension)).is_some_and(|time| time >= started);
            if latex == "xelatex" && written("xdv") {
                match self.run_driver(job) {
                    Err(Error::Missing) => return Ok((false, Some("xdvipdfmx"), String::new())),
                    Ok(Some(said)) => {
                        // The first text is matched by `src/problems.ts`.
                        let why = if about_postscript(&said) {
                            "\n! Postilla: EPS/PS figures are not converted"
                        } else {
                            "\n! Postilla: the PDF was not written"
                        };
                        return Ok((false, None, read_log(&file("log")) + why));
                    }
                    result => _ = result?,
                }
            }
            if !ok {
                // An error inside a pass file is not in the user's text: start again without them.
                let log = read_log(&file("log"));
                if !cleaned && PASS_FILES.iter().any(|e| log.contains(&format!(".{e}:"))) {
                    clean(&job.out);
                    before.clear();
                    cleaned = true;
                    continue;
                }
                // With a PDF the mistake is a small one: the rest of the article deserves its citations.
                if !written("pdf") {
                    break;
                }
            }

            // A .bcf left by an earlier version of the article does not count.
            let biber = written("bcf");
            if biber || source(&file("aux")).contains("\\bibdata") {
                let key = bibliography_key(job, biber);
                let key_file = job.out.join(BIBLIOGRAPHY_KEY);
                if !file("bbl").is_file() || source(&key_file) != key {
                    missing_tool = self.run_tool(if biber { "biber" } else { "bibtex" }, job)?;
                    fs::write(key_file, key)?;
                }
            }
            if fs::metadata(file("idx")).is_ok_and(|idx| idx.len() > 0) {
                missing_tool = missing_tool.or(self.run_tool("makeindex", job)?);
            }

            let after = fingerprint(&job.out);
            if after == before {
                break;
            }
            before = after;
        }
        Ok((ok, missing_tool, read_log(&file("log")) + "\n" + &read_log(&file("blg"))))
    }

    /// `None` when the PDF was written, else what the converter said.
    fn run_driver(&self, job: &Job) -> Result<Option<String>, Error> {
        let output = self.process.run(driver(job).arg("-q"))?;
        Ok((!output.status.success()).then(|| String::from_utf8_lossy(&output.stderr).into_owned()))
    }

    /// Runs in the build folder, but also looks for files in the project. A failure shows in its log.
    fn run_tool(
        &self,
        tool: &'static str,
        job: &Job,
    ) -> Result<Option<&'static str>, Error> {
        let mut folders = joined("", &job.folder);
        // The empty last entry means "then the usual places".
        folders.push(if cfg!(windows) { ";" } else { ":" });
        let mut command = Command::new(program(&job.bin, tool));
        command.env("BIBINPUTS", &folders).env("BSTINPUTS", &folders);
        if tool == "biber" {
            // Biber is Perl, which looks for `kpsewhich` in the current directory first: never one where LaTeX writes.
            command.current_dir(&job.bin).arg("--input-directory").arg(&job.out).arg("--output-directory").arg(&job.out);
        } else {
            command.current_dir(&job.out);
        }
        command.arg(OUTPUT);
        match self.run(&mut command, job) {
            Err(Error::Missing) => Ok(Some(tool)),
            result => result.map(|_| None),
        }
    }
}

/// One pass of LaTeX.
fn latex_command(job: &Job, latex: &str) -> Command {
    let mut command = Command::new(program(&job.bin, latex));
    // Lets MiKTeX fetch missing packages by itself. TeX Live does not know the option.
    if is_miktex(&job.bin) {
        command.arg("--enable-installer");
    }
    // Always said, so no setting of the computer lets a document start a program. That also keeps
    // EPS figures from being converted: the Ghostscript of MiKTeX is vulnerable.
    command.arg("--disable-write18");
    command.args(["-interaction=nonstopmode", "-file-line-error", "-synctex=1"]);
    // XeTeX would start the PDF driver by itself, see `run_driver`.
    if latex == "xelatex" {
        command.arg("-no-pdf");
    }
    command.arg(format!("-jobname={OUTPUT}"));
    command.arg(joined("-output-directory=", &job.out)).arg(&job.name).current_dir(&job.folder);
    command
}

/// Turns what XeTeX wrote into the PDF, with the converter chosen by Postilla and by its full path.
fn driver(job: &Job) -> Command {
    let mut command = Command::new(program(&job.bin, "xdvipdfmx"));
    if is_miktex(&job.bin) {
        command.arg("--miktex-enable-installer");
    }
    // The command that would turn PostScript into PDF does not exist, and it is said here so that
    // no configuration file can choose another one.
    command.args(["-E", "-D", "\"/postilla-disabled/ghostscript\""]);
    command.arg("-o").arg(job.out.join(OUTPUT).with_added_extension("pdf"));
    command.arg(job.out.join(OUTPUT).with_added_extension("xdv")).current_dir(&job.folder);
    // Also no search path, should something start Ghostscript by name.
    prepare(&mut command).env("PATH", "/postilla-disabled");
    command
}

/// Whether the converter stopped at a figure or a command that needs Ghostscript.
fn about_postscript(said: &str) -> bool {
    said.lines().any(|line| {
        let line = line.to_ascii_lowercase();
        line.contains("pstricks")
            || line.contains("image inclusion failed") && (line.contains(".eps\"") || line.contains(".ps\""))
    })
}

fn joined(prefix: &str, path: &Path) -> OsString {
    let mut text = OsString::from(prefix);
    text.push(path);
    text
}

fn prepare(command: &mut Command) -> &mut Command {
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    // Keeps messages on one line in the log.
    command.env("max_print_line", "1000");
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env::consts::EXE_SUFFIX;
    use tempfile::TempDir;

    const DOCUMENT: &str = "\\documentclass{article}\n\\begin{document}x\\end{document}\n";

    fn project(files: &[(&str, &str)]) -> (TempDir, PathBuf) {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("Tesi perché no");
        fs::create_dir(&root).unwrap();
        for (path, text) in files {
            let file = root.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        let root = root.canonicalize().unwrap();
        (temp, root)
    }

    #[test]
    fn finds_the_document_to_compile() {
        let (_temp, root) = project(&[
            ("altro.tex", DOCUMENT),
            ("main.tex", DOCUMENT),
            ("capitoli/metodo.tex", "Metodo"),
            ("poster/poster.tex", DOCUMENT),
            ("poster/parti/testo.tex", "% \\documentclass{article}"),
        ]);
        let main = |path| Compiler::main_file(&root, path, "").unwrap();
        assert_eq!(main("altro.tex"), "altro.tex");
        assert_eq!(main("capitoli/metodo.tex"), "main.tex");
        assert_eq!(main("poster/parti/testo.tex"), "poster/poster.tex");
    }

    #[test]
    fn chooses_among_several_documents() {
        let paper = "\\documentclass{article}\\begin{document}\\input{./parti/intro.tex}\\bibliography{a, refs}";
        let (_temp, root) = project(&[
            ("cover.tex", DOCUMENT),
            ("paper.tex", paper),
            ("parti/intro.tex", ""),
            ("parti/dentro-intro.tex", ""),
            ("refs.bib", ""),
        ]);
        let main = |path, shown| Compiler::main_file(&root, path, shown).unwrap();
        assert_eq!(main("parti/intro.tex", "cover.tex"), "paper.tex");
        assert_eq!(main("refs.bib", ""), "paper.tex");
        assert_eq!(main("parti/dentro-intro.tex", "paper.tex"), "paper.tex");
        assert_eq!(main("parti/dentro-intro.tex", ""), "cover.tex");
        assert_eq!(main("cover.tex", "paper.tex"), "cover.tex");
    }

    #[test]
    fn never_compiles_a_name_that_looks_like_an_option() {
        let (_temp, root) = project(&[("-shell-escape.tex", DOCUMENT), ("a&b.tex", DOCUMENT), ("note.txt", "")]);
        assert_eq!(Compiler::main_file(&root, "note.txt", ""), Err(Error::NoMain));
        assert_eq!(Compiler::main_file(&root, "-shell-escape.tex", ""), Err(Error::NoMain));
    }

    #[test]
    fn reads_the_requested_program() {
        assert_eq!(requested_program("% !TEX program = XeLaTeX\n"), "xelatex");
        assert_eq!(requested_program("%!tex TS-Program=LuaLaTeX\r\n"), "lualatex");
        assert_eq!(requested_program("\u{feff}% !TEX program = xelatex\n"), "xelatex");
        for value in ["xelatex -shell-escape", "../evil", "/usr/bin/xelatex", r"C:\tex\xelatex.exe"] {
            assert_eq!(requested_program(&format!("% !TEX program = {value}\n")), "pdflatex", "{value}");
        }
        assert_eq!(requested_program(DOCUMENT), "pdflatex");
        let line_20 = format!("{}% !TEX program = xelatex\n", "\n".repeat(19));
        assert_eq!(requested_program(&line_20), "xelatex");
        assert_eq!(requested_program(&format!("\n{line_20}")), "pdflatex");
        // Accents where the tag should be, and a path that keeps its case.
        assert_eq!(magic("% èèè = x\n%!TeX ROOT = ../Tesi È.tex \n", &["root"]), Some("../Tesi È.tex"));
    }

    #[test]
    fn follows_the_root_comment() {
        let root_is = |value: &str| format!("% !TEX root = {value}\n");
        let subfile = "% !TEX root = ../Tesi perché no.tex\n\\documentclass[../main]{subfiles}\n";
        let (temp, root) = project(&[
            ("main.tex", DOCUMENT),
            ("Tesi perché no.tex", DOCUMENT),
            ("note.tex", "Note"),
            ("capitoli/uno.tex", &root_is("../Tesi perché no.tex")),
            ("capitoli/due.tex", "\u{feff}%!TeX ROOT = ..\\Tesi perché no.tex\n"),
            ("parti/sub.tex", subfile),
            ("capitoli/manca.tex", &root_is("../manca.tex")),
            ("capitoli/fuori.tex", &root_is("../../fuori.tex")),
            ("capitoli/server.tex", &root_is(r"\\server\x\main.tex")),
            ("capitoli/disco.tex", &root_is("C:x")),
            ("capitoli/assoluto.tex", &root_is("/main.tex")),
            ("capitoli/nota.tex", &root_is("../note.tex")),
            ("solo.tex", &format!("{}{DOCUMENT}", root_is("solo.tex"))),
        ]);
        fs::write(temp.path().join("fuori.tex"), DOCUMENT).unwrap();
        let main = |path: &str| Compiler::main_file(&root, path, "").unwrap();
        assert_eq!(main("parti/sub.tex"), "Tesi perché no.tex");
        for name in ["uno", "due"] {
            assert_eq!(main(&format!("capitoli/{name}.tex")), "Tesi perché no.tex", "{name}");
        }
        for name in ["manca", "fuori", "server", "disco", "assoluto", "nota"] {
            assert_eq!(main(&format!("capitoli/{name}.tex")), "main.tex", "{name}");
        }
        assert_eq!(main("solo.tex"), "solo.tex");
    }

    fn yes() -> bool {
        true
    }

    fn no() -> bool {
        false
    }

    fn allowed(project: bool, config: &Path) -> Allowed<'_> {
        Allowed { project: if project { &yes } else { &no }, config }
    }

    fn lualatex_on() -> TempDir {
        let config = tempfile::tempdir().unwrap();
        allow_lualatex(config.path(), true).unwrap();
        config
    }

    #[test]
    fn keeps_lualatex_off_until_turned_on() {
        let (temp, _) = project(&[]);
        let config = temp.path().join("config");
        assert!(!lualatex_allowed(&config));
        assert_eq!(allow_lualatex(&config, false), Ok(()));
        allow_lualatex(&config, true).unwrap();
        assert!(lualatex_allowed(&config));
        fs::write(config.join(LUALATEX_SETTING), "yes").unwrap();
        assert!(!lualatex_allowed(&config));
        allow_lualatex(&config, false).unwrap();
        assert!(!lualatex_allowed(&config));
        fs::create_dir(config.join(LUALATEX_SETTING)).unwrap();
        assert!(!lualatex_allowed(&config));

        // Empty programs stand for MiKTeX, without LuaLaTeX: nothing is started.
        let tools = ["miktex", "initexmf", "pdflatex"].map(|n| format!("bin/{n}{EXE_SUFFIX}"));
        let (_temp, installed) = project(&tools.each_ref().map(|name| (name.as_str(), "")));
        let folders = [installed.join("bin")];
        let lua = format!("%!tex TS-Program = LuaLaTeX\n{DOCUMENT}");
        // A copy of the setting inside the project counts for nothing.
        let chapter = "% !TEX root = ../main.tex\n";
        let (_temp2, root) = project(&[("main.tex", &lua), ("parti/uno.tex", chapter), (LUALATEX_SETTING, "on")]);
        let cache = temp.path().join("cache");
        let empty = temp.path().join("empty");
        let off = allowed(true, &empty);
        for path in ["main.tex", "parti/uno.tex"] {
            let outcome = Compiler::default().compile_with(&folders, &root, path, "", off, &cache).unwrap();
            assert!(outcome.lualatex_off && !outcome.ok && !outcome.needs_permission, "{outcome:?}");
            assert!(outcome.missing_tool.is_none() && !cache.exists(), "{outcome:?}");
        }
        // Turned on, it is the program that gets looked for.
        let on = lualatex_on();
        let compiler = Compiler::default();
        let run = || compiler.compile_with(&folders, &root, "main.tex", "", allowed(true, on.path()), &cache);
        assert_eq!(run().unwrap().missing_tool, Some("lualatex"));
        // Turned off while this run waits for its turn.
        std::thread::scope(|scope| {
            let turn = compiler.turn.lock().unwrap();
            let waiting = scope.spawn(run);
            allow_lualatex(on.path(), false).unwrap();
            drop(turn);
            assert!(waiting.join().unwrap().unwrap().lualatex_off);
        });
    }

    #[test]
    fn does_nothing_without_trust() {
        // Empty programs: had one of them been started, `compile` would fail.
        let tools = ["miktex", "initexmf", "pdflatex", "lualatex", "xelatex", "bibtex", "biber"];
        let tools = tools.map(|n| format!("bin/{n}{EXE_SUFFIX}"));
        let programs: Vec<_> = tools.iter().map(|name| (name.as_str(), "")).collect();
        let (temp, installed) = project(&programs);
        let cache = temp.path().join("cache");
        let on = lualatex_on();
        let lua = format!("% !TEX program = lualatex\n{DOCUMENT}");
        for text in [DOCUMENT, lua.as_str()] {
            let (_temp, root) = project(&[("parti/main.tex", text), ("old.pdf", "uno")]);
            let compiler = Compiler::default();
            *compiler.pdf.lock().unwrap() = Some((root.join("old.pdf"), plain(&root), "old.tex".into()));
            let folders = [installed.join("bin")];
            let refused = compiler.compile_with(&folders, &root, "parti/main.tex", "", allowed(false, on.path()), &cache).unwrap();
            assert!(refused.needs_permission && !refused.ok && !refused.pdf, "{refused:?}");
            assert!(refused.log.is_empty() && refused.missing_tool.is_none(), "{refused:?}");
            assert_eq!(refused.main, "parti/main.tex");
            assert_eq!(compiler.read_pdf().unwrap(), b"uno");
            let mut found = Vec::new();
            walk(&root, &mut |file| found.push(file.to_owned()));
            assert_eq!(found.len(), 2, "{found:?}");
            assert!(!cache.exists());
        }
    }

    #[test]
    fn a_queued_run_reads_the_permission_when_its_turn_comes() {
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        let tools = ["miktex", "initexmf", "pdflatex"].map(|n| format!("bin/{n}{EXE_SUFFIX}"));
        let programs: Vec<_> = tools.iter().map(|name| (name.as_str(), "")).collect();
        let (temp, installed) = project(&programs);
        let (_temp, root) = project(&[("main.tex", DOCUMENT)]);
        let (compiler, folders) = (Compiler::default(), [installed.join("bin")]);
        let (trusted, asked) = (AtomicBool::new(true), AtomicBool::new(false));
        std::thread::scope(|scope| {
            let turn = compiler.turn.lock().unwrap();
            let run = scope.spawn(|| {
                let project = || {
                    asked.store(true, SeqCst);
                    trusted.load(SeqCst)
                };
                let allowed = Allowed { project: &project, config: temp.path() };
                compiler.compile_with(&folders, &root, "main.tex", "", allowed, &temp.path().join("cache")).unwrap()
            });
            std::thread::sleep(std::time::Duration::from_millis(200));
            assert!(!asked.load(SeqCst));
            trusted.store(false, SeqCst);
            drop(turn);
            assert!(run.join().unwrap().needs_permission);
        });
    }

    #[test]
    fn tells_a_postscript_failure_from_the_others() {
        assert!(about_postscript("xdvipdfmx:fatal: Image inclusion failed for \"Fig.EPS\" (page=1)."));
        assert!(!about_postscript("xdvipdfmx:fatal: Image inclusion failed for \"a.png\" (page=1)."));
        assert!(!about_postscript("xdvipdfmx:fatal: Unable to open \"steps.pdf\"."));
    }

    const EPS: &str = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 10 10\n0 0 moveto 10 10 lineto stroke\n%%EOF\n";

    /// No engine may start Ghostscript.
    #[test]
    #[ignore = "needs MiKTeX with XeLaTeX and LuaLaTeX"]
    fn never_converts_postscript() {
        let figure = "\\documentclass{article}\n\\usepackage{graphicx}\n\\begin{document}\\includegraphics{fig.eps}x\\end{document}\n";
        let cases = ["pdflatex", "lualatex", "xelatex"].map(|latex| (latex, figure));
        for (latex, text) in cases {
            // Stands for a Ghostscript launcher planted in the project.
            let fake = "@echo off\r\necho x> started\r\n";
            let (temp, root) = project(&[("main.tex", text), ("fig.eps", EPS), ("rungs.bat", fake)]);
            let job = job(&root, &temp.path().join("out"));
            let (ok, missing, log) = Compiler::default().run_latex(&job, latex).unwrap();
            assert_eq!((ok, missing), (false, None), "{latex} {log}");
            assert!(!job.out.join("fig-eps-converted-to.pdf").exists(), "{latex}");
            assert!(!root.join("fig-eps-converted-to.pdf").exists() && !root.join("started").exists(), "{latex}");
            if latex != "xelatex" {
                continue;
            }
            assert!(log.contains("Postilla: EPS/PS figures are not converted"), "{log}");
            // A configuration brought by the project must not choose the command either.
            for name in ["dvipdfmx.cfg", "dvipdfmx.win.cfg"] {
                fs::write(root.join(name), "D \"postilla-cfg %i %o\"\n").unwrap();
            }
            let started = |command: &mut Command| {
                let said = String::from_utf8_lossy(&command.arg("-v").output().unwrap().stderr).into_owned();
                said.lines().filter(|line| line.contains("via command")).map(str::to_owned).collect::<Vec<_>>()
            };
            // `-v` says every command before it is started.
            let commands = started(&mut driver(&job));
            assert!(!commands.is_empty() && commands.iter().all(|c| c.contains("-->\"/postilla-disabled/")), "{commands:?}");
            // Without the protections the same document does reach Ghostscript.
            let mut open = Command::new(program(&job.bin, "xdvipdfmx"));
            open.arg("-o").arg(job.out.join("open.pdf")).arg(job.out.join(OUTPUT).with_added_extension("xdv"));
            fs::remove_file(root.join("dvipdfmx.cfg")).unwrap();
            fs::remove_file(root.join("dvipdfmx.win.cfg")).unwrap();
            let commands = started(open.current_dir(&root));
            // Only a failed command is said: the figure shows it ran by being converted.
            let converted = job.out.join("open.pdf").is_file();
            assert!(converted || commands.iter().any(|c| c.contains("mgs")), "{commands:?}");
        }
    }

    fn builds_and_finds_lines(latex: &'static str) {
        let (temp, root) = project(ARTICLE);
        let article = job(&root, &temp.path().join("Niccolò Rossi"));
        let compiler = Compiler::default();
        let (ok, missing, log) = compiler.run_latex(&article, latex).unwrap();
        assert!(ok && missing.is_none() && !log.contains("undefined"), "{log}");

        let files = long_article();
        let (temp, root) = project(&files.iter().map(|(p, t)| (*p, t.as_str())).collect::<Vec<_>>());
        let job = job(&root, &temp.path().join("Niccolò Rossi"));
        let (ok, _, log) = compiler.run_latex(&job, latex).unwrap();
        assert!(ok && log.contains("MiKTeX"), "{log}");
        check_places(&compiler, &job);
    }

    #[test]
    #[ignore = "needs MiKTeX with XeLaTeX"]
    fn xelatex_finds_lines() {
        builds_and_finds_lines("xelatex");
    }

    #[test]
    #[ignore = "needs MiKTeX with LuaLaTeX"]
    fn lualatex_finds_lines() {
        builds_and_finds_lines("lualatex");
    }

    #[test]
    #[ignore = "needs MiKTeX with XeLaTeX and LuaLaTeX"]
    fn changes_program_on_the_same_document() {
        let (temp, root) = project(&[("main.tex", DOCUMENT)]);
        let cache = temp.path().join("cache");
        let compiler = Compiler::default();
        for latex in ["pdflatex", "xelatex", "lualatex", "pdflatex"] {
            fs::write(root.join("main.tex"), format!("% !TEX program = {latex}\n{DOCUMENT}")).unwrap();
            let on = lualatex_on();
            let outcome = compiler.compile(&root, "main.tex", "", allowed(true, on.path()), &cache).unwrap();
            let banner = match latex {
                "xelatex" => "This is XeTeX",
                "lualatex" => "This is LuaHBTeX",
                _ => "This is pdfTeX",
            };
            let log = &outcome.log;
            assert!(outcome.ok && outcome.pdf && log.contains(banner) && log.contains("MiKTeX"), "{log}");
        }
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 3);
    }

    /// Empty files stand for the programs: nothing here is started.
    #[test]
    fn chooses_only_miktex_outside_the_project() {
        let fake = |folder: &str, names: &[&str]| -> Vec<String> {
            names.iter().map(|name| format!("{folder}/{name}{EXE_SUFFIX}")).collect()
        };
        let miktex = ["miktex", "initexmf", "pdflatex"];
        let files = [fake("texlive", &["pdflatex", "kpsewhich"]), fake("miktex", &miktex)].concat();
        let (_temp, installed) = project(&files.iter().map(|f| (f.as_str(), "")).collect::<Vec<_>>());
        let planted = fake("tools", &miktex);
        let (_temp2, root) = project(&planted.iter().map(|f| (f.as_str(), "")).collect::<Vec<_>>());
        let (other, real) = (installed.join("texlive"), installed.join("miktex"));
        let relative = PathBuf::from("tools");
        let folders = [relative.clone(), root.join("tools"), root.join("tools/../tools"), other.clone(), real.clone()];
        assert_eq!(find_miktex(&folders, Some(&root)), Some(real.clone()));
        let state = |folders: &[PathBuf], root| miktex_state(folders, "windows", &other, root).0;
        assert_eq!(state(&folders, Some(&root)), "ready");
        assert_eq!(state(&folders[..4], Some(&root)), "other");
        assert_eq!(state(&folders[..3], Some(&root)), "missing");
        assert_eq!(state(&[real.clone()], None), "ready");
        assert_eq!(state(&[other.clone()], None), "other");
        assert_eq!(state(&[], None), "missing");
        assert_eq!(find_miktex(&folders[..4], Some(&root)), None);
        let path = child_path(&real, &folders, &root);
        let expected = if cfg!(windows) { vec![real.clone(), real] } else { vec![real.clone(), other.clone(), real] };
        assert_eq!(path, expected);
    }

    /// Empty files stand for the programs: nothing here is started.
    #[test]
    fn takes_mactex_only_on_macos_without_miktex_and_recent_enough() {
        let bin = |year: &str| format!("texlive/{year}/bin/universal-darwin");
        let layouts = [bin("2022"), bin("2023"), bin("2026"), bin("2026basic"), "plain/bin".into(), "miktex".into()];
        let mut files: Vec<_> = layouts.iter().map(|folder| format!("{folder}/pdflatex{EXE_SUFFIX}")).collect();
        files.extend(["miktex", "initexmf"].map(|n| format!("miktex/{n}{EXE_SUFFIX}")));
        let files: Vec<_> = files.iter().map(|f| (f.as_str(), "")).collect();
        let (_temp, installed) = project(&files);
        let (_temp2, root) = project(&files);
        let (mactex, miktex) = (installed.join(bin("2026")), installed.join("miktex"));
        let found = |os, mactex: &Path| find_engine(&[], os, mactex, Some(&root));

        for year in ["2023", "2026"] {
            assert_eq!(found("macos", &installed.join(bin(year))), Some(installed.join(bin(year))));
        }
        for folder in [bin("2022"), bin("2026basic"), "plain/bin".into()] {
            let folder = installed.join(folder);
            assert_eq!(found("macos", &folder), None, "{folder:?}");
            assert_eq!(miktex_state(&[], "macos", &folder, None), ("other", "either"));
        }
        for os in ["windows", "linux"] {
            assert_eq!(found(os, &mactex), None);
            assert_eq!(miktex_state(&[], os, &mactex, None), ("missing", "miktex"));
        }
        // Not from the search path, and not from the project.
        assert_eq!(find_engine(std::slice::from_ref(&mactex), "linux", &mactex, None), None);
        assert_eq!(find_engine(std::slice::from_ref(&mactex), "macos", &installed.join("nothing"), None), None);
        assert_eq!(found("macos", &root.join(bin("2026"))), None);
        assert_eq!(miktex_state(&[], "macos", &installed.join("nothing"), None), ("missing", "either"));
        assert_eq!(miktex_state(&[], "macos", &mactex, Some(&root)), ("ready", "mactex"));
        assert_eq!(find_engine(std::slice::from_ref(&miktex), "macos", &mactex, Some(&root)), Some(miktex.clone()));
        assert_eq!(miktex_state(std::slice::from_ref(&miktex), "macos", &mactex, None), ("ready", "miktex"));

        let args = |command: Command| command.get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>();
        for (folder, is_miktex) in [(mactex, false), (miktex, true)] {
            // Not `job`, which needs a real MiKTeX.
            let job = Job {
                root: &root,
                bin: folder,
                path: OsString::new(),
                folder: root.clone(),
                name: "main.tex".into(),
                out: installed.join("out"),
            };
            for latex in ["pdflatex", "xelatex", "lualatex"] {
                let said = args(latex_command(&job, latex));
                assert_eq!(said.iter().any(|a| a == "--enable-installer"), is_miktex, "{said:?}");
                assert!(said.iter().any(|a| a == "--disable-write18"), "{said:?}");
            }
            let said = args(driver(&job));
            assert_eq!(said.iter().any(|a| a == "--miktex-enable-installer"), is_miktex, "{said:?}");
            assert!(said.iter().any(|a| a == "-E"), "{said:?}");
        }
    }

    /// `/Library/TeX/texbin` is a link: the year is that of where it leads.
    #[cfg(unix)]
    #[test]
    fn follows_the_link_of_mactex_to_its_year() {
        let names = ["2022", "2026"].map(|year| format!("texlive/{year}/bin/universal-darwin/pdflatex"));
        let (temp, installed) = project(&names.each_ref().map(|name| (name.as_str(), "")));
        for (year, usable) in [("2022", false), ("2026", true)] {
            let link = temp.path().join(format!("texbin-{year}"));
            std::os::unix::fs::symlink(installed.join(format!("texlive/{year}/bin/universal-darwin")), &link).unwrap();
            assert_eq!(find_engine(&[], "macos", &link, None), usable.then(|| link.clone()), "{year}");
        }
    }

    const ARTICLE: &[(&str, &str)] = &[
        (
            "main.tex",
            "\\documentclass{article}\n\\begin{document}\n\\section{Uno}\\label{s}\nPerché \\cite{rossi}.\n\\include{capitoli/metodo}\n\\bibliographystyle{plain}\n\\bibliography{biblio}\n\\end{document}\n",
        ),
        ("capitoli/metodo.tex", "Vedi \\ref{s}.\n"),
        ("biblio.bib", "@misc{rossi, author={Rossi, Anna}, title={Reti}, year={2025}}\n"),
    ];

    fn job<'a>(root: &'a Path, out: &Path) -> Job<'a> {
        mirror_folders(root, out).unwrap();
        let bin = find_miktex(&search_path(), Some(root)).expect("MiKTeX is not installed");
        let path = env::join_paths(child_path(&bin, &search_path(), root)).unwrap();
        Job { root, bin, path, folder: plain(root), name: "main.tex".into(), out: plain(out) }
    }

    /// The page where the compiler's last PDF has that line.
    /// A click near the left of what it finds must lead back to `back`, or to a line next to it.
    fn page(compiler: &Compiler, job: &Job, path: &str, line: usize, back: (&str, usize)) -> Option<usize> {
        *compiler.pdf.lock().unwrap() = Some((job.out.join(OUTPUT).with_added_extension("pdf"), job.folder.clone(), job.name.clone()));
        compiler.read_pdf().unwrap();
        compiler.find_in_pdf(job.root, path, line).unwrap().map(|place| {
            // One column, not the whole body of the page.
            assert!(place.width < 300.0, "{place:?}");
            let (x, y) = (place.x + 1.0, place.y + place.height / 2.0);
            let found = compiler.find_in_source(job.root, place.page, x, y);
            let near = found.as_ref().is_some_and(|s| s.path == back.0 && s.line.abs_diff(back.1) <= 1);
            assert!(near, "{path}:{line} at {place:?} gave {found:?}");
            place.page
        })
    }

    /// Two columns, a chapter on the same page and one on a new page, and a paragraph on two pages.
    fn check_places(compiler: &Compiler, job: &Job) {
        let find = |path, line| page(compiler, job, path, line, (path, line));
        // Line 1 is in the preamble: what it finds is the first text, on line 4.
        assert_eq!(page(compiler, job, "main.tex", 1, ("main.tex", 4)), Some(1));
        assert_eq!(find("main.tex", 4), Some(1));
        assert_eq!(find("capitoli/intro.tex", 1), Some(1));
        assert_eq!(find("capitoli/intro.tex", 3), Some(1));
        // Its line in the PDF starts with the end of the chapter before, so a click there is on that.
        let before = ("capitoli/intro.tex", 3);
        assert_eq!(page(compiler, job, "capitoli/mio metodo è.tex", 1, before), Some(1));
        assert_eq!(find("capitoli/metodo.tex", 1), Some(2));
        assert_eq!(find("capitoli/metodo.tex", 2), Some(2));
        assert_eq!(find("capitoli/metodo.tex", 4), Some(4));
        assert_eq!(find("capitoli/non-incluso.tex", 1), None);
        assert_eq!(find("biblio.bib", 1), None);
    }

    fn long_article() -> Vec<(&'static str, String)> {
        let main = "\\documentclass[twocolumn]{article}\n% commento\n\\begin{document}\nPrima riga.\n\n\\input{capitoli/intro}\n\\input{capitoli/mio metodo è}\n\\include{capitoli/metodo}\n\\end{document}\n";
        let paragraph = "parole di un paragrafo abbastanza lungo\n".repeat(3);
        // Line 2 starts on page 2 and ends on page 3.
        let long = format!("Metodo.\n{}\n\\clearpage\nFine.\n", "testo ".repeat(1600));
        vec![
            ("main.tex", main.into()),
            ("capitoli/intro.tex", paragraph),
            ("capitoli/mio metodo è.tex", "Nome con spazi e accenti.\n".into()),
            ("capitoli/metodo.tex", long),
            ("capitoli/non-incluso.tex", "Niente.\n".into()),
            ("biblio.bib", String::new()),
        ]
    }

    /// These need a real LaTeX: `cargo test -- --ignored`.
    #[test]
    #[ignore = "needs MiKTeX"]
    fn miktex_builds_an_article_without_touching_the_project() {
        let (temp, root) = project(ARTICLE);
        let job = job(&root, &temp.path().join("Niccolò Rossi"));
        let compiler = Compiler::default();
        let (ok, missing, log) = compiler.run_latex(&job, "pdflatex").unwrap();
        assert!(ok && missing.is_none(), "{log}");
        assert!(!log.contains("undefined"), "{log}");
        assert!(job.out.join(OUTPUT).with_added_extension("pdf").is_file());

        fs::write(job.out.join(OUTPUT).with_added_extension("aux"), "\\relax\n\\rovinato{").unwrap();
        let (ok, _, log) = compiler.run_latex(&job, "pdflatex").unwrap();
        assert!(ok && !log.contains("undefined"), "{log}");

        fs::write(root.join("capitoli/metodo.tex"), "Uno\n\n\\sbagliato\n").unwrap();
        let (ok, _, log) = compiler.run_latex(&job, "pdflatex").unwrap();
        assert!(!ok && log.contains("metodo.tex:3: Undefined control sequence"), "{log}");

        // A new citation in a chapter, first seen by a run with an error.
        let bib = "@misc{rossi, title={Reti}}\n@misc{bianchi, title={Nodi}}\n";
        fs::write(root.join("biblio.bib"), bib).unwrap();
        fs::write(root.join("capitoli/metodo.tex"), "Vedi \\cite{bianchi} \\sbagliato\n").unwrap();
        let (ok, _, log) = compiler.run_latex(&job, "pdflatex").unwrap();
        assert!(!ok && !log.contains("Citation"), "{log}");
        fs::write(root.join("capitoli/metodo.tex"), "Vedi \\cite{rossi}\n").unwrap();
        compiler.run_latex(&job, "pdflatex").unwrap();
        fs::write(root.join("capitoli/metodo.tex"), "Vedi \\cite{bianchi}\n").unwrap();
        let (ok, _, log) = compiler.run_latex(&job, "pdflatex").unwrap();
        assert!(ok && !log.contains("undefined"), "{log}");
        let mut files = Vec::new();
        walk(&root, &mut |file| files.push(file.to_owned()));
        assert_eq!(files.len(), 3, "{files:?}");
    }

    #[test]
    #[ignore = "needs MiKTeX"]
    fn miktex_finds_a_line_in_the_pdf() {
        let files = long_article();
        let (temp, root) = project(&files.iter().map(|(p, t)| (*p, t.as_str())).collect::<Vec<_>>());
        let job = job(&root, &temp.path().join("Niccolò Rossi"));
        let compiler = Compiler::default();
        let (ok, _, log) = compiler.run_latex(&job, "pdflatex").unwrap();
        assert!(ok, "{log}");
        check_places(&compiler, &job);
        // The same through `compile`, which remembers the folder of the main file by itself.
        let compiler = Compiler::default();
        compiler.compile(&root, "capitoli/metodo.tex", "", allowed(true, Path::new("nowhere")), &temp.path().join("cache")).unwrap();
        compiler.read_pdf().unwrap();
        let place = compiler.find_in_pdf(&root, "capitoli/metodo.tex", 1).unwrap();
        assert_eq!(place.map(|p| p.page), Some(2));
        let mut found = Vec::new();
        walk(&root, &mut |file| found.push(file.to_owned()));
        assert_eq!(found.len(), files.len(), "{found:?}");
    }

    #[test]
    fn keeps_the_synctex_data_of_the_pdf_on_screen() {
        let (_temp, root) = project(&[("main.tex", DOCUMENT), ("out/a.pdf", "uno")]);
        let compiler = Compiler::default();
        assert_eq!(compiler.find_in_pdf(&root, "main.tex", 1), Ok(None));
        assert_eq!(compiler.find_in_pdf(&root, "../fuori.tex", 1), Err(Error::Outside));
        *compiler.pdf.lock().unwrap() = Some((root.join("out/a.pdf"), plain(&root), "main.tex".into()));
        // No SyncTeX file, then an empty one and a cut one: the PDF is shown all the same.
        for data in [None, Some(&b""[..]), Some(&b"\x1f\x8b\x08\x00"[..])] {
            if let Some(data) = data {
                fs::write(root.join("out/a.synctex.gz"), data).unwrap();
            }
            assert_eq!(compiler.read_pdf().unwrap(), b"uno");
            assert_eq!(compiler.find_in_pdf(&root, "main.tex", 1), Ok(None));
        }
        let text = "Input:1:./main.tex\nContent:\n{1\n(1,1:0,0:1,1,0\nx1,1:0,0\n)\n}1\n";
        let mut zip = flate2::write::GzEncoder::new(Vec::new(), Default::default());
        io::Write::write_all(&mut zip, text.as_bytes()).unwrap();
        fs::write(root.join("out/a.synctex.gz"), zip.finish().unwrap()).unwrap();
        compiler.read_pdf().unwrap();
        // A later compilation removes the file: the copy of the PDF on screen remains.
        fs::remove_file(root.join("out/a.synctex.gz")).unwrap();
        assert_eq!(compiler.find_in_pdf(&root, "main.tex", 1).unwrap().map(|p| p.page), Some(1));
    }

    #[test]
    fn saves_the_pdf_on_screen_not_the_one_on_disk() {
        let (_temp, root) = project(&[("out/a.pdf", "uno")]);
        let compiler = Compiler::default();
        assert_eq!(compiler.shown_pdf(), Err(Error::Missing));
        let build = |main: &str| Some((root.join("out/a.pdf"), plain(&root), main.to_owned()));
        *compiler.pdf.lock().unwrap() = build("tesi.v2.tex");
        compiler.read_pdf().unwrap();
        // A later run, of another main file, that wrote over the PDF.
        fs::write(root.join("out/a.pdf"), "due").unwrap();
        *compiler.pdf.lock().unwrap() = build("altro.tex");
        assert_eq!(compiler.shown_pdf(), Ok(("tesi.v2.pdf".to_owned(), b"uno".to_vec())));
    }

    /// Puts on screen a PDF whose only line of text, at 50, 50 of page 1, is line 1 of `name`.
    fn show(compiler: &Compiler, folder: &Path, name: &str) {
        let sp = 6_578_176;
        let text = format!("Input:1:{name}\nContent:\n{{1\n(1,1:0,{sp}:{sp},{sp},0\nx1,1:0,0\n)\n}}1\n");
        let mut zip = flate2::write::GzEncoder::new(Vec::new(), Default::default());
        io::Write::write_all(&mut zip, text.as_bytes()).unwrap();
        *compiler.shown.lock().unwrap() = Shown { folder: plain(folder), synctex: zip.finish().unwrap(), ..Default::default() };
    }

    #[test]
    fn gives_only_sources_that_the_user_wrote() {
        let (temp, root) = project(&[
            ("capitoli/uno.tex", ""),
            (".git/a.tex", ""),
            (".nascosta/a.tex", ""),
            ("main.TOC", ""),
        ]);
        fs::write(temp.path().join("fuori.tex"), "").unwrap();
        let compiler = Compiler::default();
        let find = |name: &str| {
            show(&compiler, &root, name);
            compiler.find_in_source(&root, 1, 50.0, 50.0)
        };
        let chapter = Some(Source { path: "capitoli/uno.tex".into(), line: 1 });
        let absolute = plain(&root).join("capitoli/uno.tex");
        for name in ["capitoli/uno.tex", "./capitoli/uno.tex", absolute.to_str().unwrap()] {
            assert_eq!(find(name), chapter, "{name}");
        }
        let server = r"\\postilla.invalid\share\uno.tex";
        for name in [
            "../fuori.tex",
            r"Q:\uno.tex",
            server,
            "//postilla.invalid/share/uno.tex",
            ".git/a.tex",
            ".nascosta/a.tex",
            "main.TOC",
            "manca.tex",
            "capitoli",
            "",
        ] {
            assert_eq!(find(name), None, "{name}");
        }
        // The PDF on screen is still the one of the project that was open before.
        show(&compiler, &root, "capitoli/uno.tex");
        let (_other, other) = project(&[("capitoli/uno.tex", "")]);
        assert_eq!(compiler.find_in_source(&other, 1, 50.0, 50.0), None);
    }

    /// The autosave stops the compilation to replace the file it holds.
    #[cfg(windows)]
    #[test]
    #[ignore = "needs MiKTeX"]
    fn stop_frees_the_source_for_saving() {
        let text = "\\documentclass{article}\\begin{document}\\loop\\iftrue\\repeat\\end{document}";
        let (temp, root) = project(&[("main.tex", text)]);
        let compiler = Compiler::default();
        let save = |new: &str| crate::project::save(&root, "main.tex", new, text);
        let on = lualatex_on();
        std::thread::scope(|scope| {
            let run = scope.spawn(|| compiler.compile(&root, "main.tex", "", allowed(true, on.path()), &temp.path().join("out")));
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            let mut held = false;
            while !held && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(100));
                held = save(text) == Err(Error::InUse);
            }
            compiler.stop();
            assert_eq!(run.join().unwrap().unwrap_err(), Error::Stopped);
            assert!(held, "LaTeX never held the file");
        });
        assert_eq!(save("nuovo"), Ok(()));
        assert_eq!(fs::read_to_string(root.join("main.tex")).unwrap(), "nuovo");
    }

    #[test]
    #[ignore = "needs MiKTeX"]
    fn stop_ends_an_endless_document() {
        let (temp, root) = project(&[("main.tex", "\\documentclass{article}\\begin{document}\\loop\\iftrue\\repeat\\end{document}")]);
        let compiler = Compiler::default();
        let on = lualatex_on();
        std::thread::scope(|scope| {
            let run = scope.spawn(|| compiler.compile(&root, "main.tex", "", allowed(true, on.path()), &temp.path().join("out")));
            std::thread::sleep(std::time::Duration::from_secs(3));
            assert!(!run.is_finished());
            compiler.stop();
            assert_eq!(run.join().unwrap().unwrap_err(), Error::Stopped);
        });
    }
}

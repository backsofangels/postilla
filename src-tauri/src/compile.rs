//! Turns the article into a PDF with the LaTeX programs installed on the computer.

use std::collections::BTreeMap;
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

use crate::project::{Error, relative, resolve, walk};
use crate::synctex::{self, Place};
use crate::tools::{Runner, plain, program, search_path};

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

#[derive(Debug, PartialEq)]
enum Engine {
    /// TeX Live or MiKTeX: the folder that has `pdflatex`.
    Distribution(PathBuf),
    /// Fallback: a single program, but it is always XeTeX.
    Tectonic(PathBuf),
}

/// An installed distribution wins, because it has pdfLaTeX like Overleaf and the journals.
fn find_engine(folders: &[PathBuf]) -> Option<Engine> {
    let with = |name: &str| folders.iter().find(|folder| program(folder, name).is_file());
    match with("pdflatex") {
        Some(folder) => Some(Engine::Distribution(folder.clone())),
        None => with("tectonic").map(|folder| Engine::Tectonic(program(folder, "tectonic"))),
    }
}

fn source(file: &Path) -> String {
    // Lossy is fine here: this text is only searched, never written back.
    let text = String::from_utf8_lossy(&fs::read(file).unwrap_or_default()).into_owned();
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
    let main = current.parent()?.join(value).canonicalize().ok()?;
    (main.starts_with(root) && is_main(&main)).then_some(main)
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
        parts.push(source(&job.out.join(OUTPUT).with_added_extension("bcf")));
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
    /// The program the main file asks for.
    requested: &'static str,
    /// The program that compiles it: the requested one, or Tectonic.
    used: &'static str,
    /// Nothing ran: the user has not said that the project can be trusted.
    needs_permission: bool,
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
    /// The last PDF written and the folder of its main file.
    pdf: Mutex<Option<(PathBuf, PathBuf)>>,
    /// What belongs to the PDF on screen: a later compilation changes the files, not this.
    shown: Mutex<Shown>,
}

#[derive(Default)]
struct Shown {
    /// The folder of the main file, which SyncTeX names start from.
    folder: PathBuf,
    /// The compressed SyncTeX data, empty if there is none.
    synctex: Vec<u8>,
}

impl Shown {
    fn data(&self) -> impl BufRead {
        BufReader::new(GzDecoder::new(self.synctex.as_slice()).take(MAX_SYNCTEX_BYTES))
    }
}

/// Whether both paths start from the same drive or server.
fn same_drive(a: &Path, b: &Path) -> bool {
    let drive = |path: &Path| match path.components().next() {
        Some(Component::Prefix(prefix)) => Some(prefix.as_os_str().to_ascii_lowercase()),
        _ => None,
    };
    drive(a) == drive(b)
}

/// The project file that SyncTeX data calls `name`, if there is one.
fn synctex_file(root: &Path, folder: &Path, name: &str) -> Option<PathBuf> {
    let full = folder.join(name);
    // Before the disk is touched: Windows contacts the server of a network path just to look at it.
    if name.is_empty() || !same_drive(&full, folder) {
        return None;
    }
    let found = full.canonicalize().ok()?;
    let file = resolve(root, &relative(root, &found).ok()?).ok()?;
    file.is_file().then_some(file)
}

/// Where a document is and where its build files go: never inside the user's project.
struct Job<'a> {
    root: &'a Path,
    folder: PathBuf,
    name: String,
    stem: String,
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
        trusted: bool,
        cache: &Path,
    ) -> Result<Outcome, Error> {
        self.compile_with(&search_path(), root, path, shown, trusted, cache)
    }

    fn compile_with(
        &self,
        folders: &[PathBuf],
        root: &Path,
        path: &str,
        shown: &str,
        trusted: bool,
        cache: &Path,
    ) -> Result<Outcome, Error> {
        let _turn = self.turn.lock().unwrap();
        self.process.start();
        let main = find_main(root, path, shown)?;
        let engine = find_engine(folders).ok_or(Error::NoEngine)?;
        let requested = requested_program(&source(&main));
        let used = if matches!(engine, Engine::Tectonic(_)) { "tectonic" } else { requested };
        // Compiling a project runs what it says, so before the yes of the user nothing starts.
        if !trusted {
            return Ok(Outcome {
                main: relative(root, &main)?,
                ok: false,
                pdf: false,
                missing_tool: None,
                log: String::new(),
                requested,
                used,
                needs_permission: true,
            });
        }
        let folder = main.parent().ok_or(Error::Io)?;
        let text = |part: Option<&std::ffi::OsStr>| part.and_then(|p| p.to_str()).map(str::to_owned);
        let job = Job {
            root,
            folder: plain(folder),
            name: text(main.file_name()).ok_or(Error::Io)?,
            stem: text(main.file_stem()).ok_or(Error::Io)?,
            // One folder for each program: they cannot read each other's pass files.
            out: plain(cache).join(format!("{:016x}", hash((&main, used)))),
        };
        mirror_folders(folder, &job.out)?;

        let name = if matches!(engine, Engine::Tectonic(_)) { &job.stem } else { OUTPUT };
        let pdf = job.out.join(name).with_added_extension("pdf");
        let before = modified(&pdf);
        let result = match engine {
            Engine::Distribution(bin) => self.run_distribution(&bin, &job, requested),
            Engine::Tectonic(tectonic) => self.run_tectonic(&tectonic, &job),
        };
        if let Err(Error::Stopped) = result {
            clean(&job.out);
        }
        let (ok, missing_tool, log) = result?;
        let written = modified(&pdf).is_some_and(|now| Some(now) != before);
        *self.pdf.lock().unwrap() = pdf.is_file().then(|| (pdf, job.folder.clone()));
        let main = relative(root, &main)?;
        Ok(Outcome { main, ok, pdf: written, missing_tool, log, requested, used, needs_permission: false })
    }

    pub fn read_pdf(&self) -> Result<Vec<u8>, Error> {
        let (pdf, folder) = self.pdf.lock().unwrap().clone().ok_or(Error::Missing)?;
        let bytes = fs::read(&pdf)?;
        // Without SyncTeX data the PDF is shown all the same.
        let synctex = fs::read(pdf.with_extension("synctex.gz")).unwrap_or_default();
        *self.shown.lock().unwrap() = Shown { folder, synctex };
        Ok(bytes)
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

    fn run(&self, command: &mut Command) -> Result<Output, Error> {
        self.process.run(prepare(command))
    }

    /// Repeats LaTeX until its own files stop changing, with the bibliography and index in between.
    /// shortcut: no glossaries and no latexmkrc, use latexmk when an article needs them.
    fn run_distribution(
        &self,
        bin: &Path,
        job: &Job,
        latex: &'static str,
    ) -> Result<(bool, Option<&'static str>, String), Error> {
        let file = |extension: &str| job.out.join(format!("{OUTPUT}.{extension}"));
        // Only MiKTeX has this program, and only MiKTeX can fetch missing packages by itself.
        let miktex = program(bin, "miktex").is_file();
        let mut before = fingerprint(&job.out);
        let mut missing_tool = None;
        let mut ok = false;
        let mut cleaned = false;
        for _ in 0..MAX_PASSES {
            let started = SystemTime::now();
            let mut command = Command::new(program(bin, latex));
            if miktex {
                command.arg("--enable-installer");
            }
            // Always said, so no setting of the computer lets a document start any program.
            // XeTeX needs none: its driver converts the EPS figures.
            command.arg(match (latex == "xelatex", miktex) {
                (true, true) => "--disable-write18",
                (true, false) => "-no-shell-escape",
                (false, true) => "--restrict-write18",
                (false, false) => "-shell-restricted",
            });
            // EPS figures need only this one. The first name is read by TeX Live, the second by MiKTeX.
            command.env("shell_escape_commands", "repstopdf");
            command.env("MIKTEX_CORE_ALLOWEDSHELLCOMMANDS", "miktex-epstopdf");
            command.args(["-interaction=nonstopmode", "-file-line-error", "-synctex=1"]);
            // XeTeX would start the PDF driver by itself, see `run_driver`.
            if latex == "xelatex" {
                command.arg("-no-pdf");
            }
            command.arg(format!("-jobname={OUTPUT}"));
            command.arg(joined("-output-directory=", &job.out)).arg(&job.name).current_dir(&job.folder);
            ok = match self.run(&mut command) {
                Err(Error::Missing) => return Ok((false, Some(latex), String::new())),
                result => result?.status.success(),
            };
            let written = |extension| modified(&file(extension)).is_some_and(|time| time >= started);
            if latex == "xelatex" && written("xdv") {
                let quote = if miktex && cfg!(windows) { '"' } else { '\'' };
                let found = [bin.to_owned()].into_iter().chain(search_path());
                let name = if !miktex { "rungs" } else if cfg!(windows) { "mgs" } else { "gs" };
                let found = found.map(|folder| program(&folder, name)).find(|p| p.is_file());
                let ghostscript = found.unwrap_or_else(|| program(bin, name));
                // Between single quotes, a name with one of them would end up read as a command.
                let template = driver_template(&ghostscript, quote)
                    .filter(|_| quote == '"' || !quoted_postscript(job.root, false));
                let Some(template) = template else {
                    let why = "! Postilla: rename the PostScript figures and folders that have a ' in their name.";
                    return Ok((false, None, why.to_owned()));
                };
                match self.run_driver(bin, job, miktex, &template) {
                    Err(Error::Missing) => return Ok((false, Some("xdvipdfmx"), String::new())),
                    result => ok &= result?,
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
                    missing_tool = self.run_tool(bin, if biber { "biber" } else { "bibtex" }, job)?;
                    fs::write(key_file, key)?;
                }
            }
            if fs::metadata(file("idx")).is_ok_and(|idx| idx.len() > 0) {
                missing_tool = missing_tool.or(self.run_tool(bin, "makeindex", job)?);
            }

            let after = fingerprint(&job.out);
            if after == before {
                break;
            }
            before = after;
        }
        Ok((ok, missing_tool, read_log(&file("log")) + "\n" + &read_log(&file("blg"))))
    }

    /// Turns what XeTeX wrote into the PDF, with the converter chosen by Postilla and by its full path.
    fn run_driver(&self, bin: &Path, job: &Job, miktex: bool, template: &str) -> Result<bool, Error> {
        let mut command = Command::new(program(bin, "xdvipdfmx"));
        if miktex {
            command.arg("--miktex-enable-installer");
        }
        command.args(["-q", "-E", "-D", template]);
        command.arg("-o").arg(job.out.join(OUTPUT).with_added_extension("pdf"));
        command.arg(job.out.join(OUTPUT).with_added_extension("xdv")).current_dir(&job.folder);
        Ok(self.run(&mut command)?.status.success())
    }

    /// Runs in the build folder, but also looks for files in the project. A failure shows in its log.
    fn run_tool(
        &self,
        bin: &Path,
        tool: &'static str,
        job: &Job,
    ) -> Result<Option<&'static str>, Error> {
        let mut folders = joined("", &job.folder);
        // The empty last entry means "then the usual places".
        folders.push(if cfg!(windows) { ";" } else { ":" });
        let mut command = Command::new(program(bin, tool));
        command.arg(OUTPUT).current_dir(&job.out).env("BIBINPUTS", &folders).env("BSTINPUTS", &folders);
        match self.run(&mut command) {
            Err(Error::Missing) => Ok(Some(tool)),
            result => result.map(|_| None),
        }
    }

    fn run_tectonic(
        &self,
        tectonic: &Path,
        job: &Job,
    ) -> Result<(bool, Option<&'static str>, String), Error> {
        let mut command = Command::new(tectonic);
        command.args(["-X", "compile", "--keep-logs", "--synctex", "--untrusted", "--outdir"]);
        command.arg(&job.out).arg(&job.name).current_dir(&job.folder);
        let output = self.run(&mut command)?;
        let messages = String::from_utf8_lossy(&output.stderr);
        let missing = messages.contains("external tool biber") && messages.contains("program not found");
        // Tectonic puts `file:line: message` here, while the text around the error is in the log.
        let errors: String =
            messages.lines().filter_map(|l| l.strip_prefix("error: ")).flat_map(|l| [l, "\n"]).collect();
        let log = errors + &read_log(&job.out.join(format!("{}.log", job.stem)));
        Ok((output.status.success(), missing.then_some("biber"), log))
    }
}

/// How the driver turns a PostScript figure into PDF: it puts the files in place of `%o` and `%i`.
/// `None` if the path of Ghostscript cannot be written between these quotes.
fn driver_template(ghostscript: &Path, quote: char) -> Option<String> {
    let path = ghostscript.to_str().filter(|path| !path.contains(quote))?.replace('%', "%%");
    Some(format!(
        "{quote}{path}{quote} -q -dSAFER -dNOPAUSE -dBATCH -dEPSCrop -sPAPERSIZE=a0 -sDEVICE=pdfwrite \
         -dCompatibilityLevel=%v -dAutoFilterGrayImages=false -dGrayImageFilter=/FlateEncode \
         -dAutoFilterColorImages=false -dColorImageFilter=/FlateEncode -dAutoRotatePages=/None \
         -sOutputFile={quote}%o{quote} {quote}%i{quote} -c quit"
    ))
}

/// Whether a PostScript file below `folder` has a `'` in its path. Links that could hide one count.
fn quoted_postscript(folder: &Path, quoted: bool) -> bool {
    fs::read_dir(folder).into_iter().flatten().flatten().any(|item| {
        let quoted = quoted || item.file_name().to_string_lossy().contains('\'');
        let Ok(kind) = item.file_type() else { return false };
        if kind.is_dir() {
            return quoted_postscript(&item.path(), quoted);
        }
        if kind.is_symlink() && item.path().is_dir() {
            return true;
        }
        let mut start = [0; 4];
        let read = quoted && File::open(item.path()).and_then(|mut file| file.read_exact(&mut start)).is_ok();
        // Text, or the Windows form with a preview.
        read && (start.starts_with(b"%!") || start == [0xc5, 0xd0, 0xd3, 0xc6])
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

    #[test]
    fn does_nothing_without_trust() {
        // Empty programs: had one of them been started, `compile` would fail.
        let tools = ["pdflatex", "lualatex", "xelatex", "bibtex", "biber"].map(|n| format!("bin/{n}{EXE_SUFFIX}"));
        let tectonic = format!("tectonic/tectonic{EXE_SUFFIX}");
        let mut programs: Vec<_> = tools.iter().map(|name| (name.as_str(), "")).collect();
        programs.push((&tectonic, ""));
        let (temp, installed) = project(&programs);
        let cache = temp.path().join("cache");
        let lua = format!("% !TEX program = lualatex\n{DOCUMENT}");
        for (text, requested) in [(DOCUMENT, "pdflatex"), (lua.as_str(), "lualatex")] {
            let (_temp, root) = project(&[("parti/main.tex", text), ("old.pdf", "uno")]);
            for (folder, used) in [("bin", requested), ("tectonic", "tectonic")] {
                let compiler = Compiler::default();
                *compiler.pdf.lock().unwrap() = Some((root.join("old.pdf"), plain(&root)));
                let folders = [installed.join(folder)];
                let refused = compiler.compile_with(&folders, &root, "parti/main.tex", "", false, &cache).unwrap();
                assert!(refused.needs_permission && !refused.ok && !refused.pdf, "{refused:?}");
                assert!(refused.log.is_empty() && refused.missing_tool.is_none(), "{refused:?}");
                assert_eq!((refused.main.as_str(), refused.requested, refused.used), ("parti/main.tex", requested, used));
                assert_eq!(compiler.read_pdf().unwrap(), b"uno");
            }
            let mut found = Vec::new();
            walk(&root, &mut |file| found.push(file.to_owned()));
            assert_eq!(found.len(), 2, "{found:?}");
            assert!(!cache.exists());
        }
    }

    const EPS: &str = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 10 10\n0 0 moveto 10 10 lineto stroke\n%%EOF\n";

    #[test]
    #[ignore = "needs TeX Live or MiKTeX"]
    fn pdflatex_converts_eps() {
        let text = "\\documentclass{article}\n\\usepackage{graphicx}\n\\begin{document}\\includegraphics{fig.eps}x\\end{document}\n";
        let (temp, root) = project(&[("main.tex", text), ("fig.eps", EPS)]);
        let Some(Engine::Distribution(bin)) = find_engine(&search_path()) else { panic!("not installed") };
        let job = job(&root, &temp.path().join("out"), "main");
        let (ok, missing, log) = Compiler::default().run_distribution(&bin, &job, "pdflatex").unwrap();
        assert!(ok && missing.is_none(), "{log}");
    }

    #[test]
    fn quotes_the_converter_and_refuses_names_that_break_out() {
        let template = driver_template(Path::new("/tex 100%/rungs"), '\'').unwrap();
        assert!(template.starts_with("'/tex 100%%/rungs' ") && template.contains("-sOutputFile='%o' '%i' "), "{template}");
        assert!(driver_template(Path::new("/l'uno/rungs"), '\'').is_none());
        assert!(driver_template(Path::new("/l'uno/mgs"), '"').is_some());
        let (_temp, root) = project(&[("dell'anno.png", "x"), ("note d'uso.tex", "%"), ("a.eps", EPS)]);
        assert!(!quoted_postscript(&root, false));
        fs::create_dir(root.join(".l'uno")).unwrap();
        fs::write(root.join(".l'uno/fig"), EPS).unwrap();
        assert!(quoted_postscript(&root, false));
    }

    fn builds_and_finds_lines(latex: &'static str) {
        let Some(Engine::Distribution(bin)) = find_engine(&search_path()) else { panic!("not installed") };
        let (temp, root) = project(ARTICLE);
        let article = job(&root, &temp.path().join("Niccolò Rossi"), "main");
        let compiler = Compiler::default();
        let (ok, missing, log) = compiler.run_distribution(&bin, &article, latex).unwrap();
        assert!(ok && missing.is_none() && !log.contains("undefined"), "{log}");

        let files = long_article();
        let (temp, root) = project(&files.iter().map(|(p, t)| (*p, t.as_str())).collect::<Vec<_>>());
        let job = job(&root, &temp.path().join("Niccolò Rossi"), "main");
        let (ok, _, log) = compiler.run_distribution(&bin, &job, latex).unwrap();
        assert!(ok, "{log}");
        check_places(&compiler, &job, "postilla-output.pdf");
    }

    #[test]
    #[ignore = "needs TeX Live or MiKTeX with XeLaTeX"]
    fn xelatex_finds_lines() {
        builds_and_finds_lines("xelatex");
    }

    #[test]
    #[ignore = "needs TeX Live or MiKTeX with LuaLaTeX"]
    fn lualatex_finds_lines() {
        builds_and_finds_lines("lualatex");
    }

    #[test]
    #[ignore = "needs TeX Live or MiKTeX with XeLaTeX and LuaLaTeX"]
    fn changes_program_on_the_same_document() {
        let (temp, root) = project(&[("main.tex", DOCUMENT)]);
        let cache = temp.path().join("cache");
        let compiler = Compiler::default();
        for latex in ["pdflatex", "xelatex", "lualatex", "pdflatex"] {
            fs::write(root.join("main.tex"), format!("% !TEX program = {latex}\n{DOCUMENT}")).unwrap();
            let outcome = compiler.compile(&root, "main.tex", "", true, &cache).unwrap();
            assert!(outcome.ok && outcome.pdf && outcome.used == latex, "{}", outcome.log);
        }
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 3);
    }

    #[test]
    fn prefers_a_distribution_to_tectonic() {
        let (_temp, root) = project(&[
            (&format!("a/tectonic{EXE_SUFFIX}"), ""),
            (&format!("b/pdflatex{EXE_SUFFIX}"), ""),
        ]);
        let (a, b) = (root.join("a"), root.join("b"));
        assert_eq!(find_engine(&[a.clone(), b.clone()]), Some(Engine::Distribution(b)));
        assert_eq!(find_engine(std::slice::from_ref(&a)), Some(Engine::Tectonic(program(&a, "tectonic"))));
        assert_eq!(find_engine(&[]), None);
    }

    const ARTICLE: &[(&str, &str)] = &[
        (
            "main.tex",
            "\\documentclass{article}\n\\begin{document}\n\\section{Uno}\\label{s}\nPerché \\cite{rossi}.\n\\include{capitoli/metodo}\n\\bibliographystyle{plain}\n\\bibliography{biblio}\n\\end{document}\n",
        ),
        ("capitoli/metodo.tex", "Vedi \\ref{s}.\n"),
        ("biblio.bib", "@misc{rossi, author={Rossi, Anna}, title={Reti}, year={2025}}\n"),
    ];

    fn job<'a>(root: &'a Path, out: &Path, stem: &str) -> Job<'a> {
        mirror_folders(root, out).unwrap();
        Job { root, folder: plain(root), name: format!("{stem}.tex"), stem: stem.into(), out: plain(out) }
    }

    /// The page where the compiler's last PDF has that line.
    /// A click near the left of what it finds must lead back to `back`, or to a line next to it.
    fn page(compiler: &Compiler, job: &Job, pdf: &str, path: &str, line: usize, back: (&str, usize)) -> Option<usize> {
        *compiler.pdf.lock().unwrap() = Some((job.out.join(pdf), job.folder.clone()));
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
    fn check_places(compiler: &Compiler, job: &Job, pdf: &str) {
        let find = |path, line| page(compiler, job, pdf, path, line, (path, line));
        // Line 1 is in the preamble: what it finds is the first text, on line 4.
        assert_eq!(page(compiler, job, pdf, "main.tex", 1, ("main.tex", 4)), Some(1));
        assert_eq!(find("main.tex", 4), Some(1));
        assert_eq!(find("capitoli/intro.tex", 1), Some(1));
        assert_eq!(find("capitoli/intro.tex", 3), Some(1));
        // Its line in the PDF starts with the end of the chapter before, so a click there is on that.
        let before = ("capitoli/intro.tex", 3);
        assert_eq!(page(compiler, job, pdf, "capitoli/mio metodo è.tex", 1, before), Some(1));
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
    #[ignore = "needs TeX Live or MiKTeX"]
    fn distribution_builds_an_article_without_touching_the_project() {
        let (temp, root) = project(ARTICLE);
        let Some(Engine::Distribution(bin)) = find_engine(&search_path()) else { panic!("not installed") };
        let job = job(&root, &temp.path().join("Niccolò Rossi"), "main");
        let compiler = Compiler::default();
        let (ok, missing, log) = compiler.run_distribution(&bin, &job, "pdflatex").unwrap();
        assert!(ok && missing.is_none(), "{log}");
        assert!(!log.contains("undefined"), "{log}");
        assert!(job.out.join(OUTPUT).with_added_extension("pdf").is_file());

        fs::write(job.out.join(OUTPUT).with_added_extension("aux"), "\\relax\n\\rovinato{").unwrap();
        let (ok, _, log) = compiler.run_distribution(&bin, &job, "pdflatex").unwrap();
        assert!(ok && !log.contains("undefined"), "{log}");

        fs::write(root.join("capitoli/metodo.tex"), "Uno\n\n\\sbagliato\n").unwrap();
        let (ok, _, log) = compiler.run_distribution(&bin, &job, "pdflatex").unwrap();
        assert!(!ok && log.contains("metodo.tex:3: Undefined control sequence"), "{log}");

        // A new citation in a chapter, first seen by a run with an error.
        let bib = "@misc{rossi, title={Reti}}\n@misc{bianchi, title={Nodi}}\n";
        fs::write(root.join("biblio.bib"), bib).unwrap();
        fs::write(root.join("capitoli/metodo.tex"), "Vedi \\cite{bianchi} \\sbagliato\n").unwrap();
        let (ok, _, log) = compiler.run_distribution(&bin, &job, "pdflatex").unwrap();
        assert!(!ok && !log.contains("Citation"), "{log}");
        fs::write(root.join("capitoli/metodo.tex"), "Vedi \\cite{rossi}\n").unwrap();
        compiler.run_distribution(&bin, &job, "pdflatex").unwrap();
        fs::write(root.join("capitoli/metodo.tex"), "Vedi \\cite{bianchi}\n").unwrap();
        let (ok, _, log) = compiler.run_distribution(&bin, &job, "pdflatex").unwrap();
        assert!(ok && !log.contains("undefined"), "{log}");
        let mut files = Vec::new();
        walk(&root, &mut |file| files.push(file.to_owned()));
        assert_eq!(files.len(), 3, "{files:?}");
    }

    #[test]
    #[ignore = "needs TeX Live or MiKTeX"]
    fn distribution_finds_a_line_in_the_pdf() {
        let files = long_article();
        let (temp, root) = project(&files.iter().map(|(p, t)| (*p, t.as_str())).collect::<Vec<_>>());
        let Some(Engine::Distribution(bin)) = find_engine(&search_path()) else { panic!("not installed") };
        let job = job(&root, &temp.path().join("Niccolò Rossi"), "main");
        let compiler = Compiler::default();
        let (ok, _, log) = compiler.run_distribution(&bin, &job, "pdflatex").unwrap();
        assert!(ok, "{log}");
        check_places(&compiler, &job, "postilla-output.pdf");
        // The same through `compile`, which remembers the folder of the main file by itself.
        let compiler = Compiler::default();
        compiler.compile(&root, "capitoli/metodo.tex", "", true, &temp.path().join("cache")).unwrap();
        compiler.read_pdf().unwrap();
        let place = compiler.find_in_pdf(&root, "capitoli/metodo.tex", 1).unwrap();
        assert_eq!(place.map(|p| p.page), Some(2));
        let mut found = Vec::new();
        walk(&root, &mut |file| found.push(file.to_owned()));
        assert_eq!(found.len(), files.len(), "{found:?}");
    }

    #[test]
    #[ignore = "needs Tectonic"]
    fn tectonic_finds_a_line_in_the_pdf() {
        let files = long_article();
        let (temp, root) = project(&files.iter().map(|(p, t)| (*p, t.as_str())).collect::<Vec<_>>());
        let tectonic = search_path().iter().map(|f| program(f, "tectonic")).find(|p| p.is_file()).unwrap();
        let job = job(&root, &temp.path().join("Niccolò Rossi"), "main");
        let compiler = Compiler::default();
        let (ok, _, log) = compiler.run_tectonic(&tectonic, &job).unwrap();
        assert!(ok, "{log}");
        check_places(&compiler, &job, "main.pdf");
        let mut found = Vec::new();
        walk(&root, &mut |file| found.push(file.to_owned()));
        assert_eq!(found.len(), files.len(), "{found:?}");
    }

    #[test]
    fn keeps_the_synctex_data_of_the_pdf_on_screen() {
        let (_temp, root) = project(&[("main.tex", DOCUMENT), ("out/a.pdf", "uno")]);
        let compiler = Compiler::default();
        assert_eq!(compiler.find_in_pdf(&root, "main.tex", 1), Ok(None));
        assert_eq!(compiler.find_in_pdf(&root, "../fuori.tex", 1), Err(Error::Missing));
        *compiler.pdf.lock().unwrap() = Some((root.join("out/a.pdf"), plain(&root)));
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

    /// Puts on screen a PDF whose only line of text, at 50, 50 of page 1, is line 1 of `name`.
    fn show(compiler: &Compiler, folder: &Path, name: &str) {
        let sp = 6_578_176;
        let text = format!("Input:1:{name}\nContent:\n{{1\n(1,1:0,{sp}:{sp},{sp},0\nx1,1:0,0\n)\n}}1\n");
        let mut zip = flate2::write::GzEncoder::new(Vec::new(), Default::default());
        io::Write::write_all(&mut zip, text.as_bytes()).unwrap();
        *compiler.shown.lock().unwrap() = Shown { folder: plain(folder), synctex: zip.finish().unwrap() };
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
        // Nothing alone would not say that the server was never asked.
        if cfg!(windows) {
            let folder = plain(&root);
            for path in [server, "//postilla.invalid/share/uno.tex"] {
                assert!(!same_drive(&folder.join(path), &folder), "{path}");
            }
            assert!(same_drive(&absolute, &folder));
        }
        // The PDF on screen is still the one of the project that was open before.
        show(&compiler, &root, "capitoli/uno.tex");
        let (_other, other) = project(&[("capitoli/uno.tex", "")]);
        assert_eq!(compiler.find_in_source(&other, 1, 50.0, 50.0), None);
    }

    #[test]
    #[ignore = "needs Tectonic"]
    fn tectonic_builds_an_article_without_touching_the_project() {
        let (temp, root) = project(ARTICLE);
        let tectonic = search_path().iter().map(|f| program(f, "tectonic")).find(|p| p.is_file()).unwrap();
        let job = job(&root, &temp.path().join("Niccolò Rossi"), "main");
        let compiler = Compiler::default();
        let (ok, missing, log) = compiler.run_tectonic(&tectonic, &job).unwrap();
        assert!(ok && missing.is_none(), "{log}");
        assert!(job.out.join("main.pdf").is_file());

        fs::write(root.join("capitoli/metodo.tex"), "Uno\n\n\\sbagliato\n").unwrap();
        let (ok, _, log) = compiler.run_tectonic(&tectonic, &job).unwrap();
        assert!(!ok && log.contains("metodo.tex:3: Undefined control sequence"), "{log}");
        let mut files = Vec::new();
        walk(&root, &mut |file| files.push(file.to_owned()));
        assert_eq!(files.len(), 3, "{files:?}");
    }

    /// The autosave stops the compilation to replace the file it holds.
    #[cfg(windows)]
    #[test]
    #[ignore = "needs TeX Live or MiKTeX"]
    fn stop_frees_the_source_for_saving() {
        let text = "\\documentclass{article}\\begin{document}\\loop\\iftrue\\repeat\\end{document}";
        let (temp, root) = project(&[("main.tex", text)]);
        let compiler = Compiler::default();
        let save = |new: &str| crate::project::save(&root, "main.tex", new, text);
        std::thread::scope(|scope| {
            let run = scope.spawn(|| compiler.compile(&root, "main.tex", "", true, &temp.path().join("out")));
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
    #[ignore = "needs TeX Live or MiKTeX"]
    fn stop_ends_an_endless_document() {
        let (temp, root) = project(&[("main.tex", "\\documentclass{article}\\begin{document}\\loop\\iftrue\\repeat\\end{document}")]);
        let compiler = Compiler::default();
        std::thread::scope(|scope| {
            let run = scope.spawn(|| compiler.compile(&root, "main.tex", "", true, &temp.path().join("out")));
            std::thread::sleep(std::time::Duration::from_secs(3));
            assert!(!run.is_finished());
            compiler.stop();
            assert_eq!(run.join().unwrap().unwrap_err(), Error::Stopped);
        });
    }
}

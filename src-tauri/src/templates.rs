//! A new project from a template, built in or saved by the user. Only new files are written, in a folder
//! that did not exist.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::comments;
use crate::files::{self, check_name};
use crate::project::{self, Error};

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Template {
    Article,
    Thesis,
    Report,
    Letter,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    It,
    En,
}

type Files = &'static [(&'static str, &'static str)];

/// The files of `templates/<folder>`, by their path in the new project.
macro_rules! bundle {
    ($folder:literal: $($file:literal),+) => {
        &[$(($file, include_str!(concat!("../templates/", $folder, "/", $file)))),+]
    };
}

fn files(template: Template, language: Language) -> Files {
    use {Language::*, Template::*};
    match (template, language) {
        (Article, It) => bundle!("article/it": "main.tex", "refs.bib"),
        (Article, En) => bundle!("article/en": "main.tex", "refs.bib"),
        (Report, It) => bundle!("report/it": "main.tex", "refs.bib"),
        (Report, En) => bundle!("report/en": "main.tex", "refs.bib"),
        (Letter, It) => bundle!("letter/it": "main.tex"),
        (Letter, En) => bundle!("letter/en": "main.tex"),
        (Thesis, It) => bundle!("thesis/it": "main.tex", "refs.bib",
            "capitoli/introduzione.tex", "capitoli/metodo.tex", "capitoli/conclusioni.tex"),
        (Thesis, En) => bundle!("thesis/en": "main.tex", "refs.bib",
            "chapters/introduction.tex", "chapters/method.tex", "chapters/conclusions.tex"),
    }
}

/// Returns the new folder, `name` inside `parent`.
pub fn create(parent: &Path, template: Template, language: Language, name: &str) -> Result<PathBuf, Error> {
    new_folder(parent, name, |folder, made| {
        for (path, text) in files(template, language) {
            let target = folder.join(path);
            if let Some(inner) = target.parent()
                && !inner.is_dir()
            {
                fs::create_dir(inner)?;
                made.push(inner.to_owned());
            }
            write_new(target, text.as_bytes(), made)?;
        }
        Ok(())
    })
}

/// Makes `name` inside `parent`, which must not have it, and fills it. All or nothing.
fn new_folder(
    parent: &Path,
    name: &str,
    fill: impl FnOnce(&Path, &mut Vec<PathBuf>) -> Result<(), Error>,
) -> Result<PathBuf, Error> {
    let name = name.trim();
    check_name(name)?;
    make(parent.join(name), fill)
}

fn make(folder: PathBuf, fill: impl FnOnce(&Path, &mut Vec<PathBuf>) -> Result<(), Error>) -> Result<PathBuf, Error> {
    fs::create_dir(&folder)?;
    let mut made = vec![folder.clone()];
    if let Err(error) = fill(&folder, &mut made) {
        // Only what was written here, newest first. A folder that something else filled stays.
        for path in made.iter().rev() {
            let _ = if path.is_dir() { fs::remove_dir(path) } else { fs::remove_file(path) };
        }
        return Err(error);
    }
    Ok(folder)
}

fn write_new(target: PathBuf, bytes: &[u8], made: &mut Vec<PathBuf>) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(&target)?;
    made.push(target);
    file.write_all(bytes)
}

const MAX_FILES: usize = 500;
const MAX_TOTAL: u64 = 50 * 1024 * 1024;

/// What LaTeX writes again at every run, and cannot be the user's own data.
const OUTPUTS: [&str; 7] = [".aux", ".bcf", ".blg", ".fls", ".fdb_latexmk", ".run.xml", ".synctex.gz"];
/// Outputs only next to their source: a lone one may be the user's. A `.bbl` is always kept.
const BESIDE_SOURCE: [&str; 5] = ["log", "toc", "out", "lof", "lot"];

/// The folder of the personal template `name`. A link in its place is refused.
pub fn personal(store: &Path, name: &str) -> Result<PathBuf, Error> {
    let name = name.trim();
    check_name(name)?;
    let folder = store.join(name);
    if !folder.symlink_metadata()?.is_dir() {
        return Err(Error::Missing);
    }
    Ok(folder)
}

/// The personal templates, by name. No store yet means none.
pub fn list(store: &Path) -> Result<Vec<String>, Error> {
    let items = match fs::read_dir(store) {
        Ok(items) => items,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut names = Vec::new();
    for item in items {
        let item = item?;
        if item.file_type()?.is_dir()
            && let Ok(name) = item.file_name().into_string()
            && check_name(&name).is_ok()
        {
            names.push(name);
        }
    }
    names.sort_by_key(|name| name.to_lowercase());
    Ok(names)
}

/// Saves the project in `source` as the personal template `name`. Never over an existing one.
pub fn save(source: &Path, store: &Path, name: &str) -> Result<(), Error> {
    let name = name.trim();
    check_name(name)?;
    let target = store.join(name);
    files::free(&target)?;
    // Before even the store is made: a project that is too big writes nothing.
    let found = measure(source)?;
    fs::create_dir_all(store)?;
    // Under a hidden name until complete: an interrupted save is never listed.
    let partial = store.join(".partial");
    let _ = fs::remove_dir_all(&partial);
    make(partial.clone(), |folder, made| fill(source, folder, &found, made))?;
    files::free(&target)?;
    fs::rename(partial, target)?;
    Ok(())
}

/// Copies a project, to the store or from it, into the new folder `name` inside `parent`.
pub fn copy(source: &Path, parent: &Path, name: &str) -> Result<PathBuf, Error> {
    let found = measure(source)?;
    new_folder(parent, name, |folder, made| fill(source, folder, &found, made))
}

/// Everything is found and measured before the first write.
fn measure(source: &Path) -> Result<Vec<(PathBuf, bool)>, Error> {
    let mut found = Vec::new();
    scan(source, Path::new(""), &mut found, &mut 0, &mut 0)?;
    Ok(found)
}

/// What to copy, each folder before what it holds, and whether it is a folder. Links are never followed.
fn scan(
    source: &Path,
    inner: &Path,
    found: &mut Vec<(PathBuf, bool)>,
    count: &mut usize,
    total: &mut u64,
) -> Result<(), Error> {
    for item in fs::read_dir(source.join(inner))? {
        let item = item?;
        let name = item.file_name().to_string_lossy().to_lowercase();
        if name.starts_with('.') {
            continue;
        }
        let path = inner.join(item.file_name());
        // Of the item itself: a symbolic link and a junction are neither a folder nor a file.
        let kind = item.file_type()?;
        if kind.is_dir() {
            if inner.as_os_str().is_empty() && name == comments::FOLDER {
                continue;
            }
            found.push((path.clone(), true));
            scan(source, &path, found, count, total)?;
        } else if kind.is_file() {
            let file = source.join(&path);
            let beside_source = || file.with_extension("tex").symlink_metadata().is_ok_and(|data| data.is_file());
            let extension = name.rsplit('.').next().unwrap_or_default();
            // In the main folder a PDF next to its source is the compiled one; deeper it is a figure.
            let compiled = extension == "pdf" && inner.as_os_str().is_empty();
            if OUTPUTS.iter().any(|end| name.ends_with(end))
                || (compiled || BESIDE_SOURCE.contains(&extension)) && beside_source()
            {
                continue;
            }
            *count += 1;
            *total += item.metadata()?.len();
            if *count > MAX_FILES || *total > MAX_TOTAL {
                return Err(Error::TooBig);
            }
            found.push((path, false));
        }
    }
    Ok(())
}

fn fill(source: &Path, folder: &Path, found: &[(PathBuf, bool)], made: &mut Vec<PathBuf>) -> Result<(), Error> {
    let mut left = MAX_TOTAL;
    for (path, is_folder) in found {
        let target = folder.join(path);
        if *is_folder {
            fs::create_dir(&target)?;
            made.push(target);
        } else {
            // Bounded again: a file may have grown, or become a link, since the scan.
            let bytes = project::read_bounded(&source.join(path), left)?;
            left -= bytes.len() as u64;
            write_new(target, &bytes, made)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEMPLATES: [Template; 4] = [Template::Article, Template::Thesis, Template::Report, Template::Letter];
    const LANGUAGES: [Language; 2] = [Language::It, Language::En];

    /// What follows each `command{` in `text`, up to the closing brace.
    fn arguments<'a>(text: &'a str, command: &'a str) -> impl Iterator<Item = &'a str> {
        text.split(command).skip(1).filter_map(|rest| rest.split_once('}').map(|(argument, _)| argument))
    }

    #[test]
    fn every_template_has_its_chapters_and_its_references() {
        let parent = tempfile::tempdir().unwrap();
        for template in TEMPLATES {
            for language in LANGUAGES {
                let name = format!("{template:?} {language:?}");
                let folder = create(parent.path(), template, language, &name).unwrap();
                assert!(folder.join("main.tex").is_file(), "{name}");
                let all: String = files(template, language).iter().map(|(_, text)| *text).collect();
                for input in arguments(&all, "\\input{") {
                    assert!(folder.join(format!("{input}.tex")).is_file(), "{name} {input}");
                }
                for key in arguments(&all, "\\cite{") {
                    assert!(all.contains(&format!("@book{{{key},")), "{name} {key}");
                }
            }
        }
    }

    #[test]
    fn leaves_what_exists_and_refuses_bad_names() {
        let parent = tempfile::tempdir().unwrap();
        let make = |name| create(parent.path(), Template::Article, Language::It, name);
        fs::create_dir(parent.path().join("Tesi")).unwrap();
        fs::write(parent.path().join("Tesi/main.tex"), "mio").unwrap();
        assert_eq!(make(" Tesi "), Err(Error::Exists));
        assert_eq!(fs::read_to_string(parent.path().join("Tesi/main.tex")).unwrap(), "mio");
        assert_eq!(fs::read_dir(parent.path().join("Tesi")).unwrap().count(), 1);
        for name in ["", "  ", "..", "a/b", "a\\b", ".git", "CON", "x."] {
            assert_eq!(make(name), Err(Error::BadName), "{name}");
        }
        assert_eq!(fs::read_dir(parent.path()).unwrap().count(), 1);
    }

    fn put(root: &Path, path: &str, bytes: &[u8]) {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, bytes).unwrap();
    }

    #[test]
    fn a_saved_project_comes_back_without_history_comments_and_outputs() {
        let temp = tempfile::tempdir().unwrap();
        let (source, store) = (temp.path().join("Tesi"), temp.path().join("config/templates"));
        let kept: [(&str, &[u8]); 9] = [
            ("figure/schema.tex", b"tikz"),
            ("solo.bbl", b"bbl"),
            ("dati/run.log", b"log"),
            ("misure.out", b"out"),
            ("main.tex", b"main"),
            ("capitoli/uno.tex", b"uno"),
            ("capitoli/postille/nota.tex", b"nota"),
            ("figure/schema.pdf", b"%PDF\0\xff"),
            ("figure/foto.png", b"\x89PNG\0\xff"),
        ];
        for (path, bytes) in kept {
            put(&source, path, bytes);
        }
        let dropped = [
            ".git/config", ".gitignore", "capitoli/.nascosto", "postille/a.json", "main.pdf", "main.aux", "main.LOG",
            "main.run.xml", "main.synctex.gz", "capitoli/uno.aux",
        ];
        for path in dropped {
            put(&source, path, b"x");
        }
        put(temp.path(), "altrove/segreto.tex", b"fuori");
        project::link_folder(&temp.path().join("altrove"), &source.join("link"));

        assert_eq!(list(&store), Ok(vec![]));
        save(&source, &store, " Mio ").unwrap();
        assert_eq!(list(&store).unwrap(), ["Mio"]);
        let made = copy(&personal(&store, "Mio").unwrap(), temp.path(), "Nuova").unwrap();
        for folder in [store.join("Mio"), made] {
            for (path, bytes) in kept {
                assert_eq!(fs::read(folder.join(path)).unwrap(), bytes, "{path}");
            }
            for path in dropped.into_iter().chain([".git", "postille", "link"]) {
                assert!(folder.join(path).symlink_metadata().is_err(), "{path}");
            }
        }
    }

    #[test]
    fn personal_templates_overwrite_nothing_and_refuse_bad_names() {
        let temp = tempfile::tempdir().unwrap();
        let (source, store) = (temp.path().join("Tesi"), temp.path().join("templates"));
        put(&source, "main.tex", b"primo");
        save(&source, &store, "Mio").unwrap();
        put(&source, "main.tex", b"secondo");
        assert_eq!(save(&source, &store, "Mio"), Err(Error::Exists));
        assert_eq!(copy(&store.join("Mio"), temp.path(), "Tesi"), Err(Error::Exists));
        assert_eq!(fs::read(store.join("Mio/main.tex")).unwrap(), b"primo");
        assert_eq!(fs::read(source.join("main.tex")).unwrap(), b"secondo");
        for name in ["", "..", "a/b", "a\\b", ".git", "../Tesi"] {
            assert_eq!(save(&source, &store, name), Err(Error::BadName), "{name}");
            assert_eq!(personal(&store, name), Err(Error::BadName), "{name}");
            assert_eq!(copy(&source, temp.path(), name), Err(Error::BadName), "{name}");
        }
        assert_eq!(personal(&store, "Altro"), Err(Error::Missing));
        project::link_folder(&source, &store.join("Link"));
        assert_eq!(personal(&store, "Link"), Err(Error::Missing));
        assert_eq!(list(&store).unwrap(), ["Mio"]);
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 2);
    }

    #[test]
    fn too_big_a_project_writes_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let (source, store) = (temp.path().join("Tesi"), temp.path().join("templates"));
        let heavy = temp.path().join("Pesante");
        fs::create_dir(&heavy).unwrap();
        fs::File::create(heavy.join("a.bin")).unwrap().set_len(MAX_TOTAL + 1).unwrap();
        assert_eq!(save(&heavy, &store, "Pesante"), Err(Error::TooBig));
        assert!(!store.exists());
        for n in 0..MAX_FILES {
            put(&source, &format!("{n}.tex"), b"");
        }
        save(&source, &store, "Pieno").unwrap();
        put(&source, "troppo.tex", b"");
        assert_eq!(save(&source, &store, "Troppi"), Err(Error::TooBig));
        assert_eq!(list(&store).unwrap(), ["Pieno"]);
    }

    #[test]
    fn a_copy_that_fails_halfway_leaves_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("Tesi");
        put(&source, "figure/a.png", b"a");
        let found = [("figure".into(), true), ("figure/a.png".into(), false), ("sparito.tex".into(), false)];
        let made = new_folder(temp.path(), "Nuova", |folder, made| fill(&source, folder, &found, made));
        assert_eq!(made, Err(Error::Missing));
        assert!(!temp.path().join("Nuova").exists());
    }

    /// `cargo test compiles_every_template -- --ignored`, with MiKTeX. It never installs a package.
    #[test]
    #[ignore = "needs MiKTeX"]
    fn compiles_every_template() {
        let parent = tempfile::tempdir().unwrap();
        for template in TEMPLATES {
            for language in LANGUAGES {
                let name = format!("{template:?}{language:?}");
                let folder = create(parent.path(), template, language, &name).unwrap();
                let run = |program: &str, args: &[&str]| {
                    let output = std::process::Command::new(program).args(args).current_dir(&folder).output().unwrap();
                    let said = String::from_utf8_lossy(&output.stdout).into_owned();
                    assert!(output.status.success(), "{name} {program}: {said}");
                    said
                };
                let latex = || run("pdflatex", &["--disable-installer", "-interaction=nonstopmode", "-halt-on-error", "main.tex"]);
                latex();
                if folder.join("refs.bib").is_file() {
                    run("bibtex", &["--miktex-disable-installer", "main"]);
                    latex();
                }
                assert!(!latex().contains("undefined"), "{name}");
            }
        }
    }
}

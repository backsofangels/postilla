//! A new project from a template. Only new files are written, in a folder that did not exist.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::files::check_name;
use crate::project::Error;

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
    let name = name.trim();
    check_name(name)?;
    let folder = parent.join(name);
    fs::create_dir(&folder).map_err(|e| if e.kind() == io::ErrorKind::AlreadyExists { Error::Exists } else { e.into() })?;
    let mut made = vec![folder.clone()];
    if let Err(error) = write(&folder, files(template, language), &mut made) {
        // Only what was written here, newest first. A folder that something else filled stays.
        for path in made.iter().rev() {
            let _ = if path.is_dir() { fs::remove_dir(path) } else { fs::remove_file(path) };
        }
        return Err(error.into());
    }
    Ok(folder)
}

fn write(folder: &Path, files: Files, made: &mut Vec<PathBuf>) -> io::Result<()> {
    for (path, text) in files {
        let target = folder.join(path);
        if let Some(inner) = target.parent()
            && !inner.is_dir()
        {
            fs::create_dir(inner)?;
            made.push(inner.to_owned());
        }
        let mut file = OpenOptions::new().write(true).create_new(true).open(&target)?;
        made.push(target);
        file.write_all(text.as_bytes())?;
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

//! What the project defines: labels, bibliography, commands and files, for the suggestions.

use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

use crate::compile::is_main;
use crate::project::{MAX_BYTES, read_bounded, relative};
use crate::search::sources;

#[derive(Debug, PartialEq, Serialize)]
pub struct Label {
    name: String,
    path: String,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Citation {
    key: String,
    author: String,
    title: String,
    year: String,
}

#[derive(Debug, Default, Serialize)]
pub struct Symbols {
    labels: Vec<Label>,
    citations: Vec<Citation>,
    /// Without the backslash.
    commands: Vec<String>,
    environments: Vec<String>,
    /// Everything that LaTeX can include.
    files: Vec<String>,
    folders: Vec<String>,
    /// The `.tex` files that are whole documents.
    documents: Vec<String>,
}

const INCLUDED: [&str; 8] = ["tex", "bib", "png", "jpg", "jpeg", "pdf", "eps", "svg"];

macro_rules! regex {
    ($pattern:expr) => {{
        static REGEX: LazyLock<Regex> = LazyLock::new(|| Regex::new($pattern).unwrap());
        &*REGEX
    }};
}

pub fn collect(root: &Path) -> Symbols {
    let mut found = Symbols { files: sources(root, &INCLUDED), ..Symbols::default() };
    let read = |path: &str| {
        String::from_utf8_lossy(&read_bounded(&root.join(path), MAX_BYTES).unwrap_or_default()).into_owned()
    };
    for path in sources(root, &["tex", "ltx", "sty", "cls"]) {
        scan(&read(&path), &path, &mut found);
    }
    for path in sources(root, &["bib"]) {
        found.citations.extend(bibliography(&read(&path)));
    }
    found.citations.sort_by(|a, b| a.key.cmp(&b.key));
    found.citations.dedup_by(|a, b| a.key == b.key);
    for names in [&mut found.commands, &mut found.environments] {
        names.sort();
        names.dedup();
    }
    found.folders = folders(root);
    found.documents = found.files.iter().filter(|path| is_main(&root.join(path))).cloned().collect();
    found
}

fn folders(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut waiting = vec![root.to_owned()];
    while let Some(folder) = waiting.pop() {
        for item in fs::read_dir(folder).into_iter().flatten().flatten() {
            let hidden = item.file_name().to_string_lossy().starts_with('.');
            if !hidden && item.file_type().is_ok_and(|kind| kind.is_dir()) {
                found.extend(relative(root, &item.path()).ok());
                waiting.push(item.path());
            }
        }
    }
    found.sort();
    found
}

fn scan(source: &str, path: &str, found: &mut Symbols) {
    // A % starts a comment, unless it is written \%.
    let source = regex!(r"(?m)((?:^|[^\\])(?:\\\\)*)%.*$").replace_all(source, "$1");
    let names = |pattern: &Regex| -> Vec<String> {
        pattern.captures_iter(&source).map(|c| c[1].trim().to_owned()).collect()
    };
    let labels = names(regex!(r"\\label\s*\{([^{}#]+)\}"));
    found.labels.extend(labels.into_iter().map(|name| Label { name, path: path.to_owned() }));
    found.commands.extend(names(regex!(
        r"\\(?:(?:new|renew|provide)command|DeclareRobustCommand|DeclareMathOperator|NewDocumentCommand|def)\*?\s*\{?\\([A-Za-z]+)"
    )));
    found.environments.extend(names(regex!(r"\\(?:newenvironment|newtheorem|NewDocumentEnvironment)\*?\s*\{([A-Za-z*]+)\}")));
    for key in names(regex!(r"\\bibitem\s*(?:\[[^\]]*\])?\s*\{([^{}#]+)\}")) {
        found.citations.push(Citation { key, author: String::new(), title: String::new(), year: String::new() });
    }
}

fn bibliography(source: &str) -> Vec<Citation> {
    let entries: Vec<_> = regex!(r"(?m)^[ \t]*@([A-Za-z]+)\s*[{(]\s*([^,\s{}()=]+)\s*,").captures_iter(source).collect();
    let mut found = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        if ["string", "comment", "preamble"].contains(&entry[1].to_lowercase().as_str()) {
            continue;
        }
        let end = entries.get(index + 1).map_or(source.len(), |next| next.get(0).unwrap().start());
        let body = &source[entry.get(0).unwrap().end()..end];
        let year = field(body, regex!(r"(?i)\b(?:year|date)\s*=\s*"));
        found.push(Citation {
            key: entry[2].to_owned(),
            author: field(body, regex!(r"(?i)\bauthor\s*=\s*")),
            title: field(body, regex!(r"(?i)(?:^|[\s,])title\s*=\s*")),
            year: year.chars().take(4).collect(),
        });
    }
    found
}

/// The value between braces or quotes, on one line and without its inner braces.
fn field(body: &str, name: &Regex) -> String {
    let Some(start) = name.find(body) else { return String::new() };
    let value = &body[start.end()..];
    let mut depth = 0;
    let quoted = value.starts_with('"');
    let mut text = String::new();
    for (index, c) in value.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
        let closed = if quoted { c == '"' && index > 0 && depth == 0 } else { depth <= 0 && matches!(c, '}' | ',' | '\n') };
        if closed || text.len() > 300 {
            break;
        }
        if !matches!(c, '{' | '}' | '"') {
            text.push(c);
        }
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_a_document_defines() {
        let mut found = Symbols::default();
        let source = r"\label{sec:uno} 50\% \label{eq:due} % \label{no}
\newcommand{\vett}[1]{\mathbf{#1}} \renewcommand\epsilon{x} \DeclareMathOperator*{\argmax}{arg}
\def\R{\mathbb{R}} \newtheorem{teorema}{Teorema} \command \\% \label{nemmeno}
\bibitem[Rossi]{rossi:25} \newcommand{\etichetta}[1]{\label{#1}}";
        scan(source, "a.tex", &mut found);
        let labels: Vec<_> = found.labels.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(labels, ["sec:uno", "eq:due"]);
        assert_eq!(found.commands, ["vett", "epsilon", "argmax", "R", "etichetta"]);
        assert_eq!(found.environments, ["teorema"]);
        assert_eq!(found.citations[0].key, "rossi:25");
    }

    #[test]
    fn lists_the_whole_documents() {
        let temp = tempfile::TempDir::new().unwrap();
        let files = [("main.tex", "\\documentclass{article}"), ("a/b è.tex", "\u{feff}\\documentclass{book}"), ("cap.tex", "x")];
        fs::create_dir(temp.path().join("a")).unwrap();
        for (path, text) in files {
            fs::write(temp.path().join(path), text).unwrap();
        }
        assert_eq!(collect(temp.path()).documents, ["a/b è.tex", "main.tex"]);
    }

    #[test]
    fn reads_a_bibliography() {
        let source = "@string{acm = \"ACM\"}\n@comment{x, title={no}}\n
@article{rossi2025,\n  booktitle = {Atti},\n  title = {{Reti} di\n    sensori},\n  author=\"Rossi, Anna and {De Luca}, Bo\",\n  year = 2025,\n}
@Book (doe-1:a.b/c, date = {2024-03-01}, title = {Unclosed";
        let found = bibliography(source);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].title, "Reti di sensori");
        assert_eq!(found[0].author, "Rossi, Anna and De Luca, Bo");
        assert_eq!((found[0].year.as_str(), found[1].year.as_str()), ("2025", "2024"));
        assert_eq!(found[1].key, "doe-1:a.b/c");
    }
}

//! Finds and replaces words in the whole project. Words are taken as they are written, never as
//! patterns: `\ref` and `$x$` are ordinary text here.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use regex::{NoExpand, Regex, RegexBuilder};
use serde::Serialize;

use crate::project::{self, Error, relative, walk};

const EXTENSIONS: [&str; 8] = ["tex", "ltx", "bib", "sty", "cls", "tikz", "txt", "md"];
const MAX_SHOWN: usize = 500;
/// Characters shown before and after a match: a paragraph is often one long line.
const AROUND: usize = 40;

#[derive(Debug, PartialEq, Serialize)]
pub struct Match {
    path: String,
    /// From 1.
    line: usize,
    /// Where the match is in the line, counted as JavaScript does.
    from: usize,
    to: usize,
    before: String,
    text: String,
    after: String,
}

#[derive(Debug, Serialize)]
pub struct Found {
    /// The first ones.
    matches: Vec<Match>,
    total: usize,
    files: Vec<String>,
    /// Files that are not UTF-8 text, or too big.
    unread: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Replaced {
    total: usize,
    changed: Vec<String>,
    failed: Vec<String>,
}

struct Edit {
    path: String,
    old: String,
    new: String,
}

/// What the last replacement did, to take it back.
#[derive(Default)]
pub struct LastReplacement(Mutex<Option<(PathBuf, Vec<Edit>)>>);

fn pattern(query: &str, match_case: bool) -> Result<Regex, Error> {
    if query.is_empty() {
        return Err(Error::Missing);
    }
    RegexBuilder::new(&regex::escape(query)).case_insensitive(!match_case).build().map_err(|_| Error::TooBig)
}

/// Every source file of the project, in alphabetical order.
pub fn sources(root: &Path, extensions: &[&str]) -> Vec<String> {
    let mut files = Vec::new();
    walk(root, &mut |file| {
        let extension = file.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
        if extensions.contains(&extension.as_str()) {
            files.extend(relative(root, file).ok());
        }
    });
    files.sort();
    files
}

pub fn search(root: &Path, query: &str, match_case: bool) -> Result<Found, Error> {
    let pattern = pattern(query, match_case)?;
    let mut found = Found { matches: Vec::new(), total: 0, files: Vec::new(), unread: Vec::new() };
    for path in sources(root, &EXTENSIONS) {
        let Ok(text) = project::read(root, &path) else {
            found.unread.push(path);
            continue;
        };
        let before = found.total;
        for (index, line) in text.split('\n').enumerate() {
            let line = line.strip_suffix('\r').unwrap_or(line);
            for hit in pattern.find_iter(line) {
                found.total += 1;
                if found.matches.len() < MAX_SHOWN {
                    let (start, end) = (&line[..hit.start()], &line[hit.end()..]);
                    let from = start.encode_utf16().count();
                    let skip = start.chars().count().saturating_sub(AROUND);
                    found.matches.push(Match {
                        path: path.clone(),
                        line: index + 1,
                        from,
                        to: from + hit.as_str().encode_utf16().count(),
                        before: start.chars().skip(skip).collect(),
                        text: hit.as_str().to_owned(),
                        after: end.chars().take(AROUND).collect(),
                    });
                }
            }
        }
        if found.total > before {
            found.files.push(path);
        }
    }
    Ok(found)
}

impl LastReplacement {
    /// Replaces in `files` only: the ones the user has seen in the results.
    pub fn replace(
        &self,
        root: &Path,
        query: &str,
        match_case: bool,
        with: &str,
        files: &[String],
    ) -> Result<Replaced, Error> {
        let pattern = pattern(query, match_case)?;
        let mut last = self.0.lock().unwrap();
        let mut edits = Vec::new();
        let mut replaced = Replaced { total: 0, changed: Vec::new(), failed: Vec::new() };
        for path in files {
            let Ok(old) = project::read(root, path) else {
                replaced.failed.push(path.clone());
                continue;
            };
            let count = pattern.find_iter(&old).count();
            let new = pattern.replace_all(&old, NoExpand(with)).into_owned();
            if new == old {
                continue;
            }
            if project::save(root, path, &new, &old).is_err() {
                replaced.failed.push(path.clone());
                continue;
            }
            replaced.total += count;
            replaced.changed.push(path.clone());
            edits.push(Edit { path: path.clone(), old, new });
        }
        *last = Some((root.to_owned(), edits));
        Ok(replaced)
    }

    /// Returns the files that somebody changed in the meantime: they stay as they are.
    pub fn undo(&self, root: &Path) -> Result<Vec<String>, Error> {
        let Some((_, edits)) = self.0.lock().unwrap().take().filter(|(folder, _)| folder == root) else {
            return Err(Error::Missing);
        };
        let kept = edits.into_iter().filter(|e| project::save(root, &e.path, &e.old, &e.new).is_err());
        Ok(kept.map(|e| e.path).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn project(files: &[(&str, &str)]) -> (TempDir, PathBuf) {
        let temp = TempDir::new().unwrap();
        for (path, text) in files {
            let file = temp.path().join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        let root = temp.path().canonicalize().unwrap();
        (temp, root)
    }

    #[test]
    fn finds_words_as_they_are_written() {
        let long = format!("{}È 😀 \\ref{{a}} perché\r\nPERCHÉ $x$", "x".repeat(100));
        let (_temp, root) = project(&[("b.tex", &long), ("a/uno.tex", "nulla"), ("b.log", "\\ref"), (".git/c.tex", "\\ref")]);
        let found = search(&root, "\\REF", false).unwrap();
        assert_eq!((found.total, found.files), (1, vec!["b.tex".to_owned()]));
        let hit = &found.matches[0];
        // È is one unit and the emoji two.
        assert_eq!((hit.line, hit.from, hit.to), (1, 105, 109));
        assert_eq!((hit.before.chars().count(), hit.after.as_str()), (40, "{a} perché"));
        assert_eq!(search(&root, "\\REF", true).unwrap().total, 0);
        assert_eq!(search(&root, "perché", false).unwrap().total, 2);
        assert_eq!(search(&root, "$x$", true).unwrap().matches[0].line, 2);
        assert!(search(&root, "", true).is_err());
    }

    #[test]
    fn replaces_literally_and_takes_it_back() {
        let (_temp, root) = project(&[("a.tex", "vedi $x$\r\n$x$"), ("b.tex", "$x$"), ("c.tex", "$x$")]);
        fs::write(root.join("d.tex"), b"$x$ perch\xe9").unwrap();
        let last = LastReplacement::default();
        assert_eq!(search(&root, "$x$", true).unwrap().unread, ["d.tex"]);
        let files = ["a.tex", "b.tex", "d.tex"].map(str::to_owned);
        let replaced = last.replace(&root, "$x$", true, r"$1 \new\textbf${0}$", &files).unwrap();
        assert_eq!((replaced.total, replaced.failed), (3, vec!["d.tex".to_owned()]));
        let new = r"$1 \new\textbf${0}$";
        assert_eq!(fs::read_to_string(root.join("a.tex")).unwrap(), format!("vedi {new}\r\n{new}"));
        // Not in the list the user saw.
        assert_eq!(fs::read_to_string(root.join("c.tex")).unwrap(), "$x$");

        fs::write(root.join("b.tex"), "di Marco").unwrap();
        assert_eq!(last.undo(&root).unwrap(), ["b.tex"]);
        assert_eq!(fs::read_to_string(root.join("a.tex")).unwrap(), "vedi $x$\r\n$x$");
        assert_eq!(fs::read_to_string(root.join("b.tex")).unwrap(), "di Marco");
        assert!(last.undo(&root).is_err());
    }
}

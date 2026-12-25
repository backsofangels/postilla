//! Joins two versions sentence by sentence, and asks only about what both sides changed.
//! Everything happens in Git's own storage: the project's files are not involved.

use std::fs;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use tempfile::TempDir;

use super::{MAX_TEXT, Repository, parts, refusal, text};
use crate::comments;
use crate::project::Error;

/// Long enough not to be a line of the user's: people draw shorter ones in comments.
const MARK: usize = 97;
/// Ends a sentence that goes on in the same line.
const SAME_LINE: char = '\u{1f}';
/// Stands between sentences, so that changes to two neighbours do not look like one.
const BETWEEN: char = '\u{1e}';
const CONTEXT: usize = 300;

/// The end of a sentence inside a line. Only before a capital: "Fig. 3" and "et al. 2020" stay whole.
static SENTENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"[.!?][)\]}"'”»]*\s+\p{Lu}"#).unwrap());
static SENTENCE_END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"[.!?][)\]}"'”»]*\s*$"#).unwrap());
static SECTION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\(?:chapter|(?:sub)*section)\*?\s*\{([^{}]*)\}").unwrap());

/// A file to decide about.
#[derive(Debug, PartialEq, Serialize)]
pub struct Conflict {
    path: String,
    who: String,
    /// The sentences changed by both. None when only the whole file can be chosen.
    choices: Vec<Choice>,
    /// Whether the file still exists on each side.
    mine: bool,
    theirs: bool,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Choice {
    section: String,
    before: String,
    mine: String,
    theirs: String,
    after: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pick {
    Mine,
    Theirs,
    Both,
}

/// What the user chose, for exactly these two versions.
#[derive(Debug, Deserialize)]
pub struct Resolution {
    pub mine: String,
    pub theirs: String,
    pub picks: Vec<Picks>,
}

#[derive(Debug, Deserialize)]
pub struct Picks {
    path: String,
    picks: Vec<Pick>,
}

struct Side {
    mode: String,
    id: String,
}

/// A path that Git could not join, with what it is on each side.
#[derive(Default)]
struct Clash {
    path: String,
    base: Option<Side>,
    mine: Option<Side>,
    theirs: Option<Side>,
}

#[derive(Debug, PartialEq)]
enum Part {
    Same(String),
    Choice { mine: String, theirs: String },
}

/// One sentence a line, for a program that compares lines.
fn split(text: &str) -> String {
    let mut lines = String::new();
    for line in text.split_inclusive('\n') {
        let mut start = 0;
        let mut add = |piece: &str| {
            lines.push_str(piece.trim_end_matches('\n'));
            if !piece.ends_with('\n') {
                lines.push(SAME_LINE);
            }
            lines.push('\n');
            if SENTENCE_END.is_match(piece) {
                lines.extend([BETWEEN, '\n']);
            }
        };
        for found in SENTENCE.find_iter(line) {
            let capital = found.as_str().chars().next_back().map_or(0, char::len_utf8);
            let end = found.end() - capital;
            add(&line[start..end]);
            start = end;
        }
        add(&line[start..]);
    }
    lines
}

fn whole(lines: &str) -> String {
    lines.replace(&format!("{BETWEEN}\n"), "").replace(&format!("{SAME_LINE}\n"), "")
}

/// Reads what `merge-file` writes.
fn read_parts(output: &str) -> Vec<Part> {
    let mark = |sign: &str| sign.repeat(MARK);
    let (open, middle, close) = (mark("<"), mark("="), mark(">"));
    let mut found = Vec::new();
    let (mut same, mut mine, mut theirs) = (String::new(), String::new(), String::new());
    let mut side = 0;
    for line in output.split_inclusive('\n') {
        if line.starts_with(&open) {
            found.push(Part::Same(whole(&same)));
            same.clear();
            side = 1;
        } else if line.starts_with(&middle) {
            side = 2;
        } else if line.starts_with(&close) {
            found.push(Part::Choice { mine: whole(&mine), theirs: whole(&theirs) });
            (mine, theirs) = Default::default();
            side = 0;
        } else {
            [&mut same, &mut mine, &mut theirs][side].push_str(line);
        }
    }
    found.push(Part::Same(whole(&same)));
    found
}

fn both(mine: &str, theirs: &str) -> String {
    let space = if mine.is_empty() || mine.ends_with(char::is_whitespace) { "" } else { " " };
    format!("{mine}{space}{theirs}")
}

fn choices(sections: &[Part]) -> Vec<Choice> {
    let mut found = Vec::new();
    let mut section = String::new();
    let same = |index: Option<usize>| match index.and_then(|i| sections.get(i)) {
        Some(Part::Same(text)) => text.as_str(),
        _ => "",
    };
    for (index, part) in sections.iter().enumerate() {
        match part {
            Part::Same(text) => {
                if let Some(title) = SECTION.captures_iter(text).last() {
                    section = title[1].to_owned();
                }
            }
            Part::Choice { mine, theirs } => {
                // The rest of the paragraph, on both sides.
                let before = same(index.checked_sub(1)).rsplit("\n\n").next().unwrap_or_default();
                let after = same(Some(index + 1)).split("\n\n").next().unwrap_or_default();
                let skip = before.chars().count().saturating_sub(CONTEXT);
                found.push(Choice {
                    section: section.clone(),
                    before: before.chars().skip(skip).collect(),
                    mine: mine.clone(),
                    theirs: theirs.clone(),
                    after: after.chars().take(CONTEXT).collect(),
                });
            }
        }
    }
    found
}

impl Repository<'_> {
    /// The files of the two versions together, or what the user has to decide first.
    pub(super) fn combine(&self, theirs: &str, picks: &[Picks]) -> Result<Result<String, Vec<Conflict>>, Error> {
        // A new file stays in the folder where its author put it, even if the others renamed that folder.
        let names = "merge.directoryRenames=false";
        // From the top: elsewhere the paths would be relative to the open folder.
        let top = self.top()?;
        let args = ["-C", &top, "-c", names, "merge-tree", "--write-tree", "-z", "--no-messages", "HEAD", theirs];
        let output = self.without_attributes(&args)?;
        let mut lines = parts(&output.stdout).into_iter();
        let tree = lines.next().unwrap_or_default();
        match output.status.code() {
            Some(0) => return Ok(Ok(tree)),
            Some(1) => {}
            Some(129) => return Err(Error::OldGit),
            _ if text(&output.stderr).contains("unrelated histories") => return Err(Error::Unrelated),
            _ => return Err(refusal(&output)),
        }
        let mut clashes: Vec<Clash> = Vec::new();
        for line in lines {
            let Some((side, path)) = line.split_once('\t') else { continue };
            let [mode, id, stage] = side.split(' ').collect::<Vec<_>>()[..] else { continue };
            if clashes.last().is_none_or(|last| last.path != path) {
                clashes.push(Clash { path: path.to_owned(), ..Clash::default() });
            }
            let (Some(clash), side) = (clashes.last_mut(), Side { mode: mode.into(), id: id.into() }) else { continue };
            match stage {
                "1" => clash.base = Some(side),
                "2" => clash.mine = Some(side),
                _ => clash.theirs = Some(side),
            }
        }
        // A disagreement that is not about any file: nothing here can solve it.
        if clashes.is_empty() {
            return Err(Error::GitRefused);
        }
        let (mut conflicts, mut decided) = (Vec::new(), Vec::new());
        for mut clash in clashes {
            clash.mine = self.own(clash.mine, "HEAD", &clash.path)?;
            clash.theirs = self.own(clash.theirs, theirs, &clash.path)?;
            let path = self.inside(clash.path.clone());
            let chosen = picks.iter().find(|p| p.path == path).map_or(&[][..], |p| &p.picks);
            match self.decide(&clash, chosen)? {
                Ok(side) => decided.push((clash.path, side)),
                Err(choices) => conflicts.push(Conflict {
                    who: self.last_author(theirs, &clash.path)?,
                    path,
                    choices,
                    mine: clash.mine.is_some(),
                    theirs: clash.theirs.is_some(),
                }),
            }
        }
        if conflicts.is_empty() { self.write(&tree, &decided).map(Ok) } else { Ok(Err(conflicts)) }
    }

    /// The file as it is in that version. After some renames Git gives its own attempt instead, with
    /// conflict marks in the text.
    fn own(&self, side: Option<Side>, version: &str, path: &str) -> Result<Option<Side>, Error> {
        let marked = |text: String| text.lines().any(|line| line.starts_with("<<<<<<<"));
        if !self.text_of(&side)?.is_some_and(marked) {
            return Ok(side);
        }
        let real = text(&self.run(&["ls-tree", "--full-tree", "-z", version, "--", path])?);
        let fields: Vec<_> = real.split([' ', '\t']).collect();
        Ok(match fields[..] {
            [mode, "blob", id, ..] => Some(Side { mode: mode.into(), id: id.into() }),
            _ => side,
        })
    }

    /// What the file becomes, or the choices that are missing.
    fn decide(&self, clash: &Clash, picks: &[Pick]) -> Result<Result<Option<Side>, Vec<Choice>>, Error> {
        let copy = |side: &Option<Side>| side.as_ref().map(|s| Side { mode: s.mode.clone(), id: s.id.clone() });
        match (&clash.base, &clash.mine, &clash.theirs) {
            (_, None, None) => return Ok(Ok(None)),
            // Nobody deleted this file: for example, both gave another name to the same one.
            (None, Some(_), None) => return Ok(Ok(copy(&clash.mine))),
            (None, None, Some(_)) => return Ok(Ok(copy(&clash.theirs))),
            // Only the name of the commented file changes in a comment, and its text would mean nothing here.
            (_, mine, theirs) if comments::is_message(&clash.path) => {
                return Ok(Ok(copy(if mine.is_some() { mine } else { theirs })));
            }
            _ => {}
        }
        let Some((sections, returns)) = self.sentences(clash)? else {
            return Ok(match picks {
                [Pick::Mine] => Ok(copy(&clash.mine)),
                [Pick::Theirs] => Ok(copy(&clash.theirs)),
                _ => Err(Vec::new()),
            });
        };
        let missing = choices(&sections);
        if missing.len() != picks.len() {
            return Ok(Err(missing));
        }
        let mut picks = picks.iter();
        let mut result: String = sections
            .iter()
            .map(|part| match part {
                Part::Same(text) => text.clone(),
                Part::Choice { mine, theirs } => match picks.next() {
                    Some(Pick::Theirs) => theirs.clone(),
                    Some(Pick::Both) => both(mine, theirs),
                    _ => mine.clone(),
                },
            })
            .collect();
        if returns {
            result = result.replace('\n', "\r\n");
        }
        let id = self.run_with(&["hash-object", "-w", "--no-filters", "--stdin"], Some(result.as_bytes()))?;
        let mode = clash.mine.as_ref().map(|side| side.mode.clone()).unwrap_or_default();
        Ok(Ok(Some(Side { mode, id: text(&id).trim_end().to_owned() })))
    }

    /// The text in sentences, and whether its lines end as on Windows. None if it is not a text on both sides.
    fn sentences(&self, clash: &Clash) -> Result<Option<(Vec<Part>, bool)>, Error> {
        let (Some(mine), Some(theirs)) = (self.text_of(&clash.mine)?, self.text_of(&clash.theirs)?) else {
            return Ok(None);
        };
        let base = self.text_of(&clash.base)?.unwrap_or_default();
        let returns = mine.contains("\r\n");
        let texts = [mine, base, theirs].map(|text| text.replace("\r\n", "\n"));
        let marks = ["<", "=", ">"].map(|sign| sign.repeat(MARK));
        let strange = |text: &String| {
            text.contains([SAME_LINE, BETWEEN]) || marks.iter().any(|mark| text.contains(mark.as_str()))
        };
        if texts.iter().any(strange) {
            return Ok(None);
        }
        let folder = self.scratch()?;
        let files = ["mine", "base", "theirs"].map(|name| folder.path().join(name));
        for (file, text) in files.iter().zip(&texts) {
            fs::write(file, split(text))?;
        }
        let paths = files.each_ref().map(|file| file.to_string_lossy());
        let size = format!("--marker-size={MARK}");
        // The user can prefer another way to show conflicts, but this one is not for reading.
        let args = ["-c", "merge.conflictStyle=merge", "merge-file", "-p", &size, &paths[0], &paths[1], &paths[2]];
        let output = self.output(&args, None)?;
        // The code is the number of conflicts, up to 127.
        if !matches!(output.status.code(), Some(0..=127)) {
            return Err(refusal(&output));
        }
        Ok(Some((read_parts(&text(&output.stdout)), returns)))
    }

    /// Nothing if the user cannot read it: an image, a link, or the note that stands for a large file.
    fn text_of(&self, side: &Option<Side>) -> Result<Option<String>, Error> {
        let Some(Side { mode, id }) = side else { return Ok(None) };
        if !mode.starts_with("100") {
            return Ok(None);
        }
        let size = text(&self.run(&["cat-file", "-s", id])?).trim().parse().unwrap_or(u64::MAX);
        if size > MAX_TEXT {
            return Ok(None);
        }
        let content = String::from_utf8(self.run(&["cat-file", "blob", id])?).ok();
        Ok(content.filter(|text| !text.contains('\0') && !text.starts_with("version https://git-lfs")))
    }

    fn last_author(&self, theirs: &str, path: &str) -> Result<String, Error> {
        let top = self.top()?;
        let range = format!("HEAD..{theirs}");
        let args = ["-C", &top, "log", "-1", "--no-show-signature", "--no-merges", "--format=%an", &range, "--", path];
        Ok(text(&self.run(&args)?).trim().to_owned())
    }

    /// The same tree, with these files as decided.
    fn write(&self, tree: &str, decided: &[(String, Option<Side>)]) -> Result<String, Error> {
        let mut list = String::new();
        for (path, side) in decided {
            let gone = Side { mode: "0".into(), id: "0".repeat(tree.len()) };
            let Side { mode, id } = side.as_ref().unwrap_or(&gone);
            list.push_str(&format!("{mode} {id}\t{path}\0"));
        }
        let (top, folder) = (self.top()?, self.scratch()?);
        // An index of its own: the user's one follows the files on disk.
        let run = |args: &[&str], input: &str| {
            let mut command = self.command(&[&["-C", &top], args].concat());
            command.env("GIT_INDEX_FILE", folder.path().join("index"));
            let output = Self::finish(command, Some(input.as_bytes()))?;
            if output.status.success() { Ok(output.stdout) } else { Err(refusal(&output)) }
        };
        let result = run(&["read-tree", tree], "")
            .and_then(|_| run(&["update-index", "-z", "--index-info"], &list))
            .and_then(|_| run(&["write-tree"], ""));
        Ok(text(&result?).trim_end().to_owned())
    }

    /// A folder for a moment, next to the history and out of the user's sight. Its name is new every
    /// time: a folder can arrive with links where a fixed one would be, to write through them.
    fn scratch(&self) -> Result<TempDir, Error> {
        let git = text(&self.run(&["rev-parse", "--absolute-git-dir"])?);
        Ok(tempfile::Builder::new().prefix("postilla-").tempdir_in(git.trim_end())?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentences_come_back_as_they_were() {
        for text in ["", "\n", "Uno. Due", "Uno. Due.\n\nVedi Fig. 3 di Rossi et al. 2020. Poi \"tre.\" Fine\n", "a\n\n\nb"] {
            assert_eq!(whole(&split(text)), text);
        }
        let lines = split("Vedi Fig. 3. Poi due.\n");
        let lines: Vec<_> = lines.lines().filter(|l| !l.starts_with(BETWEEN)).collect();
        assert_eq!(lines, ["Vedi Fig. 3. \u{1f}", "Poi due."]);
    }

    #[test]
    fn never_writes_where_the_folder_already_has_something() {
        let project = crate::versions::tests::Project::started();
        for name in ["mine", "base", "theirs", "index"] {
            project.write(&format!(".git/postilla/{name}"), "kept");
        }
        let git = project.open();
        let tree = git.run(&["rev-parse", "HEAD^{tree}"]).unwrap();
        git.write(text(&tree).trim_end(), &[]).unwrap();
        let id = git.run(&["rev-parse", "HEAD:main.tex"]).unwrap();
        let side = || Some(Side { mode: "100644".into(), id: text(&id).trim_end().into() });
        let clash = Clash { path: "main.tex".into(), base: side(), mine: side(), theirs: side() };
        assert!(git.sentences(&clash).unwrap().is_some());
        for name in ["mine", "base", "theirs", "index"] {
            assert_eq!(project.read(&format!(".git/postilla/{name}")).unwrap(), "kept");
        }
    }

    #[test]
    fn both_sentences_stay_apart() {
        assert_eq!(both("Uno.", "Due."), "Uno. Due.");
        assert_eq!(both("Uno.\n", "Due.\n"), "Uno.\nDue.\n");
        assert_eq!(both("", "Due."), "Due.");
    }
}

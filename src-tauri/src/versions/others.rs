//! What the others changed since the user last said they had seen it. A private reference, never sent,
//! keeps the version the user had before the first changes arrived.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::Serialize;

use super::{MAX_TEXT, Repository, check_id, parts, text};
use crate::comments::{self, FOLDER};
use crate::project::{Error, relative, resolve};

const SEEN: &str = "refs/postilla/seen";
// shortcut: what is older or beyond these is not marked, raise them if a real project reaches them.
/// The received versions that carry the user's own email: only so are they told from the user's.
const RECEIVED: &str = "refs/postilla/received";
const LIMIT: usize = 1000;
/// One more, to know when the list is cut.
const MAX_VERSIONS: &str = "--max-count=1001";
const MAX_MERGES: usize = 50;
const MAX_PLACES: usize = 500;
const MAX_AUTHOR: usize = 100;

fn short(author: &str) -> String {
    author.chars().take(MAX_AUTHOR).collect()
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Others {
    /// Relative to the open folder.
    pub files: Vec<String>,
    pub places: Vec<Place>,
    /// There are more versions than were looked at.
    pub more: bool,
}

/// Lines of the file as it is on disk, from 1, both included.
#[derive(Debug, PartialEq, Serialize)]
pub struct Place {
    pub from: usize,
    pub to: usize,
    pub author: String,
    pub date: String,
}

struct Commit {
    email: String,
    author: String,
    date: String,
    parents: usize,
    theirs: bool,
}

/// Each version's header with its files, from `log -z --name-only` with a header that starts with `/`.
fn read_log(output: &[u8]) -> (Vec<(String, Vec<String>)>, bool) {
    let mut versions: Vec<(String, Vec<String>)> = Vec::new();
    let mut first = false;
    for part in parts(output) {
        // No path in Git starts with `/`, so a file name cannot pass for the line about a version.
        if let Some(header) = part.strip_prefix('/') {
            if versions.len() == LIMIT {
                return (versions, true);
            }
            versions.push((header.to_owned(), Vec::new()));
            first = true;
        } else if let Some((_, files)) = versions.last_mut() {
            // Git puts one newline after a header: any other is part of the name.
            let name = if first { part.strip_prefix('\n').unwrap_or(&part) } else { &part };
            files.push(name.to_owned());
            first = false;
        }
    }
    (versions, false)
}

/// Only the comments of the open project: a folder of the same name elsewhere holds the user's text.
fn is_comment(path: &str) -> bool {
    let name = path.strip_prefix(FOLDER).and_then(|rest| rest.strip_prefix('/'));
    name.is_some_and(|name| !name.contains('/') && name.ends_with(".json"))
}

impl Repository<'_> {
    fn received(&self) -> Result<HashSet<String>, Error> {
        let output = self.output(&["cat-file", "blob", RECEIVED], None)?;
        let ids = if output.status.success() { text(&output.stdout) } else { String::new() };
        Ok(ids.lines().map(str::to_owned).collect())
    }

    /// Call after `before..theirs` arrived. Never stops a synchronisation.
    pub(super) fn keep_received(&self, before: &str, theirs: &str) {
        let kept = self.setting("user.email").and_then(|me| {
            let range = format!("{before}..{theirs}");
            let log = text(&self.run(&["log", "--no-show-signature", "--format=%H %ae", &range])?);
            let mut ids = self.received()?;
            let found = ids.len();
            let own = log.lines().filter_map(|line| line.split_once(' ')).filter(|(_, email)| Some(*email) == me.as_deref());
            ids.extend(own.map(|(id, _)| id.to_owned()));
            if ids.len() == found {
                return Ok(());
            }
            let list = ids.into_iter().collect::<Vec<_>>().join("\n");
            let blob = self.run_with(&["hash-object", "-w", "--no-filters", "--stdin"], Some(list.as_bytes()))?;
            self.run(&["update-ref", "--no-deref", RECEIVED, text(&blob).trim_end()]).map(drop)
        });
        if let Err(error) = kept {
            eprintln!("changes by others: {error:?}");
        }
    }

    /// The reference, if it still leads to a version before the current one.
    fn seen(&self) -> Result<Option<String>, Error> {
        // A symbolic one was not written here.
        if !self.has_versions()? || self.succeeds(&["symbolic-ref", "-q", SEEN])? {
            return Ok(None);
        }
        let commit = format!("{SEEN}^{{commit}}");
        let output = self.output(&["rev-parse", "-q", "--verify", &commit], None)?;
        let id = text(&output.stdout).trim_end().to_owned();
        let valid = output.status.success()
            && check_id(&id).is_ok()
            && self.succeeds(&["merge-base", "--is-ancestor", &id, "HEAD"])?;
        Ok(valid.then_some(id))
    }

    /// `before` is the version the user had when changes of others arrived. Never stops a synchronisation.
    pub(super) fn keep_seen(&self, before: &str) {
        let kept = self.seen().and_then(|seen| match seen {
            Some(_) => Ok(()),
            // `--no-deref`: a folder can come with this reference pointing at one of the user's branches.
            None => self.run(&["update-ref", "--no-deref", SEEN, before]).map(drop),
        });
        if let Err(error) = kept {
            eprintln!("changes by others: {error:?}");
        }
    }

    pub fn others_seen(&self) -> Result<(), Error> {
        if self.prefix.is_some() {
            self.run(&["update-ref", "--no-deref", "-d", SEEN])?;
            self.run(&["update-ref", "--no-deref", "-d", RECEIVED])?;
        }
        Ok(())
    }

    /// `root` is the open folder, canonical; `path` a file in it.
    pub fn others(&self, root: &Path, path: Option<&str>) -> Result<Others, Error> {
        let mut others = Others::default();
        let Some(seen) = self.seen()? else { return Ok(others) };
        // Also before the author is confirmed: it only says which versions are the user's.
        let me = self.setting("user.email")?;
        let format = "--format=/%H%n%ae%n%an%n%aI%n%P";
        let range = format!("{seen}..HEAD");
        let log = ["log", MAX_VERSIONS, "-z", "--no-show-signature", "--no-renames", "--name-only", "--relative", format, &range];
        let received = self.received()?;
        let mut commits = HashMap::new();
        let (versions, more) = read_log(&self.run(&log)?);
        others.more = more;
        for (header, files) in versions {
            let mut fields = header.split('\n');
            let mut field = || fields.next().unwrap_or_default().to_owned();
            let (id, email, author, date) = (field(), field(), field(), field());
            let parents = field().split_whitespace().count();
            let theirs = Some(&email) != me.as_ref() || received.contains(&id);
            if theirs {
                others.files.extend(files);
            }
            commits.insert(id, Commit { email, author: short(&author), date, parents, theirs });
        }
        others.files.sort();
        others.files.dedup();
        // Anything else under that name, also a deleted one, is a change to show.
        others.files.retain(|path| !(is_comment(path) && comments::is_readable(&root.join(path))));
        if let Some(path) = path {
            let path = relative(root, &resolve(root, path)?)?;
            // A file that is in no version yet has nothing of anyone else.
            let size = self.output(&["cat-file", "-s", &format!("HEAD:./{path}")], None)?;
            let small = size.status.success()
                && text(&size.stdout).trim().parse::<u64>().is_ok_and(|size| size <= MAX_TEXT)
                && root.join(&path).metadata().is_ok_and(|data| data.len() <= MAX_TEXT);
            if small {
                // The list of files stands also when Git cannot say which lines.
                others.places = self.places(&seen, &path, me.as_deref(), &received, &commits).unwrap_or_else(|error| {
                    eprintln!("changes by others: {error:?}");
                    Vec::new()
                });
            }
        }
        Ok(others)
    }

    fn places(
        &self,
        seen: &str,
        path: &str,
        me: Option<&str>,
        received: &HashSet<String>,
        commits: &HashMap<String, Commit>,
    ) -> Result<Vec<Place>, Error> {
        // With no version to start from, only one to stop at, Git blames the file on disk.
        let stop = format!("^{seen}");
        let blamed = self.run(&["blame", "--incremental", "--no-textconv", &stop, "--", path])?;
        let mut merged = HashMap::new();
        let mut places = Vec::new();
        // The line that starts each group, until the `filename` line that ends it.
        let mut group = None;
        for line in text(&blamed).lines() {
            if group.is_none() {
                let mut fields = line.split(' ');
                let id = fields.next().unwrap_or_default().to_owned();
                let mut number = || fields.next().and_then(|field| field.parse::<usize>().ok());
                let (_, from, count) = (number(), number(), number());
                let (Some(from), Some(count)) = (from, count) else { return Err(Error::GitRefused) };
                group = Some((id, from, count));
                continue;
            }
            if !line.starts_with("filename ") {
                continue;
            }
            let Some((id, from, count)) = group.take() else { continue };
            // Not found: older than what was seen, or not in a version yet.
            let Some(commit) = commits.get(&id) else { continue };
            let own = || commit.theirs.then(|| (commit.author.clone(), commit.date.clone()));
            let who = if Some(commit.email.as_str()) == me && commit.parents == 2 {
                // The user's own union of two texts: both changed here.
                if !merged.contains_key(&id) && merged.len() < MAX_MERGES {
                    let other = self.other_side(&id, path, me, received)?;
                    merged.insert(id.clone(), other);
                }
                merged.get(&id).cloned().flatten().or_else(own)
            } else {
                own()
            };
            if let Some((author, date)) = who {
                places.push(Place { from, to: from + count.saturating_sub(1), author, date });
                if places.len() >= MAX_PLACES {
                    break;
                }
            }
        }
        places.sort_by_key(|place| place.from);
        Ok(places)
    }

    /// Who else last changed the file on the side that a merge brought in, and when.
    fn other_side(
        &self,
        merge: &str,
        path: &str,
        me: Option<&str>,
        received: &HashSet<String>,
    ) -> Result<Option<(String, String)>, Error> {
        let range = format!("{merge}^1..{merge}^2");
        let args = ["log", MAX_VERSIONS, "-z", "--no-show-signature", "--format=%H%n%ae%n%an%n%aI", &range, "--", path];
        Ok(parts(&self.run(&args)?).iter().find_map(|version| {
            let mut fields = version.split('\n');
            let (id, email) = (fields.next()?, fields.next()?);
            let found = (short(fields.next()?), fields.next()?.to_owned());
            (Some(email) != me || received.contains(id)).then_some(found)
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::super::sync::tests::{pair, sync};
    use super::super::tests::Project;
    use super::*;
    use std::time::Duration;

    const TEXT: &str = "Primo.\n\nSecondo.\n\nLa casa è rossa. Il tetto è grande.\n\nQuarto.\n";

    /// Anna and Marco with the same file of several lines, and nothing marked.
    fn both() -> (Project, Project) {
        let (anna, marco) = pair();
        anna.write("main.tex", TEXT);
        sync(&anna);
        sync(&marco);
        marco.open().others_seen().unwrap();
        (anna, marco)
    }

    fn change(project: &Project, from: &str, to: &str) {
        let text = project.read("main.tex").unwrap().replace(from, to);
        project.write("main.tex", &text);
    }

    fn others(project: &Project) -> Others {
        project.open().others(&project.root, Some("main.tex")).unwrap()
    }

    fn marks(project: &Project) -> Vec<(usize, usize, String)> {
        others(project).places.into_iter().map(|p| (p.from, p.to, p.author)).collect()
    }

    fn head(project: &Project) -> String {
        project.git(&["rev-parse", "HEAD"])
    }

    #[test]
    fn marks_what_the_colleague_changed_and_adds_up_until_seen() {
        let (anna, marco) = both();
        change(&anna, "Primo.", "Primo di Anna.");
        anna.write("postille/uno.json", "{\"date\": \"2026-01-01\"}\n");
        sync(&anna);
        sync(&marco);
        assert_eq!(marks(&marco), [(1, 1, "anna".to_owned())]);
        assert_eq!(others(&marco).files, ["main.tex"]);
        assert_eq!(marco.open().others(&marco.root, None).unwrap().places, []);

        change(&anna, "Quarto.", "Quarto di Anna.");
        sync(&anna);
        sync(&marco);
        assert_eq!(marks(&marco), [(1, 1, "anna".to_owned()), (7, 7, "anna".to_owned())]);

        // Not saved yet: the lines are those of the file on disk, and the new ones are nobody else's.
        let text = marco.read("main.tex").unwrap();
        marco.write("main.tex", &format!("Mia.\n{text}"));
        assert_eq!(marks(&marco), [(2, 2, "anna".to_owned()), (8, 8, "anna".to_owned())]);

        marco.write("nuovo.tex", "Nuovo.\n");
        assert_eq!(marco.open().others(&marco.root, Some("nuovo.tex")).unwrap().places, []);
        let inner = marco.inner("capitoli");
        assert_eq!(inner.open().others(&inner.root, None).unwrap(), Others::default());

        anna.write("capitoli/metodo.tex", "Metodo di Anna.\n");
        sync(&anna);
        sync(&marco);
        let got = inner.open().others(&inner.root, Some("metodo.tex")).unwrap();
        assert_eq!(got.files, ["metodo.tex"]);
        assert_eq!((got.places[0].from, got.places[0].to, got.places[0].author.as_str()), (1, 1, "anna"));

        marco.open().others_seen().unwrap();
        marco.open().others_seen().unwrap();
        assert_eq!(others(&marco), Others::default());
    }

    #[test]
    fn a_line_both_changed_is_marked_as_the_colleagues() {
        let (anna, marco) = both();
        change(&anna, "rossa", "bianca");
        sync(&anna);
        change(&marco, "grande", "piccolo");
        assert_eq!(sync(&marco).problem, None);
        assert_eq!(marco.read("main.tex").unwrap().lines().nth(4), Some("La casa è bianca. Il tetto è piccolo."));
        // The line is in no version of hers: only the union of the two has it.
        let blamed = marco.git(&["blame", "--porcelain", "-L", "5,5", "--", "main.tex"]);
        assert!(blamed.starts_with(head(&marco).trim_end()), "{blamed}");
        assert_eq!(marks(&marco), [(5, 5, "anna".to_owned())]);
    }

    #[test]
    fn a_colleague_cannot_hide_a_change() {
        let (anna, marco) = both();
        change(&anna, "Primo.", "Primo di Anna.");
        anna.write("capitoli/postille/testo.json", "{}\n");
        anna.raw(&["add", "-A"]);
        anna.raw(&["-c", "user.email=marco@example.org", "commit", "-q", "-m", "x"]);
        anna.raw(&["push", "-q", "origin", "main"]);
        sync(&marco);
        assert_eq!(others(&marco).files, ["capitoli/postille/testo.json", "main.tex"]);
        assert_eq!(marks(&marco).len(), 1);
    }

    #[test]
    fn says_when_the_list_is_cut_and_keeps_names_whole() {
        let (versions, more) = read_log(b"/a\0\n\n/b\0\n/c\0/d\0");
        assert_eq!(versions[0].1, ["\n/b", "\n/c"]);
        assert_eq!((versions.len(), more), (2, false));
        assert!(!read_log(&b"/a\0".repeat(LIMIT)).1);
        assert!(read_log(&b"/a\0".repeat(LIMIT + 1)).1);
    }

    #[test]
    fn marks_nothing_on_the_first_download_and_keeps_the_reference_private() {
        let (anna, marco) = pair();
        assert_eq!(marco.open().others(&marco.root, None).unwrap(), Others::default());
        anna.write("main.tex", "Nuovo.\n");
        sync(&anna);
        sync(&marco);
        assert_eq!(marks(&marco), [(1, 1, "anna".to_owned())]);
        marco.write("main.tex", "Di Marco.\n");
        sync(&marco);
        let shared = marco.git(&["ls-remote", "origin"]);
        assert!(shared.contains("refs/heads/main") && !shared.contains("postilla"), "{shared}");
    }

    #[test]
    fn a_symbolic_reference_is_absent_and_gets_replaced() {
        let (anna, marco) = both();
        marco.git(&["update-ref", "refs/heads/vecchio", "HEAD"]);
        change(&anna, "Primo.", "Primo di Anna.");
        sync(&anna);
        sync(&marco);
        marco.git(&["symbolic-ref", SEEN, "refs/heads/vecchio"]);
        assert_eq!(others(&marco), Others::default());
        change(&anna, "Quarto.", "Quarto di Anna.");
        sync(&anna);
        sync(&marco);
        assert_eq!(marks(&marco), [(7, 7, "anna".to_owned())]);
        let refs = marco.git(&["for-each-ref", "--format=%(refname)%(symref)", SEEN]);
        assert_eq!(refs.trim_end(), SEEN);
    }

    #[test]
    fn lists_the_files_without_places_when_too_big_or_blame_fails() {
        let (anna, marco) = both();
        anna.write("capitoli/metodo.tex", "Metodo.\n");
        change(&anna, "Primo.", "Primo di Anna.");
        sync(&anna);
        sync(&marco);
        // A folder is in the version, and Git cannot blame it.
        let got = marco.open().others(&marco.root, Some("capitoli")).unwrap();
        assert_eq!((got.files.len(), got.places.len()), (2, 0));
        let text = marco.read("main.tex").unwrap();
        marco.write("main.tex", &(text + &"a\n".repeat(MAX_TEXT as usize / 2 + 1)));
        let got = others(&marco);
        assert_eq!((got.files.len(), got.places.len()), (2, 0));
    }

    #[test]
    fn a_search_ends_at_its_limit_and_the_next_one_works() {
        let (_anna, marco) = both();
        let slow = |git: &Repository| {
            std::thread::sleep(Duration::from_millis(300));
            git.others(&marco.root, None)
        };
        assert_eq!(marco.versions.search(&marco.root, Duration::ZERO, slow), Err(Error::Stopped));
        let next = marco.versions.search(&marco.root, Duration::from_secs(60), |git| git.others(&marco.root, None));
        assert_eq!(next, Ok(Others::default()));
    }

    #[test]
    fn a_reference_that_does_not_fit_counts_as_absent_and_moves_no_branch() {
        let (anna, marco) = both();
        let tree = marco.git(&["rev-parse", "HEAD^{tree}"]);
        let apart = marco.git(&["commit-tree", "-m", "Altro", tree.trim_end()]);
        marco.git(&["update-ref", SEEN, apart.trim_end()]);
        assert_eq!(others(&marco), Others::default());

        marco.git(&["symbolic-ref", SEEN, "refs/heads/main"]);
        let before = head(&marco);
        marco.open().others_seen().unwrap();
        assert_eq!(head(&marco), before);

        // Pointing at a branch that is not there: written over, not through.
        marco.git(&["symbolic-ref", SEEN, "refs/heads/altro"]);
        change(&anna, "Primo.", "Primo di Anna.");
        sync(&anna);
        sync(&marco);
        assert_eq!(marks(&marco), [(1, 1, "anna".to_owned())]);
        assert!(!marco.git(&["for-each-ref", "refs/heads"]).contains("altro"));
    }
}

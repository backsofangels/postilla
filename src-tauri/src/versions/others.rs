//! What the others changed since the user last said they had seen it. A private reference, never sent,
//! keeps the version the user had before the first changes arrived.

use std::collections::HashMap;
use std::path::Path;

use serde::Serialize;

use super::{MAX_TEXT, Repository, check_id, parts, text};
use crate::comments;
use crate::project::{Error, relative, resolve};

const SEEN: &str = "refs/postilla/seen";
// shortcut: what is older or beyond these is not marked, raise them if a real project reaches them.
const MAX_VERSIONS: &str = "--max-count=1000";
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
}

impl Repository<'_> {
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
        }
        Ok(())
    }

    /// `root` is the open folder, canonical; `path` a file in it.
    pub fn others(&self, root: &Path, path: Option<&str>) -> Result<Others, Error> {
        let mut others = Others::default();
        let Some(seen) = self.seen()? else { return Ok(others) };
        let me = self.setting("user.email")?;
        // No path in Git starts with `/`, so a file name cannot pass for the line about a version.
        let format = "--format=/%H%n%ae%n%an%n%aI%n%P";
        let range = format!("{seen}..HEAD");
        let log = ["log", MAX_VERSIONS, "-z", "--no-show-signature", "--no-renames", "--name-only", "--relative", format, &range];
        let mut commits = HashMap::new();
        let mut theirs = false;
        for part in parts(&self.run(&log)?) {
            let part = part.trim_start_matches('\n');
            if let Some(header) = part.strip_prefix('/') {
                let mut fields = header.split('\n');
                let mut field = || fields.next().unwrap_or_default().to_owned();
                let (id, email, author, date) = (field(), field(), field(), field());
                let parents = field().split_whitespace().count();
                theirs = Some(&email) != me.as_ref();
                commits.insert(id, Commit { email, author: short(&author), date, parents });
            } else if theirs && !part.is_empty() && !comments::is_message(part) {
                others.files.push(part.to_owned());
            }
        }
        others.files.sort();
        others.files.dedup();
        if let Some(path) = path {
            let path = relative(root, &resolve(root, path)?)?;
            // A file that is in no version yet has nothing of anyone else.
            let size = self.output(&["cat-file", "-s", &format!("HEAD:./{path}")], None)?;
            let small = size.status.success()
                && text(&size.stdout).trim().parse::<u64>().is_ok_and(|size| size <= MAX_TEXT)
                && root.join(&path).metadata().is_ok_and(|data| data.len() <= MAX_TEXT);
            if small {
                // The list of files stands also when Git cannot say which lines.
                others.places = self.places(&seen, &path, me.as_deref(), &commits).unwrap_or_else(|error| {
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
            let who = if Some(commit.email.as_str()) != me {
                Some((commit.author.clone(), commit.date.clone()))
            } else if commit.parents == 2 {
                // The user's own union of two texts: both changed here.
                if !merged.contains_key(&id) && merged.len() < MAX_MERGES {
                    let other = self.other_side(&id, path, me)?;
                    merged.insert(id.clone(), other);
                }
                merged.get(&id).cloned().flatten()
            } else {
                None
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
    fn other_side(&self, merge: &str, path: &str, me: Option<&str>) -> Result<Option<(String, String)>, Error> {
        let range = format!("{merge}^1..{merge}^2");
        let args = ["log", MAX_VERSIONS, "-z", "--no-show-signature", "--format=%ae%n%an%n%aI", &range, "--", path];
        Ok(parts(&self.run(&args)?).iter().find_map(|version| {
            let mut fields = version.split('\n');
            let email = fields.next()?;
            let found = (short(fields.next()?), fields.next()?.to_owned());
            (Some(email) != me).then_some(found)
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
        anna.write("postille/uno.json", "{}\n");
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

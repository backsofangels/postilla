//! Shares the versions with the collaborators, through the remote repository the project already has.
//! The files change once, when the result is known, and only if every change fits with the others.

use std::env;
use std::fs;
use std::path::Path;
use std::process::{Output, Stdio};

use serde::Serialize;

use super::{Author, Repository, parts, refusal, text};
use crate::project::Error;

/// Someone else can send a version between our reading and our sending.
const TRIES: usize = 3;

/// Where the collaborators are.
struct Shared {
    remote: String,
    /// The user's own line of work, and the one it corresponds to.
    branch: String,
    theirs: String,
    known: bool,
}

/// What happened. More than one thing can be true: versions received, but not sent.
#[derive(Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Synced {
    saved: bool,
    received: Vec<String>,
    sent: bool,
    /// Files changed on both sides in the same place.
    conflicts: Vec<String>,
    /// Files on disk, in no version, that the received ones would replace.
    in_the_way: Vec<String>,
    problem: Option<Error>,
}

/// Why the collaborators cannot be reached.
fn unreachable(output: &Output) -> Error {
    const ACCESS: &[&str] = &[
        "Authentication failed",
        "could not read Username",
        "could not read Password",
        "Permission denied",
        "Host key verification failed",
        "does not appear to be a git repository",
        "returned error: 401",
        "returned error: 403",
        "not found",
        "denied",
    ];
    const OFFLINE: &[&str] = &["unable to access", "Could not resolve", "Connection ", "timed out", "hung up"];
    let message = text(&output.stderr);
    let has = |words: &[&str]| words.iter().any(|word| message.contains(word));
    match () {
        _ if has(ACCESS) => Error::NoAccess,
        _ if has(OFFLINE) => Error::Offline,
        _ => refusal(output),
    }
}

/// An address without the name and the password it may contain.
fn readable(address: &str) -> String {
    let address = address.split_once("://").map_or(address, |(_, rest)| rest);
    let address = address.rsplit_once('@').map_or(address, |(_, rest)| rest);
    let address = address.split(['?', '#']).next().unwrap_or_default();
    address.trim_end_matches('/').trim_end_matches(".git").to_owned()
}

impl Repository<'_> {
    fn network(&self, args: &[&str]) -> Result<Output, Error> {
        let mut command = self.command(args);
        let chosen = ["GIT_SSH_COMMAND", "GIT_SSH"].iter().any(|name| env::var_os(name).is_some());
        if !chosen && self.setting("core.sshCommand")?.is_none() {
            // Otherwise SSH can wait forever for an answer to a question nobody sees.
            command.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
        }
        self.network.run(command.stdin(Stdio::null()))
    }

    fn shared(&self) -> Result<Shared, Error> {
        if self.prefix.is_none() {
            return Err(Error::NoShared);
        }
        self.check_ready()?;
        let branch = text(&self.run(&["symbolic-ref", "--short", "HEAD"])?).trim_end().to_owned();
        let setting = |name: &str| self.setting(&format!("branch.{branch}.{name}"));
        if let (Some(remote), Some(theirs)) = (setting("remote")?, setting("merge")?)
            && remote != "."
        {
            return Ok(Shared { remote, branch, theirs, known: true });
        }
        let remotes = text(&self.run(&["remote"])?);
        let mut names = remotes.lines();
        let remote = match (names.next(), names.next()) {
            (Some(only), None) => only,
            _ => remotes.lines().find(|name| *name == "origin").ok_or(Error::NoShared)?,
        };
        let theirs = format!("refs/heads/{branch}");
        Ok(Shared { remote: remote.to_owned(), branch, theirs, known: false })
    }

    /// Where the versions go, in words the user can recognise.
    pub fn place(&self) -> Result<String, Error> {
        let remote = self.shared()?.remote;
        let address = self.output(&["remote", "get-url", "--push", &remote], None)?;
        Ok(readable(if address.status.success() { text(&address.stdout) } else { remote }.trim()))
    }

    /// `message` names the version with the user's changes, `joined` the one that unites them with the others.
    pub fn sync(&self, message: &str, joined: &str, author: Option<Author>) -> Result<Synced, Error> {
        self.network.start();
        let shared = self.shared()?;
        if author.is_some() {
            self.check_author(&author)?;
            self.set_author(author)?;
        }
        let mut synced = Synced::default();
        let unsaved = self.unsaved()?.0;
        if !unsaved.is_empty() {
            self.check_author(&None)?;
            self.record(message, &unsaved)?;
            synced.saved = true;
        }
        if self.has_versions()? {
            // Git would refuse to replace files where only the line endings differ.
            self.run(&["add", "-u", "--", "."])?;
        }
        match self.exchange(&shared, joined, &mut synced) {
            Err(Error::NoAuthor) => return Err(Error::NoAuthor),
            result => synced.problem = result.err(),
        }
        Ok(synced)
    }

    fn exchange(&self, shared: &Shared, joined: &str, synced: &mut Synced) -> Result<(), Error> {
        for _ in 0..TRIES {
            let theirs = self.fetch(shared)?;
            if let Some(theirs) = &theirs
                && !self.receive(theirs, joined, synced)?
            {
                return Ok(());
            }
            if !self.has_versions()? {
                return Err(Error::NoChanges);
            }
            let mine = text(&self.run(&["rev-parse", "HEAD"])?).trim_end().to_owned();
            if theirs.as_ref() == Some(&mine) {
                return Ok(());
            }
            if self.send(shared, &mine)? {
                synced.sent = true;
                return Ok(());
            }
        }
        Err(Error::NotSent)
    }

    /// The last version of the collaborators, or nothing if the shared project is still empty.
    fn fetch(&self, shared: &Shared) -> Result<Option<String>, Error> {
        let options = ["fetch", "-q", "--no-tags", "--no-recurse-submodules", "--"];
        let output = self.network(&[&options[..], &[&shared.remote, &shared.theirs]].concat())?;
        if output.status.success() {
            return Ok(Some(text(&self.run(&["rev-parse", "FETCH_HEAD"])?).trim_end().to_owned()));
        }
        if !text(&output.stderr).contains("couldn't find remote ref") {
            return Err(unreachable(&output));
        }
        let lines = self.network(&["ls-remote", "-q", "--heads", "--", &shared.remote])?;
        if !lines.status.success() {
            return Err(unreachable(&lines));
        }
        // Sending to a new place would hide the versions where nobody looks.
        if lines.stdout.is_empty() { Ok(None) } else { Err(Error::NoCounterpart) }
    }

    /// False if the two sides do not fit together. In that case no file has changed.
    fn receive(&self, theirs: &str, joined: &str, synced: &mut Synced) -> Result<bool, Error> {
        let started = self.has_versions()?;
        if started && self.succeeds(&["merge-base", "--is-ancestor", theirs, "HEAD"])? {
            return Ok(true);
        }
        let next = if !started || self.succeeds(&["merge-base", "--is-ancestor", "HEAD", theirs])? {
            theirs.to_owned()
        } else {
            self.check_author(&None)?;
            let args = ["merge-tree", "--write-tree", "-z", "--name-only", "--no-messages", "HEAD", theirs];
            let output = self.output(&args, None)?;
            let mut lines = parts(&output.stdout).into_iter();
            let tree = lines.next().unwrap_or_default();
            match output.status.code() {
                Some(0) => self.join(&tree, theirs, joined)?,
                Some(1) => {
                    synced.conflicts = lines.map(|path| self.inside(path)).collect();
                    return Ok(false);
                }
                Some(129) => return Err(Error::OldGit),
                _ if text(&output.stderr).contains("unrelated histories") => return Err(Error::Unrelated),
                _ => return Err(refusal(&output)),
            }
        };
        let received = self.difference_of_names(&next)?;
        synced.in_the_way = self.advance(&next)?;
        if !synced.in_the_way.is_empty() {
            return Ok(false);
        }
        synced.received.extend(received);
        Ok(true)
    }

    /// Git counts these paths from the top of the repository.
    fn inside(&self, path: String) -> String {
        let prefix = self.prefix.as_deref().unwrap_or_default();
        path.strip_prefix(prefix).map(str::to_owned).unwrap_or(path)
    }

    /// The version that follows both the user's last one and `theirs`.
    fn join(&self, tree: &str, theirs: &str, message: &str) -> Result<String, Error> {
        let id = self.run(&["commit-tree", "-p", "HEAD", "-p", theirs, "-m", message, tree])?;
        Ok(text(&id).trim_end().to_owned())
    }

    /// The user's last version, or an empty one before the first.
    fn last(&self) -> Result<String, Error> {
        if self.has_versions()? {
            return Ok("HEAD".to_owned());
        }
        Ok(text(&self.run_with(&["hash-object", "-t", "tree", "--stdin"], Some(b""))?).trim_end().to_owned())
    }

    fn difference_of_names(&self, next: &str) -> Result<Vec<String>, Error> {
        let args = ["diff-tree", "-r", "-z", "--no-renames", "--name-only", "--relative", &self.last()?, next];
        Ok(parts(&self.run(&args)?))
    }

    /// Goes on to a version that contains the user's last one. Returns the files that stopped it.
    fn advance(&self, next: &str) -> Result<Vec<String>, Error> {
        let last = self.last()?;
        let args = ["merge", "-q", "--ff-only", "--no-autostash", "--no-overwrite-ignore", next];
        let output = self.output(&args, None)?;
        if output.status.success() {
            return Ok(Vec::new());
        }
        // Git lists the files it refuses to replace, and then it has not touched any.
        let message = text(&output.stderr);
        let refused: Vec<_> = message.lines().filter_map(|l| l.strip_prefix('\t')).map(str::to_owned).collect();
        if refused.is_empty() {
            self.go_back(&last, next)?;
            return Err(refusal(&output));
        }
        Ok(refused.into_iter().map(|path| self.inside(path)).collect())
    }

    /// Takes back an `advance` that stopped halfway, for example because of a file open elsewhere.
    /// Only what is exactly as in `next` goes back: anything else is not from there.
    fn go_back(&self, last: &str, next: &str) -> Result<(), Error> {
        let top = text(&self.run(&["rev-parse", "--show-toplevel"])?).trim_end().to_owned();
        let changes = parts(&self.run(&["diff-tree", "-r", "-z", "--no-renames", last, next])?);
        for change in changes.chunks_exact(2) {
            let (fields, path) = (change[0].split(' ').collect::<Vec<_>>(), &change[1]);
            let [_, _, _, new, kind] = fields[..] else { continue };
            let file = Path::new(&top).join(path);
            let arrived = if kind == "D" {
                file.symlink_metadata().is_err()
            } else {
                let filter = format!("--path={path}");
                file.is_file() && {
                    let id = self.output(&["-C", &top, "hash-object", &filter, "--", path], None)?;
                    text(&id.stdout).trim_end() == new
                }
            };
            if !arrived {
                continue;
            }
            if kind == "A" {
                fs::remove_file(file)?;
            } else {
                let source = format!("--source={last}");
                self.run(&["-C", &top, "restore", &source, "--staged", "--worktree", "--", path])?;
            }
        }
        Ok(())
    }

    /// False if someone else sent a version in the meantime.
    fn send(&self, shared: &Shared, mine: &str) -> Result<bool, Error> {
        let what = format!("{mine}:{}", shared.theirs);
        let options = ["push", "--porcelain", "--no-follow-tags", "--recurse-submodules=no", "--"];
        let output = self.network(&[&options[..], &[&shared.remote, &what]].concat())?;
        if output.status.success() {
            if !shared.known {
                self.run(&["config", "--local", &format!("branch.{}.remote", shared.branch), &shared.remote])?;
                self.run(&["config", "--local", &format!("branch.{}.merge", shared.branch), &shared.theirs])?;
            }
            return Ok(true);
        }
        let answer = text(&output.stdout);
        // Two versions sent in the same instant: the shared project was changing under ours.
        if ["cannot lock ref", "failed to update ref"].iter().any(|words| answer.contains(words)) {
            Ok(false)
        } else if answer.contains("[remote rejected]") {
            refusal(&output);
            Err(Error::PushRefused)
        } else if answer.contains("[rejected]") {
            Ok(false)
        } else {
            Err(unreachable(&output))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::Project;
    use super::*;
    use std::time::Duration;

    fn author(name: &str) -> Option<Author> {
        Some(Author { name: name.into(), email: format!("{name}@example.org") })
    }

    /// An empty shared project, Anna who has just sent hers, and Marco who has just received it.
    fn pair() -> (Project, Project) {
        let anna = Project::started();
        let shared = anna.outside("condiviso.git");
        anna.git(&["init", "-q", "--bare", "-b", "main", &shared]);
        anna.git(&["remote", "add", "origin", &shared]);
        assert_eq!(sync(&anna), Synced { sent: true, ..Synced::default() });
        let marco = Project::empty();
        marco.git_init();
        marco.git(&["remote", "add", "origin", &shared]);
        let got = sync(&marco);
        assert_eq!((got.received.len(), got.problem), (3, None));
        assert_eq!(marco.read("main.tex").unwrap(), "Uno due tre.\n");
        (anna, marco)
    }

    fn sync(project: &Project) -> Synced {
        let name = if project.read("anna").is_some() { "anna" } else { "marco" };
        project.open().sync("Modifiche", "Riuniti", author(name)).unwrap()
    }

    #[test]
    fn joins_changes_that_fit_together() {
        let (anna, marco) = pair();
        assert_eq!(sync(&anna), Synced::default());
        // Another program can change only the line endings.
        marco.git(&["config", "core.autocrlf", "true"]);
        marco.write("main.tex", "Uno due tre.\r\n");
        anna.write("main.tex", "Uno due tre, quattro.\n");
        assert_eq!(sync(&anna), Synced { saved: true, sent: true, ..Synced::default() });

        marco.write("capitoli/metodo.tex", "Altro metodo.\n");
        marco.write("nuovo è.tex", "Nuovo.\n");
        let received = vec!["main.tex".to_owned()];
        assert_eq!(sync(&marco), Synced { saved: true, sent: true, received, ..Synced::default() });
        assert_eq!(marco.messages()[..2], ["Riuniti", "Modifiche"]);
        assert!(marco.clean());

        assert_eq!(sync(&anna).received, ["capitoli/metodo.tex", "nuovo è.tex"]);
        for path in ["main.tex", "capitoli/metodo.tex", "nuovo è.tex"] {
            assert_eq!(anna.read(path), marco.read(path));
        }
        assert_eq!(anna.git(&["rev-parse", "HEAD"]), marco.git(&["rev-parse", "HEAD"]));
    }

    #[test]
    fn stops_without_touching_the_files_when_both_changed_the_same_text() {
        let (anna, marco) = pair();
        anna.write("main.tex", "Uno di Anna.\n");
        anna.write("capitoli/metodo.tex", "Metodo di Anna.\n");
        sync(&anna);
        marco.write("main.tex", "Uno di Marco.\n");
        let stopped = sync(&marco);
        assert_eq!(stopped, Synced { saved: true, conflicts: vec!["main.tex".into()], ..Synced::default() });
        assert_eq!(marco.read("main.tex").unwrap(), "Uno di Marco.\n");
        assert_eq!(marco.read("capitoli/metodo.tex").unwrap(), "Perché il metodo è così.\n");
        assert_eq!(marco.messages()[0], "Modifiche");
        assert!(marco.clean() && marco.open().check_ready().is_ok());
        assert_eq!(sync(&marco).conflicts, ["main.tex"]);
    }

    #[test]
    fn never_replaces_files_that_are_in_no_version() {
        let (anna, marco) = pair();
        anna.write("dati.txt", "Di Anna.\n");
        sync(&anna);
        marco.write(".git/info/exclude", "dati.txt\n");
        marco.write("dati.txt", "Solo mio.\n");
        assert_eq!(sync(&marco).in_the_way, ["dati.txt"]);
        assert_eq!(marco.read("dati.txt").unwrap(), "Solo mio.\n");
    }

    #[test]
    fn keeps_out_of_the_way_of_changes_outside_the_open_folder() {
        let (anna, marco) = pair();
        anna.write("main.tex", "Di Anna.\n");
        anna.write("capitoli/metodo.tex", "Metodo di Anna.\n");
        sync(&anna);
        marco.write("main.tex", "Non salvato.\n");
        let inner = marco.inner("capitoli");
        assert_eq!(sync(&inner).in_the_way, ["main.tex"]);
        assert_eq!(inner.read("metodo.tex").unwrap(), "Perché il metodo è così.\n");
        marco.git(&["restore", "main.tex"]);
        let done = sync(&inner);
        assert_eq!((done.received, done.in_the_way, done.problem), (vec!["metodo.tex".into()], vec![], None));
        assert_eq!(marco.read("main.tex").unwrap(), "Di Anna.\n");
    }

    #[test]
    fn tries_again_when_someone_sends_first() {
        let (anna, marco) = pair();
        anna.write("main.tex", "Di Anna.\n");
        anna.save("Di Anna");
        marco.write("capitoli/metodo.tex", "Di Marco.\n");
        marco.save("Di Marco");
        // Anna sends just before Marco does, once.
        let anna_sends = format!(
            "test -e .git/once && exit 0\ntouch .git/once\nunset GIT_DIR\ngit -C '{}' push -q origin main",
            anna.outside("Tesi perché no").replace('\\', "/")
        );
        marco.hook("pre-push", &anna_sends);
        let result = sync(&marco);
        assert_eq!(result, Synced { sent: true, received: vec!["main.tex".into()], ..Synced::default() });
    }

    #[test]
    fn explains_what_does_not_correspond() {
        let alone = Project::started();
        assert_eq!(alone.open().place().unwrap_err(), Error::NoShared);

        let (anna, marco) = pair();
        marco.git(&["checkout", "-q", "-b", "master"]);
        assert_eq!(sync(&marco).problem, Some(Error::NoCounterpart));

        alone.git(&["remote", "add", "origin", &anna.outside("condiviso.git")]);
        assert_eq!(sync(&alone).problem, Some(Error::Unrelated));
        assert_eq!(alone.read("main.tex").unwrap(), "Uno due tre.\n");

        let refuse = anna.outside("condiviso.git/hooks/pre-receive");
        super::super::tests::script(Path::new(&refuse), "exit 1");
        anna.write("main.tex", "Rifiutato.\n");
        let refused = sync(&anna);
        assert_eq!((refused.saved, refused.sent, refused.problem), (true, false, Some(Error::PushRefused)));

        anna.git(&["remote", "set-url", "origin", &anna.outside("manca.git")]);
        assert_eq!(sync(&anna).problem, Some(Error::NoAccess));
        // Nobody listens on this port.
        anna.git(&["remote", "set-url", "origin", "http://127.0.0.1:9/articolo.git"]);
        assert_eq!(sync(&anna).problem, Some(Error::Offline));
    }

    #[test]
    fn hides_names_and_passwords_of_the_address() {
        assert_eq!(readable("https://anna:se@greto@github.com/gruppo/articolo.git"), "github.com/gruppo/articolo");
        assert_eq!(readable("git@github.com:gruppo/articolo.git"), "github.com:gruppo/articolo");
    }

    #[test]
    fn can_be_interrupted() {
        let (anna, _marco) = pair();
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/articolo.git", silent.local_addr().unwrap());
        anna.git(&["remote", "set-url", "origin", &address]);
        std::thread::scope(|scope| {
            let run = scope.spawn(|| sync(&anna));
            let _connection = silent.accept().unwrap();
            std::thread::sleep(Duration::from_millis(200));
            anna.versions.stop();
            assert_eq!(run.join().unwrap().problem, Some(Error::Stopped));
        });
    }

    /// Windows does not replace a file that another program keeps for itself.
    #[cfg(windows)]
    #[test]
    fn goes_back_when_a_file_is_locked() {
        use std::os::windows::fs::OpenOptionsExt;
        let (anna, marco) = pair();
        anna.write("a prima.tex", "Nuovo.\n");
        anna.write("capitoli/metodo.tex", "Di Anna.\n");
        anna.write("main.tex", "Di Anna.\n");
        sync(&anna);
        let before = marco.git(&["rev-parse", "HEAD"]);
        let locked = fs::OpenOptions::new().read(true).share_mode(1).open(marco.root.join("main.tex")).unwrap();
        assert_eq!(sync(&marco).problem, Some(Error::GitLocked));
        assert_eq!(marco.read("capitoli/metodo.tex").unwrap(), "Perché il metodo è così.\n");
        assert!(marco.read("a prima.tex").is_none() && marco.clean());
        assert_eq!(marco.git(&["rev-parse", "HEAD"]), before);
        drop(locked);
        assert_eq!(sync(&marco).received.len(), 3);
    }
}

//! Shares the versions with the collaborators, through the remote repository the project already has.
//! The files change once, when the result is known, and only if every change fits with the others.

use std::env;
use std::fs;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde::Serialize;

use super::conflicts::{Conflict, Resolution};
use super::download::clean;
use super::{Author, Repository, check_id, folder_path, parts, refusal, stays_inside, text};
use crate::accounts::{Login, origin};
use crate::project::{Error, resolve};

/// Someone else can send a version between our reading and our sending.
const TRIES: usize = 3;

/// Where the collaborators are.
pub(super) struct Shared {
    pub(super) remote: String,
    /// The user's own line of work, and the one it corresponds to.
    branch: String,
    theirs: String,
    known: bool,
}

/// What happened. More than one thing can be true: versions received, but not sent.
#[derive(Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Synced {
    pub(super) saved: bool,
    pub(super) received: Vec<String>,
    pub(super) sent: bool,
    /// What both sides changed in the same sentence, and the two versions it comes from.
    conflicts: Vec<Conflict>,
    between: Option<[String; 2]>,
    /// Files on disk, in no version, that the received ones would replace.
    in_the_way: Vec<String>,
    pub(super) problem: Option<Error>,
}

/// Said here, or the folder's `remote.*.uploadpack` would choose the program.
pub(super) const UPLOAD_PACK: &str = "--upload-pack=git-upload-pack";

/// Whether the other side did not recognise the user, or does not let them in.
fn no_access(output: &Output) -> bool {
    matches!(problem(output), Some(Error::NoAccess))
}

/// Why the collaborators cannot be reached.
pub(super) fn unreachable(output: &Output) -> Error {
    problem(output).unwrap_or_else(|| refusal(output))
}

fn problem(output: &Output) -> Option<Error> {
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
    const UNTRUSTED: &[&str] = &[
        "SSL certificate",
        "SSL: certificate",
        "SSL: no alternative certificate",
        "server certificate",
        "certificate signer not trusted",
        "failed to match connection hostname",
        "SEC_E_UNTRUSTED_ROOT",
        "SEC_E_WRONG_PRINCIPAL",
        "SEC_E_CERT_EXPIRED",
        "CERT_E_",
        "CERT_TRUST_",
        "CRYPT_E_NO_REVOCATION_CHECK",
        "CRYPT_E_REVOCATION_OFFLINE",
    ];
    const DISK: &[&str] = &[": Permission denied", ": No space left on device", ": Read-only file system"];
    const OFFLINE: &[&str] = &["unable to access", "Could not resolve", "Connection ", "timed out", "hung up"];
    let message = text(&output.stderr);
    let has = |words: &[&str]| words.iter().any(|word| message.contains(word));
    // Git speaks of this computer in its own lines. SSH and the other side have lines of theirs.
    let disk = |line: &str| {
        (line.starts_with("fatal: ") || line.starts_with("error: "))
            && !line.contains("unable to access 'http")
            && DISK.iter().any(|end| line.trim_end().ends_with(end))
    };
    match () {
        _ if has(&["transport '"]) && has(&["' not allowed"]) => Some(Error::OnlyServers),
        _ if message.lines().any(disk) && !has(&["Could not read from remote repository"]) => {
            refusal(output);
            Some(Error::Io)
        }
        _ if has(UNTRUSTED) => Some(Error::Untrusted),
        _ if has(ACCESS) => Some(Error::NoAccess),
        _ if has(OFFLINE) => Some(Error::Offline),
        _ => None,
    }
}

/// An address without the name and the password it may contain.
pub(super) fn readable(address: &str) -> String {
    // A `@` in the path must not hide where the address really leads.
    let mut scheme = "";
    let address = match address.split_once("://") {
        Some((found, rest)) => {
            // Without encryption the user has to see it.
            if found.eq_ignore_ascii_case("http") {
                scheme = "http://";
            }
            let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
            host.rsplit_once('@').map_or(host, |(_, rest)| rest).to_owned() + path
        }
        None => address.split_once('@').map_or(address, |(_, rest)| rest).to_owned(),
    };
    let address = address.split(['?', '#']).next().unwrap_or_default();
    scheme.to_owned() + address.trim_end_matches('/').trim_end_matches(".git")
}

impl Repository<'_> {
    /// A command that reaches other computers, and never asks in a terminal.
    pub(super) fn online(&self, args: &[&str]) -> Result<Command, Error> {
        let mut command = self.command(args);
        let chosen = ["GIT_SSH_COMMAND", "GIT_SSH"].iter().any(|name| env::var_os(name).is_some());
        if !chosen && self.setting("core.sshCommand")?.is_none() {
            // Otherwise SSH can wait forever for an answer to a question nobody sees.
            command.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
        }
        command.stdin(Stdio::null());
        Ok(command)
    }

    /// Runs a command that reaches `address`: as the user of Postilla there, or else as anyone on this computer.
    pub(super) fn reach(&self, address: &str, args: &[&str], more: &[(&str, &str)]) -> Result<Output, Error> {
        let run = |mut command: Command| self.network.run(command.envs(more.iter().copied()));
        let server = origin(address).unwrap_or_default();
        let (first, problem) = match self.accounts.login(&server) {
            Ok(None) => return run(self.online(args)?),
            Ok(Some(login)) => {
                let output = self.network.run(&mut self.online_as(&server, &login, args, more)?)?;
                // The settings of the user turn this address into another one, where the token is of no use.
                if text(&output.stderr).contains("fatal: transport '") {
                    return run(self.online(args)?);
                }
                // GitHub lets an app write everything but the instructions for its own robots.
                let robots = text(&output.stdout).contains("without `workflow` scope");
                if output.status.success() || !(robots || no_access(&output)) {
                    return Ok(output);
                }
                (Some(output), Error::NoAccess)
            }
            Err(error) => (None, error),
        };
        // An organisation may let in the credentials of the computer and not Postilla. No window appears:
        // the user has already signed in.
        let mut command = self.online(args)?;
        command.envs([("GCM_INTERACTIVE", "never"), ("GIT_ASKPASS", ""), ("SSH_ASKPASS", "")]);
        let second = run(command)?;
        if second.status.success() { Ok(second) } else { first.ok_or(problem) }
    }

    /// The token travels in a variable and only towards `server`, for Git compares protocol, name and port.
    /// The empty helper before ours forgets the others, or Git would tell them to keep the token or to
    /// delete the user's password. Whatever `more` says, a server cannot send Git to a less safe protocol.
    pub(super) fn online_as(&self, server: &str, login: &Login, args: &[&str], more: &[(&str, &str)]) -> Result<Command, Error> {
        const HELPER: &str = "!f() { test \"$1\" = get && printf 'username=%s\\npassword=%s\\n' \
                              \"$POSTILLA_USER\" \"$POSTILLA_TOKEN\"; }; f";
        let none = format!("credential.{server}.helper=");
        let ours = format!("{none}{HELPER}");
        let verify = format!("http.{server}.sslVerify=true");
        // Only the hooks of a push are the user's to run: no other command that holds the token starts one.
        let hooks: &[&str] = if args.first() == Some(&"push") { &[] } else { &["-c", "core.hooksPath=/dev/null"] };
        let mut command = self.online(&[&["-c", &none, "-c", &ours, "-c", &verify][..], hooks, args].concat())?;
        let protocol = server.split("://").next().unwrap_or_default();
        command
            .envs(more.iter().copied())
            .env("GIT_ALLOW_PROTOCOL", protocol)
            .envs([("POSTILLA_USER", login.git_user()), ("POSTILLA_TOKEN", &login.token), ("GIT_TRACE_REDACT", "1")])
            .env_remove("GIT_SSL_NO_VERIFY");
        Ok(command)
    }

    fn network(&self, shared: &Shared, push: bool, args: &[&str]) -> Result<Output, Error> {
        self.reach(&self.address(&shared.remote, push)?, args, &[])
    }

    /// Where a remote leads. Git also accepts an address in place of its name.
    pub(super) fn address(&self, remote: &str, push: bool) -> Result<String, Error> {
        let args: &[&str] = if push { &["remote", "get-url", "--push", "--", remote] } else { &["remote", "get-url", "--", remote] };
        let output = self.output(args, None)?;
        Ok(if output.status.success() { text(&output.stdout).trim().to_owned() } else { remote.to_owned() })
    }

    pub(super) fn shared(&self) -> Result<Shared, Error> {
        let shared = self.line()?;
        // Looking at a network folder is enough to contact it.
        if self.network_remote {
            return Err(Error::OnlyServers);
        }
        // The user is shown one place, and sending would reach them all.
        let output = self.output(&["remote", "get-url", "--push", "--all", "--", &shared.remote], None)?;
        if output.status.success() && text(&output.stdout).lines().count() > 1 {
            return Err(Error::UnsafeSettings);
        }
        Ok(shared)
    }

    fn line(&self) -> Result<Shared, Error> {
        if self.prefix.is_none() {
            return Err(Error::NoShared);
        }
        self.check_ready()?;
        let branch = text(&self.run(&["symbolic-ref", "--short", "HEAD"])?).trim_end().to_owned();
        let (remote, theirs) = self.chosen_remote(&branch)?;
        let known = theirs.is_some();
        let theirs = theirs.unwrap_or_else(|| format!("refs/heads/{branch}"));
        let remote = match remote {
            Some(remote) => remote,
            None if self.run(&["remote"])?.is_empty() => return Err(Error::NoShared),
            None => return Err(Error::Unclear),
        };
        Ok(Shared { remote, branch, theirs, known })
    }

    /// A folder that reads from one computer and, by its own settings, sends to another, or without
    /// encryption, is refused.
    fn check_push_host(&self, remote: &str) -> Result<(), Error> {
        let key = format!("remote.{remote}.pushurl");
        let listing = super::parts(&self.run(&["config", "--show-scope", "--null", "--list"])?);
        let own = listing.as_chunks::<2>().0.iter().any(|[scope, entry]| {
            matches!(scope.as_str(), "local" | "worktree") && entry.split_once('\n').is_some_and(|(name, _)| name == key || name.starts_with("url."))
        });
        let (fetch, push) = self.addresses(remote)?;
        let scheme = |address: &str, scheme: &str| address.to_ascii_lowercase().starts_with(scheme);
        // An address in place of a name has nothing to compare: the settings could still rewrite it.
        let elsewhere = fetch.is_empty() || push.is_empty() || push.iter().any(|to| {
            fetch.iter().any(|from| {
                super::host(from) != super::host(to) || (scheme(from, "https://") && scheme(to, "http://"))
            })
        });
        if own && elsewhere { Err(Error::UnsafeSettings) } else { Ok(()) }
    }

    /// Where the versions go, in words the user can recognise.
    pub fn place(&self) -> Result<String, Error> {
        let remote = self.shared()?.remote;
        let (fetch, push) = self.addresses(&remote)?;
        let shown = |found: &[String]| readable(found.first().unwrap_or(&remote).trim());
        let (fetch, push) = (shown(&fetch), shown(&push));
        // Received from one place and sent to another: the user has to see both.
        Ok(if fetch == push { push } else { format!("⇣ {fetch} ⇡ {push}") })
    }

    /// What a `sync` would contact: a line that names the folder and the addresses, without passwords.
    pub fn contact(&self) -> Result<String, Error> {
        let remote = self.shared()?.remote;
        self.check_push_host(&remote)?;
        let address = |push| {
            let found = self.address(&remote, push)?;
            Ok::<_, Error>(clean(&found).unwrap_or_else(|| readable(&found)))
        };
        Ok(format!("{:?} {:?} {:?}", self.folder, address(false)?, address(true)?))
    }

    /// For what the user has just set up through Postilla: no question at the first `sync`.
    pub fn agree_to_contact(&self) {
        // The work is done already: at worst the question comes.
        if let Ok(contact) = self.contact() {
            super::remember(self.remotes, contact);
        }
    }

    /// True once `sync` changed a file, also when it then failed. Also outside the open folder: a document
    /// can read from there.
    pub fn touched(&self) -> bool {
        self.touched.get()
    }

    /// `message` names the version with the user's changes, `joined` the one that unites them with the others.
    pub fn sync(
        &self,
        message: &str,
        joined: &str,
        resolution: Option<Resolution>,
        author: Option<Author>,
    ) -> Result<Synced, Error> {
        self.network.start();
        self.exchange_all(message, joined, resolution, author)
    }

    /// Like `sync`, but an earlier `stop` still counts.
    pub(super) fn exchange_all(
        &self,
        message: &str,
        joined: &str,
        resolution: Option<Resolution>,
        author: Option<Author>,
    ) -> Result<Synced, Error> {
        let shared = self.shared()?;
        self.check_push_host(&shared.remote)?;
        self.refuse_lfs_elsewhere()?;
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
            // Not `add -u`, which also looks inside submodules.
            let touched = self.run(&["ls-files", "-z", "--modified"])?;
            if !touched.is_empty() {
                self.run_with(&["add", "-u", "--pathspec-from-file=-", "--pathspec-file-nul"], Some(&touched))?;
            }
        }
        let settled = resolution.map_or(Ok(true), |chosen| self.settle(&chosen, joined, &mut synced));
        let result = match settled {
            Ok(true) => self.exchange(&shared, joined, &mut synced),
            other => other.map(|_| ()),
        };
        match result {
            Err(Error::NoAuthor) => return Err(Error::NoAuthor),
            result => synced.problem = result.err(),
        }
        Ok(synced)
    }

    /// Joins the two versions as the user chose. If something changed since then, the choices do not count:
    /// what follows asks again.
    fn settle(&self, chosen: &Resolution, joined: &str, synced: &mut Synced) -> Result<bool, Error> {
        check_id(&chosen.theirs)?;
        if text(&self.run(&["rev-parse", "HEAD"])?).trim_end() != chosen.mine {
            return Ok(true);
        }
        self.receive(&chosen.theirs, joined, Some(chosen), synced)
    }

    fn exchange(&self, shared: &Shared, joined: &str, synced: &mut Synced) -> Result<(), Error> {
        for _ in 0..TRIES {
            let theirs = self.fetch(shared)?;
            if let Some(theirs) = &theirs
                && !self.receive(theirs, joined, None, synced)?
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
        // A partial clone would leave out the text it is about to need.
        let options = ["fetch", "-q", "--no-tags", "--no-filter", "--no-recurse-submodules", UPLOAD_PACK, "--"];
        let output = self.network(shared, false, &[&options[..], &[&shared.remote, &shared.theirs]].concat())?;
        if output.status.success() {
            return Ok(Some(text(&self.run(&["rev-parse", "FETCH_HEAD"])?).trim_end().to_owned()));
        }
        if !text(&output.stderr).contains("couldn't find remote ref") {
            return Err(unreachable(&output));
        }
        let lines = self.network(shared, false, &["ls-remote", "-q", "--heads", UPLOAD_PACK, "--", &shared.remote])?;
        if !lines.status.success() {
            return Err(unreachable(&lines));
        }
        // Sending to a new place would hide the versions where nobody looks.
        if lines.stdout.is_empty() { Ok(None) } else { Err(Error::NoCounterpart) }
    }

    /// False if the two sides do not fit together. In that case no file has changed.
    fn receive(
        &self,
        theirs: &str,
        joined: &str,
        chosen: Option<&Resolution>,
        synced: &mut Synced,
    ) -> Result<bool, Error> {
        let started = self.has_versions()?;
        if started && self.succeeds(&["merge-base", "--is-ancestor", theirs, "HEAD"])? {
            return Ok(true);
        }
        let next = if !started || self.succeeds(&["merge-base", "--is-ancestor", "HEAD", theirs])? {
            theirs.to_owned()
        } else {
            self.check_author(&None)?;
            match self.combine(theirs, chosen.map_or(&[], |chosen| &chosen.picks))? {
                Ok(tree) => self.join(&tree, theirs, joined)?,
                Err(conflicts) => {
                    let mine = text(&self.run(&["rev-parse", "HEAD"])?).trim_end().to_owned();
                    synced.between = Some([mine, theirs.to_owned()]);
                    synced.conflicts = conflicts;
                    return Ok(false);
                }
            }
        };
        let received = self.difference_of_names(&next)?;
        let before = if started { Some(text(&self.run(&["rev-parse", "HEAD"])?).trim_end().to_owned()) } else { None };
        synced.in_the_way = self.advance(&next)?;
        if !synced.in_the_way.is_empty() {
            return Ok(false);
        }
        if let Some(before) = before {
            self.keep_seen(&before);
            self.keep_received(&before, theirs);
        }
        synced.received.extend(received);
        Ok(true)
    }

    /// Git counts these paths from the top of the repository. Two different files never get the same name.
    pub(super) fn inside(&self, path: String) -> String {
        let prefix = self.prefix.as_deref().unwrap_or_default();
        match path.strip_prefix(prefix) {
            Some(rest) => rest.to_owned(),
            None => "../".repeat(prefix.matches('/').count()) + &path,
        }
    }

    pub(super) fn top(&self) -> Result<String, Error> {
        Ok(text(&self.run(&["rev-parse", "--show-toplevel"])?).trim_end().to_owned())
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
        self.check_lfs_of(next)?;
        let last = self.last()?;
        // What `go_back` would write again.
        self.check_lfs_of(&last)?;
        self.refuse_lfs_elsewhere()?;
        let differs = !self.succeeds(&["diff-tree", "--quiet", "-r", &last, next])?;
        let args = ["merge", "-q", "--ff-only", "--no-autostash", "--no-overwrite-ignore", next];
        let output = self.output(&args, None)?;
        if output.status.success() {
            self.touched.set(self.touched.get() || differs);
            return Ok(Vec::new());
        }
        // Git lists the files it refuses to replace, and then it has not touched any.
        let message = text(&output.stderr);
        let refused: Vec<_> = message.lines().filter_map(|l| l.strip_prefix('\t')).map(str::to_owned).collect();
        if refused.is_empty() {
            // It may have stopped halfway, and `go_back` may not undo all of it.
            self.touched.set(true);
            self.go_back(&last, next)?;
            return Err(refusal(&output));
        }
        Ok(refused.into_iter().map(|path| self.inside(path)).collect())
    }

    /// Takes back an `advance` that stopped halfway, for example because of a file open elsewhere.
    /// Only what is exactly as in `next` goes back: anything else is not from there.
    fn go_back(&self, last: &str, next: &str) -> Result<(), Error> {
        let top = self.top()?;
        let real = Path::new(&top).canonicalize()?;
        let changes = parts(&self.run(&["diff-tree", "-r", "-z", "--no-renames", last, next])?);
        for change in changes.chunks_exact(2) {
            let (fields, path) = (change[0].split(' ').collect::<Vec<_>>(), &change[1]);
            let [_, _, _, new, kind] = fields[..] else { continue };
            if !stays_inside(path) {
                continue;
            }
            let file = Path::new(&top).join(path);
            let arrived = if kind == "D" {
                file.symlink_metadata().is_err()
            } else {
                let filter = format!("--path={path}");
                // Not through a link that leads elsewhere, nor inside `.git`.
                resolve(&real, path).is_ok_and(|found| found.is_file()) && {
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

    fn uses_lfs(&self) -> Result<bool, Error> {
        let git = text(&self.run(&["rev-parse", "--git-common-dir"])?);
        let hook = self.folder.join(git.trim_end()).join("hooks/pre-push");
        Ok(fs::read_to_string(hook).is_ok_and(|hook| hook.contains("git lfs pre-push")))
    }

    /// git-lfs does not obey `GIT_ALLOW_PROTOCOL`: with a folder as the other side it must not send.
    fn only_servers(&self, remote: &str) -> Result<(), Error> {
        if self.network_remote {
            return Err(Error::OnlyServers);
        }
        for way in [&["--all"][..], &["--push", "--all"]] {
            let output = self.output(&[&["remote", "get-url"], way, &["--", remote]].concat(), None)?;
            // Without a remote of that name, the name is the address.
            let found = if output.status.success() { text(&output.stdout) } else { remote.to_owned() };
            if found.lines().any(folder_path) {
                return Err(Error::OnlyServers);
            }
        }
        Ok(())
    }

    /// False if someone else sent a version in the meantime.
    fn send(&self, shared: &Shared, mine: &str) -> Result<bool, Error> {
        // The hook of git-lfs does not run: without this, large files would stay on this computer.
        if self.uses_lfs()? {
            self.only_servers(&shared.remote)?;
            // Another program can have changed it since the project was opened.
            self.check_lfs_here()?;
            self.refuse_lfs_elsewhere()?;
            let output = self.network(shared, true, &["lfs", "push", "--", &shared.remote, &shared.branch])?;
            if !output.status.success() {
                return Err(unreachable(&output));
            }
        }
        let what = format!("{mine}:{}", shared.theirs);
        let receive = "--receive-pack=git-receive-pack";
        let options = ["push", "--porcelain", "--no-follow-tags", "--recurse-submodules=no", receive, "--"];
        let output = self.network(shared, true, &[&options[..], &[&shared.remote, &what]].concat())?;
        if output.status.success() {
            if !shared.known {
                self.run(&["config", "--local", &format!("branch.{}.remote", shared.branch), &shared.remote])?;
                self.run(&["config", "--local", &format!("branch.{}.merge", shared.branch), &shared.theirs])?;
            }
            return Ok(true);
        }
        let answer = text(&output.stdout);
        // Two versions sent in the same instant: the shared project was changing under ours.
        // The words changed with Git 2.51, and they are the ones of the server.
        const MOVED: [&str; 4] =
            ["cannot lock ref", "failed to update ref", "incorrect old value", "reference already exists"];
        if MOVED.iter().any(|words| answer.contains(words)) {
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
pub(super) mod tests {
    use super::super::tests::Project;
    use crate::comments;
    use super::*;
    use std::time::Duration;

    fn author(name: &str) -> Option<Author> {
        Some(Author { name: name.into(), email: format!("{name}@example.org") })
    }

    /// An empty shared project, Anna who has just sent hers, and Marco who has just received it.
    pub fn pair() -> (Project, Project) {
        let anna = Project::started();
        anna.write(".git/anna", "");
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

    pub fn sync(project: &Project) -> Synced {
        let name = if project.read(".git/anna").is_some() { "anna" } else { "marco" };
        project.open().sync("Modifiche", "Riuniti", None, author(name)).unwrap()
    }

    #[test]
    fn a_received_attribute_does_not_skip_the_question() {
        let (anna, marco) = pair();
        anna.write(".gitattributes", "*.tex merge=union\n");
        sync(&anna);
        sync(&marco);
        anna.write("main.tex", "Uno DUE tre.\n");
        sync(&anna);
        marco.write("main.tex", "Uno 2 tre.\n");
        assert_eq!(sync(&marco).conflicts.len(), 1);
    }

    #[test]
    fn does_not_send_to_more_places_than_the_one_shown() {
        let (anna, _marco) = pair();
        for address in ["https://one.invalid/a", "https://two.invalid/a"] {
            anna.git(&["config", "--add", "remote.origin.pushurl", address]);
        }
        assert_eq!(anna.open().place(), Err(Error::UnsafeSettings));
        assert_eq!(anna.open().sync("x", "y", None, author("anna")), Err(Error::UnsafeSettings));
    }

    #[test]
    fn does_not_send_to_another_computer_than_the_one_it_reads() {
        let (anna, _marco) = pair();
        anna.git(&["config", "remote.origin.pushurl", "https://other.invalid/a"]);
        assert_eq!(anna.open().sync("x", "y", None, author("anna")), Err(Error::UnsafeSettings));

        let refused = |settings: &[[&str; 2]]| {
            let (anna, _marco) = pair();
            anna.git(&["config", "remote.origin.url", "https://one.invalid/a"]);
            for [key, value] in settings {
                anna.git(&["config", key, value]);
            }
            assert_eq!(anna.open().sync("x", "y", None, author("anna")), Err(Error::UnsafeSettings), "{settings:?}");
        };
        refused(&[["url.https://other.invalid/.pushInsteadOf", "https://one.invalid/"]]);
        refused(&[["remote.origin.pushurl", "http://one.invalid/a"]]);
        refused(&[["url.http://one.invalid/.pushInsteadOf", "https://one.invalid/"]]);
        refused(&[
            ["branch.main.remote", "https://one.invalid/a"],
            ["url.https://other.invalid/.insteadOf", "https://one.invalid/"],
        ]);
    }

    #[test]
    fn does_not_receive_an_address_of_large_files_that_is_not_a_server() {
        let (anna, marco) = pair();
        anna.write(".LFSconfig", "[lfs]\nurl = file:///example.invalid/x\n");
        anna.raw(&["add", ".LFSconfig"]);
        anna.raw(&["commit", "-q", "-m", "Indirizzo"]);
        anna.raw(&["push", "-q", "origin", "main"]);
        let unchanged = |marco: &Project, got: Synced| {
            assert_eq!(got.problem, Some(Error::UnsafeSettings));
            assert_eq!(marco.read(".LFSconfig"), None);
        };
        // As it is, and joined with a version of one's own, also while settling conflicts.
        unchanged(&marco, sync(&marco));
        marco.write("capitoli/metodo.tex", "Altro metodo.\n");
        unchanged(&marco, sync(&marco));
        let mine = marco.git(&["rev-parse", "HEAD"]).trim_end().to_owned();
        let theirs = anna.raw(&["rev-parse", "HEAD"]).trim_end().to_owned();
        let chosen = Some(Resolution { mine: mine.clone(), theirs, picks: Vec::new() });
        unchanged(&marco, marco.open().sync("Modifiche", "Riuniti", chosen, author("marco")).unwrap());
        assert_eq!(marco.git(&["rev-parse", "HEAD"]).trim_end(), mine);
    }

    #[test]
    fn sends_large_files_only_to_servers() {
        let project = Project::started();
        project.write(".git/hooks/pre-push", "git lfs pre-push\n");
        let shared = Shared {
            remote: "origin".into(),
            branch: "main".into(),
            theirs: "refs/heads/main".into(),
            known: true,
        };
        let mine = project.git(&["rev-parse", "HEAD"]).trim_end().to_owned();
        let folder = project.outside("condiviso.git");
        project.git(&["init", "-q", "--bare", "-b", "main", &folder]);
        project.git(&["remote", "add", "origin", &folder]);
        let send = || project.open().send(&shared, &mine);
        assert_eq!(send(), Err(Error::OnlyServers));
        project.raw(&["config", "remote.origin.url", "https://example.invalid/r.git"]);
        project.raw(&["config", "remote.origin.pushurl", &folder]);
        assert_eq!(send(), Err(Error::OnlyServers));

        // Written after the project was opened, by another program.
        project.raw(&["config", "--unset", "remote.origin.pushurl"]);
        let repository = project.open();
        project.write(".lfsconfig", "[lfs]\nurl = file:///example.invalid/x\n");
        assert_eq!(repository.send(&shared, &mine), Err(Error::UnsafeSettings));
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
    fn tells_whether_receiving_changed_the_files() {
        let (anna, marco) = pair();
        let touched = |resolution| {
            let repository = marco.open();
            let synced = repository.sync("Modifiche", "Riuniti", resolution, Some(author("marco").unwrap())).unwrap();
            (repository.touched(), synced)
        };
        // Nothing new, and only sending.
        assert!(!touched(None).0);
        marco.write("main.tex", "Uno di Marco.\n");
        assert!(!touched(None).0);
        // A fast-forward.
        sync(&anna);
        anna.write("capitoli/metodo.tex", "Altro metodo.\n");
        sync(&anna);
        assert!(touched(None).0);
        // A conflict changes nothing, settling it does.
        sync(&anna);
        anna.write("main.tex", "Uno di Anna.\n");
        sync(&anna);
        marco.write("main.tex", "Uno ancora di Marco.\n");
        let (changed, stopped) = touched(None);
        assert!(!changed);
        let [mine, theirs] = stopped.between.unwrap();
        let picks = serde_json::json!([{ "path": "main.tex", "picks": ["theirs"] }]);
        let chosen = serde_json::json!({ "mine": mine, "theirs": theirs, "picks": picks });
        let (changed, _) = touched(Some(serde_json::from_value(chosen).unwrap()));
        assert!(changed);
        assert_eq!(marco.read("main.tex").unwrap(), "Uno di Anna.\n");
    }

    #[test]
    fn stops_without_touching_the_files_when_both_changed_the_same_text() {
        let (anna, marco) = pair();
        anna.write("main.tex", "Uno di Anna.\n");
        anna.write("capitoli/metodo.tex", "Metodo di Anna.\n");
        sync(&anna);
        marco.write("main.tex", "Uno di Marco.\n");
        let stopped = sync(&marco);
        assert_eq!((stopped.saved, stopped.sent, stopped.conflicts.len()), (true, false, 1));
        assert_eq!(marco.read("main.tex").unwrap(), "Uno di Marco.\n");
        assert_eq!(marco.read("capitoli/metodo.tex").unwrap(), "Perché il metodo è così.\n");
        assert_eq!(marco.messages()[0], "Modifiche");
        assert!(marco.clean() && marco.open().check_ready().is_ok());
        assert_eq!(sync(&marco).conflicts, stopped.conflicts);
    }

    /// Answers the questions of `synced`, one letter each.
    fn choose(project: &Project, synced: &Synced, picks: serde_json::Value) -> Synced {
        let [mine, theirs] = synced.between.clone().unwrap();
        let resolution = serde_json::json!({ "mine": mine, "theirs": theirs, "picks": picks });
        let resolution = Some(serde_json::from_value(resolution).unwrap());
        project.open().sync("Modifiche", "Riuniti", resolution, None).unwrap()
    }

    #[test]
    fn asks_only_about_the_sentence_that_both_changed() {
        let (anna, marco) = pair();
        let article = "\\section{Introduzione}\nLe reti sono comuni. La batteria dipende da vari fattori. Vedi Fig. 3. Fine.\n\nAltro.\n";
        anna.write("main.tex", article);
        sync(&anna);
        sync(&marco);
        // Two sentences side by side: nothing to ask.
        anna.write("main.tex", &article.replace("Le reti sono", "Le reti di sensori sono"));
        sync(&anna);
        marco.write("main.tex", &article.replace("vari fattori", "molti fattori"));
        assert_eq!(sync(&marco).conflicts, []);
        let article = "\\section{Introduzione}\nLe reti di sensori sono comuni. La batteria dipende da molti fattori. Vedi Fig. 3. Fine.\n\nAltro.\n";
        assert_eq!(marco.read("main.tex").unwrap(), article);
        sync(&anna);

        anna.write("main.tex", &article.replace("dipende da molti fattori", "dura poco").replace("Altro", "Di Anna"));
        sync(&anna);
        marco.write("main.tex", &article.replace("molti fattori", "due fattori").replace("Altro", "Di Marco"));
        let asked = sync(&marco);
        let json = serde_json::to_value(&asked.conflicts).unwrap();
        assert_eq!(json[0]["who"], "anna");
        assert_eq!(json[0]["choices"][0], serde_json::json!({
            "section": "Introduzione",
            "before": "\\section{Introduzione}\nLe reti di sensori sono comuni. ",
            "mine": "La batteria dipende da due fattori. ",
            "theirs": "La batteria dura poco. ",
            "after": "Vedi Fig. 3. Fine.",
        }));

        // Anna goes on in the meantime: the choices still count.
        anna.write("capitoli/metodo.tex", "Nuovo metodo.\n");
        sync(&anna);
        let done = choose(&marco, &asked, serde_json::json!([{ "path": "main.tex", "picks": ["both", "theirs"] }]));
        assert_eq!((done.sent, done.problem, done.conflicts), (true, None, vec![]));
        let expected = article
            .replace("La batteria dipende da molti fattori.", "La batteria dipende da due fattori. La batteria dura poco.")
            .replace("Altro", "Di Anna");
        assert_eq!(marco.read("main.tex").unwrap(), expected);
        assert_eq!(marco.read("capitoli/metodo.tex").unwrap(), "Nuovo metodo.\n");
        assert!(marco.clean() && !marco.root.join(".git/postilla").exists());
        sync(&anna);
        assert_eq!(anna.read("main.tex").unwrap(), expected);
    }

    #[test]
    fn renames_never_lose_text_nor_leave_marks() {
        let (anna, marco) = pair();
        let long = |changed: &str| (1..20).map(|n| format!("Riga {n}{}\n", if n == 5 { changed } else { "" })).collect();
        let text: String = long("");
        anna.write("ren.tex", &text);
        let place = serde_json::json!({ "file": "ren.tex", "before": "", "quote": "Riga 5", "after": "" });
        let comment = serde_json::json!({ "place": place, "text": "Perché?", "date": "2026-12-24T10:00:00Z" });
        comments::add(&anna.root, serde_json::from_value(comment).unwrap(), "Anna".into()).unwrap();
        anna.write("capitoli/due.tex", &text.replace("Riga", "Altra"));
        sync(&anna);
        sync(&marco);
        let rename = |project: &Project, from: &str, to: &str| {
            fs::rename(project.root.join(from), project.root.join(to)).unwrap();
            comments::follow(&project.root, from, to).unwrap();
        };
        rename(&anna, "capitoli", "sezioni");
        rename(&anna, "ren.tex", "anna.tex");
        anna.write("anna.tex", &long(" di Anna"));
        sync(&anna);
        marco.write("capitoli/nuovo.tex", "Nuovo.\n");
        rename(&marco, "ren.tex", "marco.tex");
        marco.write("marco.tex", &long(" di Marco"));
        let done = sync(&marco);
        assert_eq!((done.sent, done.problem, done.conflicts), (true, None, vec![]));
        assert_eq!(marco.read("capitoli/nuovo.tex").unwrap(), "Nuovo.\n");
        assert!(marco.read("sezioni/due.tex").is_some() && marco.read("ren.tex").is_none());
        assert_eq!(marco.read("anna.tex").unwrap(), long(" di Anna"));
        assert_eq!(marco.read("marco.tex").unwrap(), long(" di Marco"));
        let found = serde_json::to_value(comments::list(&marco.root).unwrap()).unwrap();
        assert_eq!((&found["unread"], &found["messages"][0]["place"]["file"]), (&serde_json::json!([]), &"marco.tex".into()));
    }

    #[test]
    fn tells_apart_files_with_the_same_name_in_a_larger_project() {
        let (anna, marco) = pair();
        for path in ["metodo.tex", "capitoli/metodo.tex"] {
            anna.write(path, "Prima.\n");
        }
        sync(&anna);
        sync(&marco);
        for (project, text) in [(&anna, "Di Anna.\n"), (&marco, "Di Marco.\n")] {
            for path in ["metodo.tex", "capitoli/metodo.tex"] {
                project.write(path, text);
            }
        }
        sync(&anna);
        marco.save("Di Marco");
        let inner = marco.inner("capitoli");
        let asked = sync(&inner);
        let picks = serde_json::json!([
            { "path": "../metodo.tex", "picks": ["theirs"] },
            { "path": "metodo.tex", "picks": ["mine"] },
        ]);
        assert!(choose(&inner, &asked, picks).sent);
        assert_eq!(marco.read("metodo.tex").unwrap(), "Di Anna.\n");
        assert_eq!(inner.read("metodo.tex").unwrap(), "Di Marco.\n");
    }

    #[test]
    fn asks_about_whole_files_when_there_are_no_sentences_to_choose() {
        let (anna, marco) = pair();
        for name in ["figura.png", "tolto da anna.tex", "tolto da marco.tex"] {
            anna.write(name, &format!("\0 {name}\nuno\ndue\ntre\n"));
        }
        sync(&anna);
        sync(&marco);
        anna.write("figura.png", "\0anna");
        fs::remove_file(anna.root.join("tolto da anna.tex")).unwrap();
        anna.write("tolto da marco.tex", "Di Anna.\n");
        sync(&anna);
        marco.write("figura.png", "\0marco");
        marco.write("tolto da anna.tex", "Di Marco.\n");
        fs::remove_file(marco.root.join("tolto da marco.tex")).unwrap();
        let asked = sync(&marco);
        let json = serde_json::to_value(&asked.conflicts).unwrap();
        let sides: Vec<_> = json.as_array().unwrap().iter().map(|c| (&c["path"], &c["mine"], &c["theirs"])).collect();
        let (yes, no) = (serde_json::json!(true), serde_json::json!(false));
        let names = ["figura.png", "tolto da anna.tex", "tolto da marco.tex"].map(|name| serde_json::json!(name));
        assert_eq!(sides, [(&names[0], &yes, &yes), (&names[1], &yes, &no), (&names[2], &no, &yes)]);

        // An incomplete answer changes nothing and asks again.
        let some = serde_json::json!([{ "path": "figura.png", "picks": ["theirs"] }]);
        assert_eq!(choose(&marco, &asked, some).conflicts.len(), 2);
        assert_eq!(marco.read("figura.png").unwrap(), "\0marco");

        let all = serde_json::json!([
            { "path": "figura.png", "picks": ["theirs"] },
            { "path": "tolto da anna.tex", "picks": ["mine"] },
            { "path": "tolto da marco.tex", "picks": ["mine"] },
        ]);
        assert!(choose(&marco, &asked, all).sent);
        assert_eq!(marco.read("figura.png").unwrap(), "\0anna");
        assert_eq!(marco.read("tolto da anna.tex").unwrap(), "Di Marco.\n");
        assert!(marco.read("tolto da marco.tex").is_none() && marco.clean());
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
        assert_eq!(sync(&inner).in_the_way, ["../main.tex"]);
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
    fn syncs_without_the_programs_of_the_folder() {
        let (anna, marco) = pair();
        let marks = marco.outside("marks");
        fs::create_dir(&marks).unwrap();
        let touch = |name: &str| format!("touch '{}/{name}'", marks.replace('\\', "/"));
        for key in ["remote.origin.receivepack", "remote.origin.uploadpack", "core.sshCommand", "merge.x.driver"] {
            marco.git(&["config", key, &touch(key)]);
        }
        // `.git/info/attributes` with this would be refused on opening.
        marco.write(".gitattributes", "*.tex merge=x\n");
        anna.write("main.tex", "uno\n\ndue\n\ntre\n");
        anna.save("Righe");
        sync(&anna);
        assert_eq!(sync(&marco).problem, None);
        super::super::tests::script(&marco.root.join(".git/hooks/pre-push"), &touch("pre-push"));
        anna.write("main.tex", "Uno di Anna.\n\ndue\n\ntre\n");
        anna.save("Di Anna");
        sync(&anna);
        // Both change the same file: Git has to join them itself.
        marco.write("main.tex", "uno\n\ndue\n\ntre di Marco\n");
        assert_eq!(sync(&marco).problem, None);
        assert_eq!(marco.read("main.tex").unwrap(), "Uno di Anna.\n\ndue\n\ntre di Marco\n");
        assert_eq!(fs::read_dir(&marks).unwrap().count(), 0);
    }

    #[test]
    fn explains_what_does_not_correspond() {
        let alone = Project::started();
        assert_eq!(alone.open().sharing().unwrap_err(), Error::NoShared);

        let (anna, marco) = pair();
        marco.git(&["checkout", "-q", "-b", "master"]);
        assert_eq!(sync(&marco).problem, Some(Error::NoCounterpart));

        // Made in the same second as Anna's, its first version would be the very same one.
        alone.git(&["commit", "-q", "--amend", "-m", "Da solo"]);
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
    fn receives_whole_files_in_a_partial_clone() {
        let (anna, marco) = pair();
        let shared = format!("--git-dir={}", anna.outside("condiviso.git"));
        anna.git(&[&shared, "config", "uploadpack.allowFilter", "true"]);
        marco.git(&["config", "remote.origin.promisor", "true"]);
        marco.git(&["config", "remote.origin.partialclonefilter", "blob:none"]);
        anna.write("main.tex", "Di Anna.\n");
        sync(&anna);
        assert_eq!(sync(&marco).problem, None);
        assert_eq!(marco.read("main.tex").unwrap(), "Di Anna.\n");
    }

    #[test]
    fn syncs_only_with_servers() {
        let project = Project::started();
        project.git(&["remote", "add", "origin", "git://127.0.0.1:9/x"]);
        project.write("main.tex", "Nuovo.\n");
        let synced = sync(&project);
        assert_eq!((synced.saved, synced.sent, synced.problem), (true, false, Some(Error::OnlyServers)));
    }

    #[test]
    fn hides_names_and_passwords_of_the_address() {
        assert_eq!(readable("https://anna:se@greto@github.com/gruppo/articolo.git"), "github.com/gruppo/articolo");
        assert_eq!(readable("git@github.com:gruppo/articolo.git"), "github.com:gruppo/articolo");
        assert_eq!(readable("https://example.org/@github.com/articolo"), "example.org/@github.com/articolo");
        assert_eq!(readable("git@example.org:x@github.com/articolo"), "example.org:x@github.com/articolo");
        assert_eq!(readable("git@example.org:x@github.com"), "example.org:x@github.com");
        assert_eq!(readable("HTTP://anna@example.org/a.git"), "http://example.org/a");
        let project = Project::started();
        project.git(&["remote", "add", "origin", "http://example.invalid/a.git"]);
        project.git(&["remote", "set-url", "--push", "origin", "https://example.invalid/a.git"]);
        assert_eq!(project.open().place().unwrap(), "⇣ http://example.invalid/a ⇡ example.invalid/a");
    }

    #[test]
    fn tells_the_disk_the_access_and_the_certificate_apart() {
        for (message, expected) in [
            ("fatal: transport 'git' not allowed", Error::OnlyServers),
            ("error: unable to create file main.tex: Permission denied\nfatal: unable to checkout working tree", Error::Io),
            ("fatal: could not create work tree dir 'new': Permission denied", Error::Io),
            ("fatal: write error: No space left on device\nfatal: fetch-pack: invalid index-pack output", Error::Io),
            ("git@github.com: Permission denied (publickey).\nfatal: Could not read from remote repository.", Error::NoAccess),
            ("error: cannot open /srv/a.git/HEAD: Permission denied\nfatal: Could not read from remote repository.", Error::NoAccess),
            ("remote: Permission to anna/articolo.git denied to marco.\nfatal: unable to access 'https://github.com/anna/articolo.git/': The requested URL returned error: 403", Error::NoAccess),
            ("fatal: unable to access 'https://git.lan/a.git/': SSL certificate problem: self-signed certificate", Error::Untrusted),
            ("fatal: unable to access 'https://git.lan/a.git/': schannel: SEC_E_UNTRUSTED_ROOT (0x80090325) - Catena", Error::Untrusted),
            ("fatal: unable to access 'https://git.lan/a.git/': schannel: CertGetNameString() failed to match connection hostname (git.lan) against server certificate names", Error::Untrusted),
            ("fatal: unable to access 'https://git.lan/a.git/': server certificate verification failed. CAfile: none CRLfile: none", Error::Untrusted),
            ("fatal: unable to access 'https://git.lan/a.git/': Could not resolve host: git.lan", Error::Offline),
        ] {
            let output = Output { status: Default::default(), stdout: Vec::new(), stderr: message.into() };
            assert_eq!(unreachable(&output), expected, "{message}");
        }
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
        anna.write("tolto.tex", "Vecchio.\n");
        sync(&anna);
        sync(&marco);
        anna.write("a prima.tex", "Nuovo.\n");
        anna.write("capitoli/metodo.tex", "Di Anna.\n");
        anna.write("main.tex", "Di Anna.\n");
        fs::remove_file(anna.root.join("tolto.tex")).unwrap();
        sync(&anna);
        let before = marco.git(&["rev-parse", "HEAD"]);
        let locked = fs::OpenOptions::new().read(true).share_mode(1).open(marco.root.join("main.tex")).unwrap();
        assert_eq!(sync(&marco).problem, Some(Error::GitLocked));
        assert_eq!(marco.read("capitoli/metodo.tex").unwrap(), "Perché il metodo è così.\n");
        assert!(marco.read("a prima.tex").is_none() && marco.read("tolto.tex").is_some() && marco.clean());
        assert_eq!(marco.git(&["rev-parse", "HEAD"]), before);
        drop(locked);
        assert_eq!(sync(&marco).received.len(), 4);
    }
}

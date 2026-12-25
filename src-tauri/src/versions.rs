//! Versions of the project, kept in a normal Git repository by the Git installed on the computer.
//! Nothing here rewrites history: going back to a version adds a new one.

mod conflicts;
mod download;
mod others;
#[cfg(test)]
pub mod server;
mod share;
mod sync;

use std::cell::Cell;
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::accounts::Accounts;
use crate::comments;
use crate::project::{Error, resolve};
use crate::tools::{Runner, inside, plain, program, quiet, search_path};
pub use conflicts::Resolution;
use download::PROTOCOLS;
pub use download::{Downloads, Proposal, clean, proposal};
pub use others::Others;
pub use share::Sharing;
pub use sync::Synced;

const PAGE: usize = 100;
const MAX_FIRST_FILES: usize = 5000;
const MAX_PIECES: usize = 20_000;
/// Bigger files are compared as binary ones.
const MAX_TEXT: u64 = 2 * 1024 * 1024;

/// Files LaTeX can always write again. Only names that cannot be the user's own data.
const IGNORED: &str = "*.aux\n*.bcf\n*.blg\n*.fdb_latexmk\n*.fls\n*.run.xml\n*.synctex.gz\n.DS_Store\n";

/// Whether a submodule has changes of its own is only known by running Git inside it.
const IGNORE_DIRTY: &str = "--ignore-submodules=dirty";

/// A LaTeX command, a word, or a single sign, with the space before it: Git drops what is between
/// two words. In the C locale accented letters belong to words.
const WORD: &str = r"[ \t]*(\\[a-zA-Z]+|[^[:space:][:punct:]]+|[[:punct:]])";

/// The names and addresses written on this computer, and the folder of the app that remembers them.
#[derive(Default)]
struct Entered {
    file: Option<PathBuf>,
    pairs: HashSet<String>,
}

/// One Git operation at a time. Only the exchanges with other computers and the searches can be stopped.
#[derive(Default)]
pub struct Versions {
    turn: Mutex<()>,
    network: Runner,
    /// Its own, so that a time limit never stops a synchronisation.
    search: Runner,
    entered: Mutex<Entered>,
    /// The folders and addresses the user agreed to exchange with, one in each line.
    remotes: Mutex<Entered>,
    /// The Git in use and its version, kept only once it is recent enough.
    git: Mutex<Option<(PathBuf, (u32, u32))>>,
    /// How many times a folder was opened.
    #[cfg(test)]
    pub(crate) opened: std::sync::atomic::AtomicUsize,
    /// Tests use hooks to make Git fail or to act in the middle of an operation.
    #[cfg(test)]
    run_hooks: std::sync::atomic::AtomicBool,
    accounts: Arc<Accounts>,
}

pub struct Repository<'a> {
    git: PathBuf,
    folder: PathBuf,
    /// Where `folder` is in its repository: `None` without a repository, empty at the top.
    prefix: Option<String>,
    /// Settings that win over the folder's own.
    safe: Vec<String>,
    /// The folder names a network folder as the other side: git-lfs must not reach for it.
    network_remote: bool,
    network: &'a Runner,
    /// Large files are kept somewhere else than the text: nothing fetches or sends them.
    lfs_elsewhere: Cell<bool>,
    /// Whether receiving changed any file of the repository.
    touched: Cell<bool>,
    /// Set while every command has to be one that can be stopped.
    search: Option<&'a Runner>,
    version: (u32, u32),
    entered: &'a Mutex<Entered>,
    remotes: &'a Mutex<Entered>,
    accounts: &'a Accounts,
    _turn: MutexGuard<'a, ()>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Added,
    Deleted,
    Modified,
    Renamed,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    path: String,
    /// The name before a rename.
    old: Option<String>,
    kind: Kind,
}

#[derive(Debug, Serialize)]
pub struct Status {
    /// Whether this folder already has a history.
    started: bool,
    /// What would go in the next version.
    changes: Vec<Change>,
    /// Folders with a history of their own, which cannot go in.
    separate: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Author {
    name: String,
    email: String,
}

#[derive(Debug, Serialize)]
pub struct Version {
    id: String,
    author: String,
    mine: bool,
    date: String,
    message: String,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Piece {
    Same(String),
    Removed(String),
    Added(String),
    /// Lines left out because nothing changes there.
    Gap,
}

#[derive(Debug, Serialize)]
pub struct Comparison {
    /// Not a text, or too big to compare.
    binary: bool,
    cut: bool,
    pieces: Vec<Piece>,
}

impl Versions {
    pub fn new(accounts: Arc<Accounts>) -> Self {
        Self { accounts, ..Self::default() }
    }

    /// `folder` is the app's own, for what has to last after closing.
    pub fn remember_in(&self, folder: &Path) {
        for (memory, name) in [(&self.entered, "authors"), (&self.remotes, "remotes")] {
            let file = folder.join(name);
            let mut entered = memory.lock().unwrap_or_else(PoisonError::into_inner);
            let saved = fs::read_to_string(&file).unwrap_or_default();
            entered.pairs.extend(saved.lines().map(str::to_owned));
            entered.file = Some(file);
        }
    }

    /// Whether the user already agreed to what `Repository::contact` describes.
    pub fn agreed(&self, contact: &str) -> bool {
        self.remotes.lock().unwrap_or_else(PoisonError::into_inner).pairs.contains(contact)
    }

    pub fn agree(&self, contact: String) {
        remember(&self.remotes, contact);
    }

    pub fn stop(&self) {
        self.network.stop();
        self.search.stop();
    }

    /// Opens the folder and reads from it, all within `limit`: the others are waiting for their turn.
    pub fn search<T>(
        &self,
        root: &Path,
        limit: Duration,
        work: impl FnOnce(&Repository) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let turn = self.turn.lock().unwrap();
        self.search.start();
        std::thread::scope(|scope| {
            let (done, wait) = mpsc::channel::<()>();
            scope.spawn(move || {
                if wait.recv_timeout(limit) == Err(mpsc::RecvTimeoutError::Timeout) {
                    self.search.stop();
                }
            });
            let result = self.open_in(root, turn, Some(&self.search)).and_then(|repository| work(&repository));
            drop(done);
            result
        })
    }

    fn git_for(&self, root: &Path, search: Option<&Runner>) -> Result<(PathBuf, (u32, u32)), Error> {
        let mut known = self.git.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((git, version)) = known.as_ref()
            && git.is_file()
            && !inside(git, root)
        {
            return Ok((git.clone(), *version));
        }
        // A search has a time limit, so its Git must be one that can be stopped.
        let found = find_git(&search_path(), Some(root), |command| match search {
            Some(runner) => runner.run(command),
            None => Ok(quiet(command).output()?),
        })?;
        match found {
            Git::Ready(git, version, _) => Ok(known.insert((git, version)).clone()),
            Git::Old(_) => Err(Error::OldGit),
            Git::Broken => Err(Error::GitRefused),
            Git::Missing => Err(Error::NoGit),
        }
    }

    /// `root` must be canonical.
    pub fn open(&self, root: &Path) -> Result<Repository<'_>, Error> {
        self.open_in(root, self.turn.lock().unwrap(), None)
    }

    fn open_in<'a>(
        &'a self,
        root: &Path,
        turn: MutexGuard<'a, ()>,
        search: Option<&'a Runner>,
    ) -> Result<Repository<'a>, Error> {
        #[cfg(test)]
        self.opened.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (git, version) = self.git_for(root, search)?;
        let (folder, network, safe) = (plain(root), &self.network, Vec::new());
        let (prefix, network_remote) = (None, false);
        refuse_network_names(root)?;
        let mut repository = Repository { git, folder, prefix, safe, network_remote, network, search, lfs_elsewhere: Cell::new(false), touched: Cell::new(false), version, entered: &self.entered, remotes: &self.remotes, accounts: &self.accounts, _turn: turn };
        let output = repository.output(&["rev-parse", "--show-prefix"], None)?;
        if output.status.success() {
            repository.prefix = Some(text(&output.stdout).trim_end_matches(['\r', '\n']).to_owned());
            let settings = repository.run(&["config", "--show-scope", "--null", "--list"])?;
            repository.safe = defused(&settings).ok_or(Error::UnsafeSettings)?;
            repository.network_remote = names_network_remote(&settings);
            // A partial clone makes Git reach for the other side on its own, to fetch what is missing.
            if repository.network_remote && names_partial_clone(&settings) {
                return Err(Error::UnsafeSettings);
            }
            // Git writes this itself in a submodule. Elsewhere it moves the files to where the folder says.
            if parts(&settings).iter().any(|entry| entry.starts_with("core.worktree\n")) {
                let own = root.ancestors().find(|folder| folder.join(".git").symlink_metadata().is_ok());
                let top = Path::new(&repository.top()?).canonicalize();
                if own.is_none_or(|own| !top.is_ok_and(|top| top == own)) {
                    return Err(Error::UnsafeSettings);
                }
            }
            // Every second part is a scope.
            let local = parts(&settings);
            let local = local.as_chunks::<2>().0.iter().filter(|[scope, _]| matches!(scope.as_str(), "local" | "worktree"));
            let listing: String = local.map(|[_, entry]| entry.replacen('\n', "=", 1) + "\n").collect();
            repository.check_lfs_hosts(&listing)?;
            repository.check_lfs_here()?;
            repository.check_own_attributes(&parts(&settings))?;
            #[cfg(test)]
            if self.run_hooks.load(std::sync::atomic::Ordering::Relaxed) {
                repository.safe.retain(|setting| !setting.starts_with("core.hooksPath="));
            }
        } else if !text(&output.stderr).contains("not a git repository") {
            return Err(refusal(&output));
        } else if root.join(".git").symlink_metadata().is_ok() {
            // Too incomplete for Git to read, so nothing was checked, and `init` would keep what is in it.
            return Err(Error::UnsafeSettings);
        }
        let up = repository.prefix.as_deref().unwrap_or_default().matches('/').count();
        check_nested(root.ancestors().nth(up).unwrap_or(root))?;
        Ok(repository)
    }
}

#[cfg(test)]
mod find_git_tests {
    use super::*;

    /// Empty files stand for Git: what each says is made up, nothing is started.
    #[test]
    fn prefers_a_recent_git_outside_the_project() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let folders = ["project", "old", "broken", "new"].map(|name| {
            fs::create_dir(base.join(name)).unwrap();
            fs::write(program(&base.join(name), "git"), "").unwrap();
            base.join(name)
        });
        let find = |folders: &[PathBuf]| {
            find_git(folders, Some(&base.join("project")), |command| {
                let folder = command.get_current_dir().unwrap();
                assert!(!folder.ends_with("project"));
                let said = match folder.file_name().unwrap().to_str().unwrap() {
                    "old" => "git version 2.39.5 (Apple Git-154)",
                    "new" => "git version 2.45.1.windows.1",
                    _ => return Err(Error::Io),
                };
                Ok(Output { status: Default::default(), stdout: said.into(), stderr: Vec::new() })
            })
            .unwrap()
        };
        assert!(matches!(find(&folders), Git::Ready(_, (2, 45), v) if v == "2.45.1"));
        assert!(matches!(find(&folders[..3]), Git::Old(v) if v == "2.39.5"));
        assert!(matches!(find(&folders[..1]), Git::Missing));
        assert!(matches!(find(&folders[2..3]), Git::Broken));
    }
}

fn remember(memory: &Mutex<Entered>, line: String) {
    let mut entered = memory.lock().unwrap_or_else(PoisonError::into_inner);
    if entered.pairs.insert(line)
        && let Some(file) = &entered.file
    {
        let list: Vec<_> = entered.pairs.iter().map(String::as_str).collect();
        // Not remembered only means asked again.
        let _ = file.parent().map(fs::create_dir_all);
        let _ = fs::write(file, list.join("\n"));
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn refusal(output: &Output) -> Error {
    let message = text(&output.stderr);
    // The web side gets only the code: these words are not for the user.
    eprintln!("git: {}", message.trim());
    if message.contains("dubious ownership") {
        Error::GitOwner
    } else if message.contains("index.lock") {
        Error::GitBusy
    } else if message.contains("unable to unlink") || message.contains("unable to create file") {
        Error::GitLocked
    } else {
        Error::GitRefused
    }
}

pub enum Git {
    Ready(PathBuf, (u32, u32), String),
    Old(String),
    Broken,
    Missing,
}

/// The first Git in `folders` that is recent enough, else why there is none. Only `--version` is run,
/// from the folder of the program, and nothing that is in the project at `root`.
pub fn find_git(
    folders: &[PathBuf],
    root: Option<&Path>,
    mut run: impl FnMut(&mut Command) -> Result<Output, Error>,
) -> Result<Git, Error> {
    let root = match root {
        Some(root) => Some(root.canonicalize()?),
        None => None,
    };
    let mut found = Git::Missing;
    for folder in folders.iter().filter(|folder| folder.is_absolute()) {
        let git = program(folder, "git");
        if !git.is_file() || root.as_deref().is_some_and(|root| inside(&git, root)) {
            continue;
        }
        // Without the developer tools, this one only opens a window that offers to install them.
        if cfg!(target_os = "macos")
            && git == Path::new("/usr/bin/git")
            && !Command::new("/usr/bin/xcode-select").arg("-p").output().is_ok_and(|o| o.status.success())
        {
            continue;
        }
        let mut command = Command::new(&git);
        command.arg("--version").current_dir(folder).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let said = match run(&mut command) {
            Ok(output) if output.status.success() => text(&output.stdout),
            Err(Error::Stopped) => return Err(Error::Stopped),
            _ => String::new(),
        };
        match git_version(&said) {
            // Older ones ignore some of the protections set in `command`.
            Some(version) if version >= (2, 41) => return Ok(Git::Ready(git, version, shown_version(&said))),
            Some(_) if !matches!(found, Git::Old(_)) => found = Git::Old(shown_version(&said)),
            None if matches!(found, Git::Missing) => found = Git::Broken,
            _ => {}
        }
    }
    Ok(found)
}

/// The numbers only: `2.45.1` out of `git version 2.45.1.windows.1`.
fn shown_version(said: &str) -> String {
    let word = said.split_whitespace().nth(2).unwrap_or_default();
    word.split('.').take_while(|part| part.parse::<u32>().is_ok()).collect::<Vec<_>>().join(".")
}

/// From `git version 2.45.1.windows.1` or `git version 2.39.5 (Apple Git-154)`.
fn git_version(said: &str) -> Option<(u32, u32)> {
    let mut numbers = said.strip_prefix("git version ")?.split(['.', ' ', '-']).map(|n| n.trim().parse().ok());
    Some((numbers.next()??, numbers.next()??))
}

/// Only plain names, one inside the other. Git refuses the rest, but others can send it in a version.
fn stays_inside(path: &str) -> bool {
    Path::new(path).components().all(|part| matches!(part, Component::Normal(_)))
}

/// A project can arrive as a zip with its own `.git`: what that folder would have Git start goes back to
/// what the user chose elsewhere. `None` if that cannot be done. `remote.*.receivepack` and `uploadpack`
/// are not here: only the options of `fetch` and `push` win over them.
fn defused(listing: &[u8]) -> Option<Vec<String>> {
    let parts = parts(listing);
    let (mut mine, mut theirs) = (Vec::new(), Vec::new());
    for pair in parts.as_chunks::<2>().0 {
        let (key, value) = pair[1].split_once('\n').unwrap_or((&pair[1], ""));
        let folder = matches!(pair[0].as_str(), "local" | "worktree");
        if folder { &mut theirs } else { &mut mine }.push((key, value));
    }
    let chosen = |name: &str| mine.iter().rev().find(|(key, _)| *key == name).map(|(_, value)| *value);
    let hooks = chosen("core.hookspath").unwrap_or("/dev/null");
    let mut safe = vec![format!("core.hooksPath={hooks}")];
    let mut helpers = false;
    for &(key, value) in &theirs {
        let (section, rest) = key.split_once('.').unwrap_or((key, ""));
        let (part, name) = rest.rsplit_once('.').unwrap_or(("", rest));
        // git-lfs splits `git config -l` at the first `=` and at every line.
        if key.contains('=') || value.split('\n').skip(1).any(|line| line.contains('=')) || !lfs_safe(&format!("{key}={value}")) {
            return refused(section, name);
        }
        let starts = match (section, name) {
            // The values of `git lfs install --local`.
            ("filter", "clean" | "smudge" | "process") => !matches!(
                value,
                "git-lfs clean -- %f"
                    | "git-lfs smudge -- %f"
                    | "git-lfs smudge --skip -- %f"
                    | "git-lfs filter-process"
                    | "git-lfs filter-process --skip"
            ),
            ("diff", "external" | "command" | "textconv") | ("merge", "driver") => true,
            // Files that `blame`, `log` and `status` read on their own. `:(optional)` could hide a network path.
            ("blame", "ignorerevsfile") | ("mailmap", "file") | ("diff", "orderfile")
            | ("core", "excludesfile" | "attributesfile")
                if network_path(value) || value.starts_with(":(") =>
            {
                return refused(section, name);
            }
            ("core", "sshcommand" | "askpass" | "pager" | "editor" | "alternaterefscommand") => true,
            // Attributes of its own would hide or mix lines, also where `GIT_ATTR_SOURCE` is set.
            ("core", "attributesfile") => true,
            // Joins both sides without asking.
            ("merge", "default") => return refused(section, name),
            // They win over `user.name` and `user.email`, which the user confirms.
            ("author" | "committer", "name" | "email") => true,
            // Git takes the first one it finds: nothing said later wins.
            ("core", "gitproxy") => return refused(section, name),
            // Read as more settings, or started by Git on its own. An included file can also change later.
            ("include" | "includeif" | "hook", _) | ("gc", "recentobjectshook") => return refused(section, name),
            // A file of commands for `clone` and `fetch`, from a place the folder chooses.
            ("fetch", "bundleuri") => return refused(section, name),
            // Who is asked for the pages, and so who can see the password.
            ("remote", "proxy" | "proxyauthmethod") => return refused(section, name),
            // Rewrites an address after it was checked.
            ("url", "insteadof" | "pushinsteadof") if !server_base(part) => return refused(section, name),
            ("lfs", "storage") if network_path(value) => return refused(section, name),
            ("http", "postbuffer" | "version" | "lowspeedlimit" | "lowspeedtime") => false,
            ("http", "maxrequestbuffer" | "maxrequests") => false,
            ("http", "sslverify") => true,
            ("http", _) => return refused(section, name),
            ("alias", _) => true,
            ("gpg", "program" | "defaultkeycommand") => true,
            ("lfs", "path" | "args" | "clean" | "smudge") => !part.is_empty(),
            ("credential", "helper") => {
                helpers = true;
                false
            }
            ("credential", "username" | "usehttppath" | "provider") => false,
            // The credential manager has many more, some able to send the password elsewhere.
            ("credential", _) => return refused(section, name),
            _ => false,
        };
        if !starts {
            continue;
        }
        // A name that is not UTF-8 arrives changed, so nothing would win over it.
        if key.contains('\u{fffd}') {
            return refused(section, name);
        }
        // An empty merge driver would keep one side only, silently.
        // And an empty `sslVerify` would mean false.
        let otherwise = match section {
            "core" if name == "attributesfile" => "/dev/null",
            "merge" => "git merge-file --marker-size=%L %A %O %B",
            "http" => "true",
            _ => "",
        };
        let instead = chosen(key).filter(|value| section != "http" || !value.is_empty()).unwrap_or(otherwise);
        safe.push(format!("{key}={instead}"));
        if section == "filter" && instead.is_empty() {
            safe.push(format!("filter.{part}.required=false"));
        }
    }
    // Helpers add up: the list is emptied, then filled again with the user's own.
    if helpers {
        safe.push("credential.helper=".to_owned());
        let own = mine.iter().filter(|(key, _)| key.starts_with("credential.") && key.ends_with(".helper"));
        safe.extend(own.map(|(key, value)| format!("{key}={value}")));
    }
    Some(safe)
}

/// Whether `.git/info/attributes` leaves comparisons and joins as they are.
fn plain_attributes(file: &str, settings: &[String]) -> bool {
    let unused = |driver: &str| !settings.iter().any(|entry| entry.starts_with(&format!("diff.{driver}.")));
    file.lines().map(str::trim).filter(|line| !line.starts_with('#')).all(|line| {
        !line.starts_with("[attr]")
            && line.split_whitespace().skip(1).all(|word| {
                let name = word.trim_start_matches(['-', '!']).split('=').next().unwrap_or_default();
                !matches!(name, "diff" | "merge" | "binary")
                    || matches!(word, "diff=lfs" | "merge=lfs")
                    || word.strip_prefix("diff=").is_some_and(unused)
            })
    })
}

/// git-lfs ignores `GIT_ALLOW_PROTOCOL`, and a folder or network path as its address can lead the computer
/// to someone else's server. It reads `git config --list` one line at a time, so a value with a newline
/// adds a setting: read the same way. An included file is refused, as it can say anything.
fn lfs_safe(listing: &str) -> bool {
    listing.lines().all(|line| {
        let (key, value) = line.split_once('=').unwrap_or((line, ""));
        let key = key.to_ascii_lowercase();
        let address = matches!(&*key, "lfs.url" | "lfs.pushurl")
            || key.starts_with("remote.") && (key.ends_with(".lfsurl") || key.ends_with(".lfspushurl"));
        let protocol = key == "lfs.gitprotocol" && !PROTOCOLS.contains(&value);
        !(key.starts_with("include.") || key.starts_with("includeif.") || protocol || address && !server(value))
    })
}

fn server(address: &str) -> bool {
    match address.split_once("://") {
        Some((scheme, _)) => PROTOCOLS.contains(&&*scheme.to_ascii_lowercase()),
        // The short form of SSH, `user@server:path`.
        None => address.contains('@') && download::clean(address).is_some_and(|clean| clean == address),
    }
}

/// The start of an address, so the path after `user@server:` may be empty.
fn server_base(base: &str) -> bool {
    let login = |login: &str| login.contains('@') && !login.starts_with('-') && !login.contains(['/', '\\']);
    match base.split_once("://") {
        Some(_) => server(base),
        None => base.split_once(':').is_some_and(|(before, path)| login(before) && !path.starts_with(':')),
    }
}

/// What `.lfsconfig`, which arrives with the versions, may say.
fn lfsconfig_safe(listing: &str) -> bool {
    lfs_safe(listing)
        && listing.lines().all(|line| {
            let key = line.split_once('=').map_or(line, |(key, _)| key).to_ascii_lowercase();
            let Some(rest) = key.strip_prefix("remote.") else { return true };
            // The name of a remote can be its address.
            rest.rsplit_once('.').is_some_and(|(remote, name)| matches!(name, "lfsurl" | "lfspushurl") && !network_path(remote))
        })
}

fn lfs_addresses(listing: &str) -> impl Iterator<Item = &str> {
    listing.lines().filter_map(|line| line.split_once('=')).filter_map(|(key, value)| {
        let key = key.to_ascii_lowercase();
        let remote = key.starts_with("remote.") && (key.ends_with(".lfsurl") || key.ends_with(".lfspushurl"));
        (remote || matches!(&*key, "lfs.url" | "lfs.pushurl")).then_some(value)
    })
}

/// The computer of a server address, without user and port.
fn host(address: &str) -> Option<String> {
    let authority = match address.split_once("://") {
        Some((_, rest)) => rest.split(['/', '?', '#']).next()?,
        None => address.split_once(':').filter(|(before, _)| before.contains('@'))?.0,
    };
    let server = authority.rsplit_once('@').map_or(authority, |(_, server)| server);
    let port = |port: &str| port.bytes().all(|b| b.is_ascii_digit());
    let host = server.rsplit_once(':').filter(|(_, after)| port(after)).map_or(server, |(host, _)| host);
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// Windows contacts the computer named by such a path as soon as anything looks at it.
// shortcut: mapped drives and links to network folders look local, ask the system if that matters.
fn network_path(path: &str) -> bool {
    let path = path.replace('\\', "/").to_ascii_lowercase();
    match path.strip_prefix("file://") {
        Some(rest) => !rest.starts_with('/') || rest.starts_with("//") || rest.contains('%'),
        None => {
            let path = path.strip_prefix("file:").unwrap_or(&path);
            // `/??/` is how Windows itself writes what starts with `//`.
            path.starts_with("//") || path.starts_with("/??/")
        }
    }
}

/// Before any Git command: reading its settings is enough for Git to reach for a network folder they name.
/// All the folders above too: Git goes on upwards past a `.git` it does not recognise.
fn refuse_network_names(root: &Path) -> Result<(), Error> {
    for folder in root.ancestors() {
        if check_dot(folder)? {
            break;
        }
        // With `HEAD` and `commondir` Git takes the folder itself for a history, and reads where that points.
        if folder.join("commondir").symlink_metadata().is_ok() {
            return Err(Error::UnsafeSettings);
        }
    }
    Ok(())
}

/// Git reads the histories inside the folder too, as soon as it lists or adds files. Links are not followed.
fn check_nested(top: &Path) -> Result<(), Error> {
    let mut folders = vec![top.to_owned()];
    while let Some(folder) = folders.pop() {
        // What cannot be read here, Git cannot read either.
        for item in fs::read_dir(&folder).into_iter().flatten().flatten() {
            if item.file_name().eq_ignore_ascii_case(".git") {
                if folder != top {
                    check_dot(&folder)?;
                }
            } else if item.file_type().is_ok_and(|kind| kind.is_dir()) {
                folders.push(item.path());
            }
        }
    }
    Ok(())
}

/// Checks the `.git` of one folder, if any. True if Git stops there.
fn check_dot(folder: &Path) -> Result<bool, Error> {
    let dot = folder.join(".git");
    let Ok(data) = dot.symlink_metadata() else { return Ok(false) };
    let git = if data.is_file() {
        pointed(folder, &fs::read(&dot)?, "gitdir: ")?
    } else if data.is_dir() {
        dot
    } else {
        return Err(Error::UnsafeSettings);
    };
    check_git_folder(&git)?;
    // A worktree keeps its settings in the main folder.
    let common = match fs::read(git.join("commondir")) {
        Ok(bytes) => {
            let common = pointed(&git, &bytes, "")?;
            check_git_folder(&common)?;
            common
        }
        Err(_) => git.clone(),
    };
    Ok(recognised(&git, &common))
}

/// The folder a `.git` file or `commondir` names, only if Git cannot read it any other way.
fn pointed(base: &Path, bytes: &[u8], prefix: &str) -> Result<PathBuf, Error> {
    let path = std::str::from_utf8(bytes).ok().and_then(|named| named.strip_prefix(prefix));
    let path = path.ok_or(Error::UnsafeSettings)?.trim_end_matches(['\r', '\n']);
    // `network_path` comes before any look at the folder: looking is enough to contact it.
    let drive = matches!(Path::new(path).components().next(), Some(Component::Prefix(_)));
    if path.is_empty() || path != path.trim() || network_path(path) || drive && !Path::new(path).is_absolute() {
        return Err(Error::UnsafeSettings);
    }
    // One step at a time: a link on the way could lead to another computer, and `join` may drop `a/..` unseen.
    let mut folder = base.to_owned();
    for part in Path::new(path).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => _ = folder.pop(),
            Component::Prefix(_) | Component::RootDir => folder.push(part),
            Component::Normal(name) => {
                folder.push(name);
                // Not `is_dir`, which follows a link.
                if !folder.symlink_metadata().is_ok_and(|data| data.is_dir()) {
                    return Err(Error::UnsafeSettings);
                }
            }
        }
    }
    Ok(folder)
}

/// Whether Git stops here. Anything less and it may go on upwards, so this is not more lenient than Git.
fn recognised(git: &Path, common: &Path) -> bool {
    let head = fs::read(git.join("HEAD")).unwrap_or_default();
    // Git reads only the first 255 bytes.
    let named = head.len() <= 255
        && (head.starts_with(b"ref: refs/") || {
            let end = head.iter().rposition(|b| !matches!(b, b'\r' | b'\n')).map_or(0, |last| last + 1);
            std::str::from_utf8(&head[..end]).is_ok_and(|id| check_id(id).is_ok())
        });
    named && common.join("objects").is_dir() && common.join("refs").is_dir()
}

fn check_git_folder(git: &Path) -> Result<(), Error> {
    if git.symlink_metadata().is_ok_and(|data| data.is_symlink()) || has_link(git)? {
        return Err(Error::UnsafeSettings);
    }
    // Grafts change which version comes before which.
    if git.join("info/grafts").symlink_metadata().is_ok() {
        return Err(Error::UnsafeSettings);
    }
    for worktree in fs::read_dir(git.join("worktrees")).into_iter().flatten().flatten() {
        if fs::read(worktree.path().join("gitdir")).is_ok_and(|named| network_path(text(&named).trim())) {
            return Err(Error::UnsafeSettings);
        }
    }
    // The old ways to name a remote: an address in there is never looked at here.
    for old in ["remotes", "branches"] {
        if has_file(&git.join(old))? {
            return Err(Error::UnsafeSettings);
        }
    }
    let read = |name: &str| fs::read(git.join(name)).map(|bytes| text(&bytes)).unwrap_or_default();
    // Quoted paths and chains of alternates: none is accepted.
    let named = read("objects/info/alternates").lines().any(|line| !line.is_empty() && !line.starts_with('#'))
        || {
            let settings = ["config", "config.worktree"].map(read);
            // A partial clone fetches by itself what is missing, also when it is inside another history.
            let partial = settings.iter().any(|file| {
                let file = file.to_ascii_lowercase();
                file.contains("promisor") || file.contains("partialclone")
            });
            settings.iter().any(|file| config_refused(file, partial))
        };
    if named { Err(Error::UnsafeSettings) } else { Ok(()) }
}

/// A link anywhere inside can lead Git to another computer. Names only, nothing is followed.
fn has_link(folder: &Path) -> Result<bool, Error> {
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        let items = match fs::read_dir(folder) {
            Ok(items) => items,
            // Gone in the meantime, or not there at all.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        for item in items {
            let item = item?;
            let kind = item.file_type()?;
            if kind.is_symlink() {
                return Ok(true);
            }
            if kind.is_dir() {
                folders.push(item.path());
            }
        }
    }
    Ok(false)
}

/// Anything but folders, at any depth.
fn has_file(folder: &Path) -> Result<bool, Error> {
    let items = match fs::read_dir(folder) {
        Ok(items) => items,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    for item in items {
        let item = item?;
        if !item.file_type()?.is_dir() || has_file(&item.path())? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Reads a settings file as Git does, without following it: true with an included file, or a network
/// path as a value or in the name of a section.
fn config_refused(file: &str, remotes_too: bool) -> bool {
    let file = file.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let mut chars = file.chars();
    let mut section = String::new();
    while let Some(first) = chars.next() {
        match first {
            '#' | ';' => _ = chars.find(|c| *c == '\n'),
            '[' => {
                let (mut header, mut quoted) = (String::new(), false);
                while let Some(c) = chars.next() {
                    match c {
                        '"' => quoted = !quoted,
                        '\\' => header.extend(chars.next()),
                        ']' if !quoted => break,
                        '\n' => break,
                        c => header.push(c),
                    }
                }
                let (name, part) = header.split_once([' ', '\t', '.']).unwrap_or((&header, ""));
                section = name.to_ascii_lowercase();
                if section.starts_with("include") || network_path(part.trim()) {
                    return true;
                }
            }
            c if c.is_whitespace() => {}
            _ => {
                // A name, then perhaps `=` and a value.
                let mut rest = chars.clone();
                let mut key = first.to_string();
                let has_value = rest.find(|c| {
                    let end = matches!(c, '=' | '\n' | '#' | ';');
                    if !end {
                        key.push(*c);
                    }
                    end
                });
                chars = rest;
                match has_value {
                    Some('=') => {}
                    Some('#' | ';') => {
                        chars.find(|c| *c == '\n');
                        continue;
                    }
                    _ => continue,
                }
                let (mut value, mut quoted) = (String::new(), false);
                while let Some(c) = chars.next() {
                    match c {
                        '"' => quoted = !quoted,
                        '\\' => match chars.next() {
                            Some('\n') | None => {}
                            Some(c) => value.push(c),
                        },
                        '\n' => break,
                        '#' | ';' if !quoted => {
                            chars.find(|c| *c == '\n');
                            break;
                        }
                        c => value.push(c),
                    }
                }
                let value = value.trim();
                // Where the collaborators are is only reached by a synchronisation, which refuses it.
                let other_side = matches!(
                    (&*section, &*key.trim().to_ascii_lowercase()),
                    ("remote", "url" | "pushurl" | "pushdefault") | ("branch", "remote" | "pushremote")
                );
                if (remotes_too || !other_side) && network_path(value.strip_prefix(":(optional)").unwrap_or(value)) {
                    return true;
                }
            }
        }
    }
    false
}

/// An address that is a folder, on this computer or on the network.
fn folder_path(address: &str) -> bool {
    if let Some((scheme, _)) = address.split_once("://") {
        return scheme.eq_ignore_ascii_case("file");
    }
    // Before a colon there is a server, unless it is a drive letter or part of a path.
    address.split_once(':').is_none_or(|(before, _)| {
        before.eq_ignore_ascii_case("file") || before.len() == 1 || before.contains(['/', '\\'])
    })
}

/// Whether the folder's own settings give a network folder as the other side.
fn names_network_remote(listing: &[u8]) -> bool {
    parts(listing).as_chunks::<2>().0.iter().any(|[scope, entry]| {
        let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
        let (section, rest) = key.split_once('.').unwrap_or((key, ""));
        let (part, name) = rest.rsplit_once('.').unwrap_or(("", rest));
        let other_side = matches!(
            (section, name),
            ("remote", "url" | "pushurl" | "pushdefault" | "lfsdefault" | "lfspushdefault")
                | ("branch", "remote" | "pushremote")
        );
        // The name of a remote can be its address.
        let named = section == "remote" && network_path(part);
        matches!(scope.as_str(), "local" | "worktree") && (named || other_side && network_path(value))
    })
}

fn names_partial_clone(listing: &[u8]) -> bool {
    parts(listing).as_chunks::<2>().0.iter().any(|[scope, entry]| {
        let key = entry.split_once('\n').map_or(entry.as_str(), |(key, _)| key);
        let name = key.rsplit_once('.').map_or(key, |(_, name)| name);
        matches!(scope.as_str(), "local" | "worktree") && (name == "promisor" || name.starts_with("partialclone"))
    })
}

/// Says which setting stopped it, for who helps the user. Without the middle of the key, which can be an
/// address with a password, and never the value.
fn refused<T>(section: &str, name: &str) -> Option<T> {
    eprintln!("git: setting not accepted: {section}.{name}");
    None
}

/// The parts of a `-z` output.
fn parts(bytes: &[u8]) -> Vec<String> {
    bytes.split(|b| *b == 0).filter(|part| !part.is_empty()).map(text).collect()
}

/// Ids come from the web side: anything else could be read as an option.
fn check_id(id: &str) -> Result<(), Error> {
    let valid = matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit());
    if valid { Ok(()) } else { Err(Error::Missing) }
}

impl Repository<'_> {
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(&self.git);
        for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_PREFIX"] {
            command.env_remove(name);
        }
        command
            // Looking at a folder must not start a program chosen by that folder.
            .args(["-c", "core.fsmonitor=false", "-c", "color.ui=false", "-c", "core.safecrlf=false"])
            .args(["-c", &format!("core.bigFileThreshold={MAX_TEXT}")])
            .args(["-c", "core.protectNTFS=true", "-c", "core.protectHFS=true"])
            .args(["-c", "safe.bareRepository=explicit"])
            // The settings of a submodule are not checked: nothing goes in to run Git there.
            .args(["-c", "submodule.recurse=false", "-c", "diff.submodule=short"])
            .args(self.safe.iter().flat_map(|setting| ["-c", setting]))
            .args(args)
            .current_dir(&self.folder)
            .envs([("LC_ALL", "C"), ("GIT_TERMINAL_PROMPT", "0"), ("GIT_LITERAL_PATHSPECS", "1")])
            .env("GIT_OPTIONAL_LOCKS", "0")
            // A missing object is not fetched on the spot, from a place the folder chooses.
            .env("GIT_NO_LAZY_FETCH", "1")
            // `refs/replace` would show other text than the one that is sent.
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            // Wins over the settings. A folder as the other side would run the hooks it contains.
            // The tests use folders as servers.
            .env("GIT_ALLOW_PROTOCOL", PROTOCOLS.join(":") + if cfg!(test) { ":file" } else { "" })
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // Never the settings, the passwords or the windows of who runs the tests. A `gitconfig` above the
        // project stands for the settings of its user.
        #[cfg(test)]
        command.envs([("GIT_CONFIG_NOSYSTEM", "1"), ("GIT_ASKPASS", ""), ("GCM_INTERACTIVE", "never")]).env(
            "GIT_CONFIG_GLOBAL",
            self.folder.ancestors().map(|f| f.join("gitconfig")).find(|f| f.is_file()).unwrap_or("/dev/null".into()),
        );
        if self.network_remote || self.lfs_elsewhere.get() {
            command.env("GIT_LFS_SKIP_SMUDGE", "1");
        }
        command
    }

    /// The `.lfsconfig` git-lfs reads now: the file, else the one in the index, else the last version's.
    fn check_lfs_here(&self) -> Result<(), Error> {
        let up = self.up();
        let file = format!("{up}.lfsconfig");
        match self.folder.join(&file).symlink_metadata() {
            // It could lead to a file that nobody reads here.
            Ok(data) if data.is_symlink() => return Err(Error::UnsafeSettings),
            Ok(data) if data.is_file() => {
                self.check_lfs_config(&["--file", &file])?;
                return self.check_lfs_attributes(".lfsconfig", None);
            }
            _ => {}
        }
        let index = ["-C", &up, "ls-files", "-z", "-s", "--", ".lfsconfig"];
        for args in [&index[..], &["ls-tree", "-z", "--full-tree", "HEAD"]] {
            let output = self.output(args, None)?;
            // Nothing to read before the first version, and git-lfs cannot read what Git cannot.
            if output.status.success() && !output.stdout.is_empty() {
                let listed = parts(&output.stdout);
                self.check_lfs_listed(&output.stdout, None)?;
                if listed.iter().any(|entry| entry.ends_with("\t.lfsconfig")) {
                    break;
                }
            }
        }
        Ok(())
    }

    /// From the open folder to the top of the repository.
    fn up(&self) -> String {
        "../".repeat(self.prefix.as_deref().unwrap_or_default().matches('/').count())
    }

    /// Before the files of a version reach the folder.
    fn check_lfs_of(&self, id: &str) -> Result<(), Error> {
        self.check_lfs_listed(&self.run(&["ls-tree", "-z", "--full-tree", id])?, Some(id))
    }

    /// The lines of `ls-tree` or `ls-files -s`. With `version`, its files are about to be written.
    fn check_lfs_listed(&self, listing: &[u8], version: Option<&str>) -> Result<(), Error> {
        for entry in parts(listing) {
            let Some((fields, name)) = entry.split_once('\t') else { continue };
            // Windows opens it whatever its capitals.
            if !name.eq_ignore_ascii_case(".lfsconfig") {
                continue;
            }
            let mut fields = fields.split(' ');
            let (Some("100644" | "100755"), Some(id)) = (fields.next(), fields.find(|f| f.len() >= 40)) else {
                return Err(Error::UnsafeSettings);
            };
            self.check_lfs_config(&["--blob", id])?;
            if let Some(version) = version {
                self.check_lfs_attributes(name, Some(version))?;
                // Git can also write it following the attributes the folder has now.
                self.check_lfs_attributes(name, None)?;
            }
        }
        Ok(())
    }

    fn check_lfs_config(&self, source: &[&str]) -> Result<(), Error> {
        // `check-attr --source`, used on what goes with this file.
        if self.version < (2, 40) {
            return Err(Error::OldGit);
        }
        let output = self.output(&[&["config", "--list"], source].concat(), None)?;
        let listing = text(&output.stdout);
        if !output.status.success() || !lfsconfig_safe(&listing) {
            return Err(Error::UnsafeSettings);
        }
        self.check_lfs_hosts(&listing)
    }

    /// Large files go only where the text goes. Elsewhere, history and saving go on without them.
    fn check_lfs_hosts(&self, listing: &str) -> Result<(), Error> {
        if lfs_addresses(listing).next().is_none() {
            return Ok(());
        }
        let (fetch, push) = self.addresses(&self.used_remote()?)?;
        let used: Vec<_> = fetch.iter().chain(&push).collect();
        for address in lfs_addresses(listing) {
            // As `url.*.insteadOf` rewrites it. Nothing is contacted.
            let real = text(&self.run(&["ls-remote", "--get-url", "--", address])?);
            let real = real.trim();
            let plain = |a: &str| a.to_ascii_lowercase().starts_with("http://");
            // Without a remote, or with one whose computer is not known, nothing says it is the same place.
            let elsewhere = used.is_empty() || used.iter().any(|used| host(used).is_none_or(|used| host(real) != Some(used)));
            if elsewhere || plain(real) && !used.iter().all(|used| plain(used)) {
                self.lfs_elsewhere.set(true);
            }
        }
        Ok(())
    }

    /// For what reaches the other computers.
    fn refuse_lfs_elsewhere(&self) -> Result<(), Error> {
        if self.lfs_elsewhere.get() { Err(Error::UnsafeSettings) } else { Ok(()) }
    }

    /// The remote a synchronisation goes to, and the line of work there if the branch already says it.
    fn chosen_remote(&self, branch: &str) -> Result<(Option<String>, Option<String>), Error> {
        let setting = |name: &str| self.setting(&format!("branch.{branch}.{name}"));
        if let (Some(remote), Some(theirs)) = (setting("remote")?, setting("merge")?)
            && remote != "."
        {
            return Ok((Some(remote), Some(theirs)));
        }
        let remotes = text(&self.run(&["remote"])?);
        let mut names = remotes.lines();
        let remote = match (names.next(), names.next()) {
            (Some(only), None) => Some(only),
            _ => remotes.lines().find(|name| *name == "origin"),
        };
        Ok((remote.map(str::to_owned), None))
    }

    fn used_remote(&self) -> Result<String, Error> {
        let branch = text(&self.output(&["symbolic-ref", "-q", "--short", "HEAD"], None)?.stdout);
        Ok(self.chosen_remote(branch.trim_end())?.0.unwrap_or_else(|| "origin".to_owned()))
    }

    /// Where `remote` is read from and sent to. Without a remote of that name there is nothing.
    fn addresses(&self, remote: &str) -> Result<(Vec<String>, Vec<String>), Error> {
        let get = |way: &[&str]| -> Result<Vec<String>, Error> {
            let output = self.output(&[&["remote", "get-url"], way, &["--", remote]].concat(), None)?;
            let found = if output.status.success() { text(&output.stdout) } else { String::new() };
            Ok(found.lines().map(str::to_owned).collect())
        };
        Ok((get(&["--all"])?, get(&["--push", "--all"])?))
    }

    /// A filter, an encoding or `ident` would make the written file differ from the one checked in the version.
    fn check_lfs_attributes(&self, name: &str, version: Option<&str>) -> Result<(), Error> {
        let up = self.up();
        let source = version.map(|id| format!("--source={id}"));
        let mut args = vec!["-C", &up, "check-attr", "-z"];
        args.extend(source.as_deref());
        args.extend(["filter", "working-tree-encoding", "ident", "--", name]);
        let output = self.output(&args, None)?;
        // Path, attribute and value, three times. An empty value is left out, and so refused.
        let found = parts(&output.stdout);
        let none = |i: usize| matches!(found[i].as_str(), "unspecified" | "unset");
        let safe = output.status.success() && found.len() == 9 && none(2) && none(5) && none(8);
        if safe { Ok(()) } else { Err(Error::UnsafeSettings) }
    }

    fn output(&self, args: &[&str], input: Option<&[u8]>) -> Result<Output, Error> {
        let mut command = self.command(args);
        match self.search {
            Some(runner) if input.is_none() => runner.run(&mut command),
            _ => Self::finish(command, input),
        }
    }

    /// For what is shown or joined: a received `.gitattributes` must not hide or mix lines. Older Git
    /// ignores the variable.
    fn without_attributes(&self, args: &[&str]) -> Result<Output, Error> {
        let empty = text(&self.run_with(&["hash-object", "-t", "tree", "--stdin"], Some(b""))?);
        let mut command = self.command(args);
        command.env("GIT_ATTR_SOURCE", empty.trim_end());
        Self::finish(command, None)
    }

    /// These win over every attribute source. git-lfs may write its own here.
    fn check_own_attributes(&self, settings: &[String]) -> Result<(), Error> {
        let git = text(&self.run(&["rev-parse", "--git-common-dir"])?);
        let file = self.folder.join(git.trim_end()).join("info/attributes");
        let safe = match file.symlink_metadata() {
            Ok(data) => data.is_file() && plain_attributes(&text(&fs::read(&file)?), settings),
            Err(_) => true,
        };
        if safe { Ok(()) } else { Err(Error::UnsafeSettings) }
    }

    fn finish(mut command: Command, input: Option<&[u8]>) -> Result<Output, Error> {
        let mut child = quiet(&mut command).spawn()?;
        // Git reads all of this before it answers, so writing first cannot block.
        if let (Some(mut stdin), Some(input)) = (child.stdin.take(), input) {
            let _ = stdin.write_all(input);
        }
        Ok(child.wait_with_output()?)
    }

    fn run(&self, args: &[&str]) -> Result<Vec<u8>, Error> {
        self.run_with(args, None)
    }

    fn run_with(&self, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>, Error> {
        let output = self.output(args, input)?;
        if output.status.success() { Ok(output.stdout) } else { Err(refusal(&output)) }
    }

    fn succeeds(&self, args: &[&str]) -> Result<bool, Error> {
        Ok(self.output(args, None)?.status.success())
    }

    /// The pathspec that keeps an operation inside the open folder, when the repository is larger.
    fn scope(&self) -> &'static [&'static str] {
        if self.prefix.as_deref().unwrap_or("").is_empty() { &[] } else { &["--", "."] }
    }

    fn has_versions(&self) -> Result<bool, Error> {
        Ok(self.prefix.is_some() && self.succeeds(&["rev-parse", "-q", "--verify", "HEAD"])?)
    }

    /// Stops if another program left something halfway: a new version would hide the problem.
    fn check_ready(&self) -> Result<(), Error> {
        let folder = PathBuf::from(text(&self.run(&["rev-parse", "--absolute-git-dir"])?).trim_end());
        let halfway =
            ["MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "BISECT_LOG", "rebase-merge", "rebase-apply"];
        if halfway.iter().any(|name| folder.join(name).exists())
            || !self.succeeds(&["symbolic-ref", "-q", "HEAD"])?
            || !self.run(&["ls-files", "-z", "--unmerged"])?.is_empty()
        {
            return Err(Error::GitBusy);
        }
        Ok(())
    }

    /// Changes since the last version, and the folders with a history of their own.
    fn unsaved(&self) -> Result<(Vec<Change>, Vec<String>), Error> {
        let Some(prefix) = &self.prefix else { return Ok(self.first_files()) };
        let args =
            ["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all", IGNORE_DIRTY, "--", "."];
        let (mut changes, mut separate) = (Vec::new(), Vec::new());
        for entry in parts(&self.run(&args)?) {
            let Some((state, path)) = entry.split_at_checked(3) else { continue };
            // Status counts paths from the top of the repository, every other command from here.
            let path = path.strip_prefix(prefix.as_str()).unwrap_or(path).to_owned();
            if path.ends_with('/') {
                separate.push(path);
                continue;
            }
            let kind = match state.as_bytes() {
                [b'?', ..] => Kind::Added,
                [_, b'D', _] | [b'D', b' ', _] => Kind::Deleted,
                [b'A', ..] => Kind::Added,
                _ => Kind::Modified,
            };
            changes.push(Change { path, old: None, kind });
        }
        if changes.iter().any(|c| c.kind == Kind::Modified) {
            // Status also counts files where only the line endings differ, but no version can hold that.
            let args = ["diff", "--name-only", "-z", "--no-renames", "--no-ext-diff", IGNORE_DIRTY, "--relative", "HEAD", "--", "."];
            let real: HashSet<_> = parts(&self.run(&args)?).into_iter().collect();
            changes.retain(|c| c.kind != Kind::Modified || real.contains(&c.path));
        }
        Ok((changes, separate))
    }

    /// Without a repository Git cannot say what the first version would contain.
    fn first_files(&self) -> (Vec<Change>, Vec<String>) {
        let (mut found, mut separate) = (Vec::new(), Vec::new());
        let mut folders = vec![(self.folder.clone(), String::new())];
        while let Some((folder, prefix)) = folders.pop() {
            for item in fs::read_dir(folder).into_iter().flatten().flatten() {
                let path = format!("{prefix}{}", item.file_name().to_string_lossy());
                if item.file_type().is_ok_and(|kind| kind.is_dir()) {
                    if item.path().join(".git").exists() {
                        separate.push(path + "/");
                    } else {
                        folders.push((item.path(), path + "/"));
                    }
                } else if !IGNORED.lines().any(|name| path.ends_with(name.trim_start_matches('*'))) {
                    found.push(Change { path, old: None, kind: Kind::Added });
                }
                if found.len() >= MAX_FIRST_FILES {
                    return (found, separate);
                }
            }
        }
        found.sort_by(|a, b| a.path.cmp(&b.path));
        (found, separate)
    }

    fn setting(&self, name: &str) -> Result<Option<String>, Error> {
        let output = self.output(&["config", "--get", name], None)?;
        let value = text(&output.stdout).trim().to_owned();
        Ok((output.status.success() && !value.is_empty()).then_some(value))
    }

    /// The name and address Git would sign with. None if the folder brings them and nobody wrote them
    /// here: a copied folder would sign as who prepared it.
    fn author(&self) -> Result<Option<(String, String)>, Error> {
        Ok(self.found_author()?.and_then(|(name, email, known)| known.then_some((name, email))))
    }

    /// What the folder brings and nobody has written here yet: to propose it, never to sign with it.
    pub fn proposed_author(&self) -> Result<Option<Author>, Error> {
        // An incomplete one is never known: it is proposed too, so it is not replaced unseen.
        let found = self.found_author()?.filter(|(_, _, known)| !known);
        Ok(found.map(|(name, email, _)| Author { name, email }))
    }

    /// The name and address Git would use, and whether they can be trusted.
    fn found_author(&self) -> Result<Option<(String, String, bool)>, Error> {
        let get = |name: &str| -> Result<Option<(bool, String)>, Error> {
            let output = self.output(&["config", "--show-scope", "--null", "--get", name], None)?;
            let found = parts(&output.stdout);
            let [scope, value] = &found[..] else { return Ok(None) };
            let value = value.trim().to_owned();
            let folder = matches!(scope.as_str(), "local" | "worktree");
            Ok((output.status.success() && !value.is_empty()).then_some((folder, value)))
        };
        let (name, email) = (get("user.name")?, get("user.email")?);
        if name.is_none() && email.is_none() {
            return Ok(None);
        }
        let complete = name.is_some() && email.is_some();
        let ((a, name), (b, email)) = (name.unwrap_or_default(), email.unwrap_or_default());
        let entered = self.entered.lock().unwrap_or_else(PoisonError::into_inner);
        let known = complete && (!(a || b) || entered.pairs.contains(&format!("{name}\0{email}")));
        Ok(Some((name, email, known)))
    }

    /// Never invents a name: without a valid one, the user has to say it.
    fn check_author(&self, author: &Option<Author>) -> Result<(), Error> {
        let known = match author {
            Some(Author { name, email }) => {
                let good = |s: &str| !s.trim().is_empty() && !s.contains(['<', '>', '\n', '\0']);
                good(name) && good(email) && email.contains('@')
            }
            None => self.author()?.is_some(),
        };
        if known { Ok(()) } else { Err(Error::NoAuthor) }
    }

    /// Only for this project.
    fn set_author(&self, author: Option<Author>) -> Result<(), Error> {
        if let Some(Author { name, email }) = author {
            self.run(&["config", "--local", "user.name", name.trim()])?;
            self.run(&["config", "--local", "user.email", email.trim()])?;
            remember(self.entered, format!("{}\0{}", name.trim(), email.trim()));
        }
        Ok(())
    }

    /// The name to sign with, also before the project has a history.
    pub fn author_name(&self, author: Option<Author>) -> Result<String, Error> {
        self.check_author(&author)?;
        let name = author.as_ref().map(|a| a.name.trim().to_owned());
        if self.prefix.is_some() {
            self.set_author(author)?;
        }
        Ok(name.or(self.author()?.map(|(name, _)| name)).unwrap_or_default())
    }

    pub fn status(&self) -> Result<Status, Error> {
        if self.prefix.is_some() {
            self.check_ready()?;
        }
        let (changes, separate) = self.unsaved()?;
        Ok(Status { started: self.prefix.is_some(), changes, separate })
    }

    pub fn save(&mut self, message: &str, author: Option<Author>) -> Result<(), Error> {
        self.check_author(&author)?;
        if self.unsaved()?.0.is_empty() {
            return Err(Error::NoChanges);
        }
        self.begin()?;
        self.set_author(author)?;
        self.check_ready()?;
        self.record(message, &self.unsaved()?.0)
    }

    /// Gives the folder a history, still without versions, if it has none.
    fn begin(&mut self) -> Result<(), Error> {
        if self.prefix.is_none() {
            self.run(&["init", "-q", "-b", "main"])?;
            self.prefix = Some(String::new());
            // An existing file is the user's choice: create_new leaves it alone.
            if let Ok(mut file) =
                OpenOptions::new().write(true).create_new(true).open(self.folder.join(".gitignore"))
            {
                file.write_all(IGNORED.as_bytes())?;
            }
        }
        Ok(())
    }

    fn exists(&self, path: &str) -> bool {
        self.folder.join(path).symlink_metadata().is_ok()
    }

    /// Adds a version with these changes and nothing else.
    fn record(&self, message: &str, changes: &[Change]) -> Result<(), Error> {
        // Deleted files go by themselves: `add` refuses them when their name is now ignored.
        let paths = |deleted: bool| {
            let chosen = changes.iter().filter(|c| (c.kind == Kind::Deleted) == deleted);
            chosen.map(|c| c.path.as_str()).collect::<Vec<_>>().join("\0")
        };
        let (gone, kept) = (paths(true), paths(false));
        let list = ["--pathspec-from-file=-", "--pathspec-file-nul"];
        if !gone.is_empty() {
            self.run_with(&["update-index", "--force-remove", "-z", "--stdin"], Some(gone.as_bytes()))?;
        }
        // Without any path Git would add everything.
        if !kept.is_empty() {
            self.run_with(&["add", "-A", list[0], list[1]], Some(kept.as_bytes()))?;
        }
        let message = format!("--message={message}");
        if self.scope().is_empty() {
            self.run(&["commit", "-q", &message])?;
        } else {
            let all = [gone, kept].join("\0");
            let all = all.trim_matches('\0').as_bytes();
            self.run_with(&["commit", "-q", &message, "--only", list[0], list[1]], Some(all))?;
        }
        Ok(())
    }

    /// The most recent first, a page at a time.
    pub fn list(&self, skip: usize) -> Result<Vec<Version>, Error> {
        if !self.has_versions()? {
            return Ok(Vec::new());
        }
        let me = self.author()?.map(|(_, email)| email);
        let (skip, count) = (format!("--skip={skip}"), format!("--max-count={PAGE}"));
        // A name or a title can hold anything but NUL.
        let format = "--format=%H%x00%an%x00%ae%x00%aI%x00%s";
        let mut args = vec!["log", "-z", "--no-show-signature", format, &skip, &count];
        args.extend(self.scope());
        let output = self.run(&args)?;
        // Not `parts`: an empty title is a field too.
        let fields: Vec<_> = output.split(|b| *b == 0).map(text).collect();
        Ok(fields
            .as_chunks::<5>()
            .0
            .iter()
            .map(|[id, author, email, date, message]| {
                let mine = Some(email) == me.as_ref();
                let [id, author, date, message] = [id, author, date, message].map(String::clone);
                Version { id, author, mine, date, message }
            })
            .collect())
    }

    /// The command that compares a version with the one before it, or with the files as they are now.
    fn difference<'a>(id: &'a str, with_now: bool) -> Vec<&'a str> {
        let mut args = if with_now {
            vec!["diff", "--no-renames", id]
        } else {
            vec!["show", "--format=", "--no-show-signature", "--find-renames", "-m", "--first-parent", id]
        };
        args.extend(["--relative", "--no-ext-diff", "--no-textconv", IGNORE_DIRTY]);
        args
    }

    pub fn changes(&self, id: &str, with_now: bool) -> Result<Vec<Change>, Error> {
        check_id(id)?;
        let mut args = Self::difference(id, with_now);
        args.extend(["--name-status", "-z", "--", "."]);
        let mut changes = Vec::new();
        let output = self.run(&args)?;
        let mut fields = parts(&output).into_iter();
        while let (Some(state), Some(path)) = (fields.next(), fields.next()) {
            changes.push(match state.trim_start().as_bytes().first() {
                Some(b'R') => {
                    let Some(new) = fields.next() else { break };
                    Change { path: new, old: Some(path), kind: Kind::Renamed }
                }
                Some(b'A') => Change { path, old: None, kind: Kind::Added },
                Some(b'D') => Change { path, old: None, kind: Kind::Deleted },
                _ => Change { path, old: None, kind: Kind::Modified },
            });
        }
        if with_now {
            // Git compares only the files it knows. A new one is still a difference.
            let known: HashSet<_> = parts(&self.run(&["ls-files", "-z"])?).into_iter().collect();
            let new = |c: &Change| c.kind == Kind::Added && !known.contains(&c.path);
            changes.extend(self.unsaved()?.0.into_iter().filter(new));
        }
        Ok(changes)
    }

    pub fn compare(&self, id: &str, with_now: bool, change: &Change) -> Result<Comparison, Error> {
        check_id(id)?;
        if with_now && change.kind == Kind::Added && self.run(&["ls-files", "-z", "--", &change.path])?.is_empty() {
            return self.new_file(&change.path);
        }
        let words = format!("--word-diff-regex={WORD}");
        let mut args = Self::difference(id, with_now);
        args.extend(["--word-diff=porcelain", &words, "--unified=2", "--", &change.path]);
        args.extend(change.old.as_deref());
        let output = self.without_attributes(&args)?;
        if !output.status.success() {
            return Err(refusal(&output));
        }
        let output = output.stdout;
        Ok(read_comparison(&text(&output)))
    }

    /// Git has nothing to say about a file that is in no version yet.
    fn new_file(&self, path: &str) -> Result<Comparison, Error> {
        let file = resolve(&self.folder.canonicalize()?, path)?;
        let big = file.metadata()?.len() > MAX_TEXT;
        let content = if big { Vec::new() } else { fs::read(file)? };
        if big || content.contains(&0) {
            return Ok(Comparison { binary: true, cut: false, pieces: Vec::new() });
        }
        Ok(Comparison { binary: false, cut: false, pieces: vec![Piece::Added(text(&content))] })
    }

    /// Makes the files as they were in `id`, as a new version. What was not saved yet becomes a
    /// version first. Returns the files that stopped it, if any.
    pub fn restore(
        &self,
        id: &str,
        message: &str,
        before: &str,
        author: Option<Author>,
    ) -> Result<Vec<String>, Error> {
        check_id(id)?;
        self.check_ready()?;
        self.check_lfs_of(id)?;
        self.check_author(&author)?;
        self.set_author(author)?;
        let unsaved = self.unsaved()?.0;

        // Files that are on disk but in no version, because of .gitignore: nothing could bring them back.
        let mut safe: HashSet<_> = parts(&self.run(&["ls-files", "-z"])?).into_iter().collect();
        safe.extend(unsaved.iter().filter(|c| c.kind != Kind::Deleted).map(|c| c.path.clone()));
        let mut in_the_way = Vec::new();
        for path in self.files_of(id)? {
            // Also a file where the version has a folder.
            let above = path.match_indices('/').map(|(end, _)| &path[..end]);
            let file = above.filter(|p| !self.folder.join(p).is_dir()).chain([path.as_str()]);
            let blocking = file.filter(|p| !safe.contains(*p) && self.exists(p)).map(str::to_owned).next();
            if let Some(path) = blocking.filter(|p| !in_the_way.contains(p)) {
                in_the_way.push(path);
            }
        }
        if !in_the_way.is_empty() {
            return Ok(in_the_way);
        }

        if !unsaved.is_empty() {
            self.record(before, &unsaved)?;
        }
        // What a failure below brings back.
        self.check_lfs_of("HEAD")?;
        let result = self.bring_back(id).and_then(|()| {
            // The text goes back, the conversation about it stays.
            if !self.run(&["ls-tree", "--name-only", "HEAD", "--", comments::FOLDER])?.is_empty() {
                self.run(&["restore", "--source=HEAD", "--staged", "--worktree", "--", comments::FOLDER])?;
            }
            if self.succeeds(&["diff", "--cached", "--quiet", "HEAD", "--", "."])? {
                return Err(Error::NoChanges);
            }
            let message = format!("--message={message}");
            let mut args = vec!["commit", "-q", &message];
            args.extend(self.scope());
            self.run(&args).map(|_| ())
        });
        if result.is_err() {
            // Everything was saved a moment ago, so the last version is what the user had.
            self.bring_back("HEAD")?;
            // Git forgets the files it had already added. None of them was there before: see above.
            let last: HashSet<_> = self.files_of("HEAD")?.into_iter().collect();
            let folder = self.folder.canonicalize()?;
            for path in self.files_of(id)?.iter().filter(|path| !last.contains(*path)) {
                // Never through a link that leads elsewhere.
                if resolve(&folder, path).is_ok() {
                    let _ = fs::remove_file(self.folder.join(path));
                }
            }
        }
        result.map(|()| Vec::new())
    }

    fn files_of(&self, id: &str) -> Result<Vec<String>, Error> {
        let mut files = parts(&self.run(&["ls-tree", "-r", "-z", "--name-only", id])?);
        files.retain(|path| stays_inside(path));
        Ok(files)
    }

    fn bring_back(&self, id: &str) -> Result<(), Error> {
        let source = format!("--source={id}");
        self.run(&["restore", &source, "--staged", "--worktree", "--", "."]).map(|_| ())
    }
}

/// Reads `--word-diff=porcelain`: one piece a line, where `~` stands for the end of a line of text.
fn read_comparison(output: &str) -> Comparison {
    let mut pieces: Vec<Piece> = Vec::new();
    let mut started = false;
    let mut cut = false;
    let same = |pieces: &mut Vec<Piece>, text: &str| match pieces.last_mut() {
        Some(Piece::Same(last)) => last.push_str(text),
        _ => pieces.push(Piece::Same(text.to_owned())),
    };
    for line in output.split('\n') {
        if line.starts_with("@@") {
            let from_the_top = ["@@ -1,", "@@ -1 ", "@@ -0,"].iter().any(|start| line.starts_with(start));
            if started || !from_the_top {
                pieces.push(Piece::Gap);
            }
            started = true;
            continue;
        }
        if !started {
            continue;
        }
        if pieces.len() >= MAX_PIECES {
            cut = true;
            break;
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        match line.split_at_checked(1) {
            Some((" ", text)) => same(&mut pieces, text),
            Some(("-", text)) => pieces.push(Piece::Removed(text.to_owned())),
            Some(("+", text)) => pieces.push(Piece::Added(text.to_owned())),
            Some(("~", _)) => same(&mut pieces, "\n"),
            _ => {}
        }
    }
    Comparison { binary: !started && output.contains("\nBinary files "), cut, pieces }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use tempfile::TempDir;

    pub struct Project {
        _temp: TempDir,
        pub root: PathBuf,
        pub versions: Versions,
    }

    impl Project {
        /// A project that already is in `temp`.
        pub fn at(temp: TempDir, root: &Path) -> Self {
            Project { _temp: temp, root: root.canonicalize().unwrap(), versions: Versions::default() }
        }

        /// A folder with an awkward name and two files, without a history.
        fn new() -> Self {
            let temp = TempDir::new().unwrap();
            let root = temp.path().join("Tesi perché no");
            fs::create_dir(&root).unwrap();
            let root = root.canonicalize().unwrap();
            let project = Project { _temp: temp, root, versions: Versions::default() };
            project.write("main.tex", "Uno due tre.\n");
            project.write("capitoli/metodo.tex", "Perché il metodo è così.\n");
            project
        }

        pub fn started() -> Self {
            let project = Self::new();
            project.save("Inizio");
            project
        }

        pub fn open(&self) -> Repository<'_> {
            self.versions.open(&self.root).unwrap()
        }

        pub fn save(&self, message: &str) {
            let author = Author { name: "Anna Rossi".into(), email: "anna@example.org".into() };
            self.open().save(message, Some(author)).unwrap();
        }

        pub fn git(&self, args: &[&str]) -> String {
            text(&self.open().run(args).unwrap())
        }

        /// Without the checks of `open`, to put in the project what it refuses.
        pub fn raw(&self, args: &[&str]) -> String {
            raw(&self.root, args)
        }

        pub fn write(&self, path: &str, text: &str) {
            let file = self.root.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }

        pub fn read(&self, path: &str) -> Option<String> {
            Some(fs::read_to_string(self.root.join(path)).ok()?.replace("\r\n", "\n"))
        }

        pub fn messages(&self) -> Vec<String> {
            self.open().list(0).unwrap().into_iter().map(|v| v.message).collect()
        }

        fn id(&self, message: &str) -> String {
            self.open().list(0).unwrap().into_iter().find(|v| v.message == message).unwrap().id
        }

        pub fn clean(&self) -> bool {
            self.open().unsaved().unwrap().0.is_empty()
        }

        pub fn hook(&self, name: &str, text: &str) {
            script(&self.root.join(".git/hooks").join(name), text);
            self.versions.run_hooks.store(true, std::sync::atomic::Ordering::Relaxed);
        }

        /// A path next to the project.
        pub fn outside(&self, path: &str) -> String {
            plain(&self.root.parent().unwrap().join(path)).to_string_lossy().into_owned()
        }

        pub fn empty() -> Self {
            let project = Self::new();
            fs::remove_dir_all(&project.root).unwrap();
            fs::create_dir(&project.root).unwrap();
            project
        }

        pub fn git_init(&self) {
            self.git(&["init", "-q", "-b", "main"]);
        }

        /// The same project, opened from one of its folders.
        pub fn inner(&self, folder: &str) -> Self {
            Self { _temp: TempDir::new().unwrap(), root: self.root.join(folder), versions: Versions::default() }
        }
    }

    pub fn script(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, format!("#!/bin/sh\n{text}\n")).unwrap();
        #[cfg(unix)]
        fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }

    #[test]
    fn comments_stay_when_the_text_goes_back() {
        let project = Project::started();
        project.write("main.tex", "Nuovo.\n");
        project.write("postille/uno.json", "{}\n");
        project.save("Con un commento");
        project.write("postille/due.json", "{}\n");
        let id = project.id("Inizio");
        assert!(project.open().restore(&id, "Indietro", "Prima", None).unwrap().is_empty());
        assert_eq!(project.read("main.tex").unwrap(), "Uno due tre.\n");
        assert!(project.read("postille/uno.json").is_some() && project.read("postille/due.json").is_some());
        assert!(project.clean());
    }

    #[test]
    fn line_endings_alone_are_not_a_change() {
        let project = Project::started();
        project.git(&["config", "core.autocrlf", "true"]);
        project.write("main.tex", "Uno due tre.\r\n");
        assert!(project.clean());
        assert!(matches!(project.open().save("Vuota", None), Err(Error::NoChanges)));
        project.write("capitoli/metodo.tex", "Altro.\n");
        assert_eq!(project.open().status().unwrap().changes.len(), 1);
        project.save("Metodo");
        assert!(project.clean());
    }

    #[test]
    fn starts_a_history_only_when_the_user_saves() {
        let project = Project::new();
        project.write("main.aux", "");
        let status = project.open().status().unwrap();
        let paths: Vec<_> = status.changes.iter().map(|c| c.path.as_str()).collect();
        assert_eq!((status.started, paths), (false, vec!["capitoli/metodo.tex", "main.tex"]));
        assert!(project.messages().is_empty() && !project.root.join(".git").exists());

        project.save("-m \"Prima\" #1 è");
        assert_eq!(project.messages(), ["-m \"Prima\" #1 è"]);
        assert!(project.clean());
        let tracked = project.git(&["-c", "core.quotepath=false", "ls-files"]);
        assert_eq!(tracked, ".gitignore\ncapitoli/metodo.tex\nmain.tex\n");
        assert!(matches!(project.open().save("Vuota", None), Err(Error::NoChanges)));
        assert!(project.open().list(0).unwrap()[0].mine);
    }

    #[test]
    fn asks_who_is_writing_before_touching_the_folder() {
        let project = Project::new();
        let author = Author { name: "Anna".into(), email: "non un indirizzo".into() };
        assert_eq!(project.open().save("x", Some(author)), Err(Error::NoAuthor));
        assert!(!project.root.join(".git").exists());
    }

    #[test]
    fn goes_back_and_forward_without_losing_anything() {
        for autocrlf in ["true", "false"] {
            let project = Project::started();
            project.git(&["config", "core.autocrlf", autocrlf]);
            project.write("main.tex", "Uno DUE tre.\n");
            project.write("nuovo.tex", "Nuovo\n");
            fs::remove_file(project.root.join("capitoli/metodo.tex")).unwrap();
            project.save("Seconda");
            // Not saved in any version when the user goes back.
            project.write("main.tex", "Non salvato\n");
            project.write("appunti.txt", "Appunti\n");

            let first = project.id("Inizio");
            assert!(project.open().restore(&first, "Torna", "Prima di tornare", None).unwrap().is_empty());
            assert_eq!(project.messages(), ["Torna", "Prima di tornare", "Seconda", "Inizio"]);
            assert_eq!(project.read("main.tex").unwrap(), "Uno due tre.\n");
            assert_eq!(project.read("capitoli/metodo.tex").unwrap(), "Perché il metodo è così.\n");
            assert_eq!((project.read("nuovo.tex"), project.read("appunti.txt")), (None, None));
            assert!(project.clean());

            let kept = project.id("Prima di tornare");
            project.open().restore(&kept, "Avanti", "-", None).unwrap();
            assert_eq!(project.read("main.tex").unwrap(), "Non salvato\n");
            assert_eq!(project.read("appunti.txt").unwrap(), "Appunti\n");
            assert_eq!(project.read("capitoli/metodo.tex"), None);
            assert!(project.clean());
            assert_eq!(project.open().restore(&kept, "Ancora", "-", None), Err(Error::NoChanges));
        }
    }

    #[test]
    fn starts_nothing_that_the_folder_asks_for() {
        let project = Project::started();
        let marks = project.outside("marks");
        fs::create_dir(&marks).unwrap();
        let touch = |name: &str| format!("touch '{}/{name}'", marks.replace('\\', "/"));
        project.write(".gitattributes", "*.tex filter=x diff=x merge=x\n");
        for key in ["filter.x.clean", "filter.x.smudge", "filter.x.process", "diff.x.textconv", "diff.external"] {
            project.git(&["config", key, &touch(key)]);
        }
        project.git(&["config", "filter.x.required", "true"]);
        for name in ["post-index-change", "reference-transaction", "pre-commit", "post-commit", "post-merge"] {
            script(&project.root.join(".git/hooks").join(name), &touch(name));
        }
        assert!(!project.clean());
        project.save("Uno");
        project.write("main.tex", "Uno due TRE.\n");
        assert!(!project.clean());
        project.save("Due");
        let first = project.id("Inizio");
        project.open().restore(&first, "Torna", "-", None).unwrap();
        assert_eq!(fs::read_dir(&marks).unwrap().count(), 0);
    }

    #[test]
    fn puts_back_what_the_user_chose() {
        let listing = [
            ("global", "core.sshcommand\nssh -i chiave"),
            ("global", "credential.helper\nmanager"),
            ("local", "core.sshcommand\nrm"),
            ("local", "credential.helper\n!rm"),
            ("local", "merge.a.b.driver\nrm"),
            ("local", "filter.lfs.clean\ngit-lfs clean -- %f"),
            ("local", "lfs.customtransfer.x.path\nrm"),
            ("local", "lfs.customtransfer.x.args\nx"),
            ("local", "remote.origin.url\nhttps://example.invalid/r.git"),
        ];
        let listing: String = listing.iter().map(|(scope, entry)| format!("{scope}\0{entry}\0")).collect();
        let expected = [
            "core.hooksPath=/dev/null",
            "core.sshcommand=ssh -i chiave",
            "merge.a.b.driver=git merge-file --marker-size=%L %A %O %B",
            "lfs.customtransfer.x.path=",
            "lfs.customtransfer.x.args=",
            "credential.helper=",
            "credential.helper=manager",
        ];
        assert_eq!(defused(listing.as_bytes()).unwrap(), expected);
        assert_eq!(defused(b"local\0filter.a=b.clean\nrm\0"), None);
    }

    fn listing(entries: &[(&str, &str)]) -> Vec<u8> {
        entries.iter().map(|(scope, entry)| format!("{scope}\0{entry}\0")).collect::<String>().into_bytes()
    }

    #[test]
    fn refuses_settings_that_cannot_be_neutralised() {
        for key in [
            "include.path",
            "includeif.onbranch:x.path",
            "hook.x.command",
            "gc.recentobjectshook",
            "http.proxy",
            "http.sslcainfo",
            "http.https://example.invalid/.extraheader",
            "remote.origin.proxy",
            "remote.origin.proxyauthmethod",
            "credential.httpproxy",
            "credential.https://example.invalid.httpsproxy",
            "credential.x",
            "credential.https://example.invalid.x",
            "fetch.bundleuri",
        ] {
            let entry = format!("{key}\nx");
            assert_eq!(defused(&listing(&[("local", &entry)])), None, "{key}");
            assert_eq!(defused(&listing(&[("worktree", &entry)])), None, "{key}");
            assert!(defused(&listing(&[("global", &entry)])).is_some(), "{key}");
        }
    }

    #[test]
    fn refuses_files_to_read_from_the_network() {
        for key in ["blame.ignorerevsfile", "mailmap.file", "diff.orderfile", "core.excludesfile", "core.attributesfile"] {
            for value in ["//server.invalid/x", "\\\\server.invalid\\x", ":(optional)//server.invalid/x"] {
                let entry = format!("{key}\n{value}");
                for scope in ["local", "worktree"] {
                    assert_eq!(defused(&listing(&[(scope, &entry)])), None, "{scope} {entry}");
                }
                assert!(defused(&listing(&[("global", &entry)])).is_some(), "{entry}");
            }
            assert!(defused(&listing(&[("local", &format!("{key}\n.names"))])).is_some(), "{key}");
        }
    }

    #[test]
    fn adds_nothing_for_a_normal_repository() {
        let normal = [
            ("local", "remote.origin.url\nhttps://example.invalid/r.git"),
            ("local", "remote.origin.fetch\n+refs/heads/*:refs/remotes/origin/*"),
            ("local", "branch.main.remote\norigin"),
            ("local", "user.name\nx"),
            ("local", "lfs.repositoryformatversion\n0"),
            ("local", "lfs.https://example.invalid/r.git/info/lfs.access\nbasic"),
            ("local", "http.postbuffer\n524288000"),
            ("local", "http.maxrequestbuffer\n1"),
            ("local", "http.maxrequests\n1"),
            ("local", "credential.https://example.invalid.username\nx"),
            ("local", "credential.usehttppath\ntrue"),
            ("local", "credential.https://example.invalid.provider\nx"),
            ("local", "core.autocrlf\ntrue"),
            ("local", "gui.wmstate\nnormal"),
            ("local", "gitk.geometry\nx"),
        ];
        assert_eq!(defused(&listing(&normal)).unwrap(), ["core.hooksPath=/dev/null"]);
    }

    #[test]
    fn keeps_certificates_checked_and_aliases_the_users_own() {
        let entries = [
            ("global", "alias.st\nstatus"),
            ("local", "alias.st\nx"),
            ("local", "alias.lfs\nx"),
            ("local", "http.sslverify\nfalse"),
            ("local", "http.https://example.invalid/.sslverify\nfalse"),
        ];
        let expected = [
            "core.hooksPath=/dev/null",
            "alias.st=status",
            "alias.lfs=",
            "http.sslverify=true",
            "http.https://example.invalid/.sslverify=true",
        ];
        assert_eq!(defused(&listing(&entries)).unwrap(), expected);
    }

    #[test]
    fn a_name_that_is_not_utf8_cannot_be_neutralised() {
        assert_eq!(defused(b"local\0filter.\xe9.clean\nx\0"), None);
        assert!(defused(b"local\0user.name\n\xe9\0").is_some());
    }

    #[test]
    fn the_folder_cannot_turn_off_the_protections() {
        let project = Project::started();
        project.git(&["config", "core.protectNTFS", "false"]);
        assert_eq!(project.git(&["config", "--type=bool", "--get", "core.protectNTFS"]), "true\n");
        let repository = project.open();
        let command = repository.command(&[]);
        let value = |name: &str| command.get_envs().find(|(key, _)| *key == name).and_then(|(_, value)| value);
        assert_eq!(value("GIT_NO_LAZY_FETCH"), Some("1".as_ref()));
        assert_eq!(value("GIT_ALLOW_PROTOCOL"), Some("https:http:ssh:file".as_ref()));
    }

    pub fn raw(folder: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(["-c", "user.name=Anna", "-c", "user.email=anna@example.org"])
            .args(args)
            .envs([("GIT_CONFIG_NOSYSTEM", "1"), ("GIT_CONFIG_GLOBAL", "/dev/null")])
            .current_dir(folder)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output.stderr));
        text(&output.stdout)
    }

    #[test]
    fn large_files_come_only_from_servers() {
        for good in ["https://example.invalid", "HTTP://example.invalid/a", "ssh://git@example.invalid/a", "git@example.invalid:a"] {
            assert!(lfs_safe(&format!("lfs.url={good}\n")), "{good}");
        }
        for bad in ["", "file:///example.invalid/x", "/example.invalid/x", "example.invalid/x", "git@example.invalid/x"] {
            for key in ["lfs.url", "lfs.pushurl", "remote.a.b.lfsurl", "remote.origin.lfspushurl"] {
                assert!(!lfs_safe(&format!("{key}={bad}\n")), "{key}={bad}");
            }
        }
        // git-lfs reads one setting per line, also inside a value.
        assert!(!lfs_safe("lfs.fetchexclude=x\nlfs.url=file:///example.invalid/x\n"));
        assert!(!lfs_safe("include.path=other\n"));
    }

    #[test]
    fn refuses_an_address_of_large_files_that_is_not_a_server() {
        const BAD: &str = "[lfs]\nurl = file:///example.invalid/x\n";
        let refused = |project: &Project, folder: &Path| {
            assert_eq!(project.versions.open(folder).err(), Some(Error::UnsafeSettings));
        };
        let project = Project::started();
        project.write(".lfsconfig", "[lfs]\nurl = https://example.invalid/a\n");
        project.save("Server");
        project.open();

        // The folder, also for a project in a folder inside it.
        project.write(".lfsconfig", BAD);
        refused(&project, &project.root);
        refused(&project, &project.root.join("capitoli").canonicalize().unwrap());

        // git-lfs reads the index, then the last version, when the file is not there.
        project.raw(&["add", ".lfsconfig"]);
        fs::remove_file(project.root.join(".lfsconfig")).unwrap();
        refused(&project, &project.root);
        project.raw(&["commit", "-q", "-m", "Cartella"]);
        let old = project.raw(&["rev-parse", "HEAD"]).trim_end().to_owned();
        project.raw(&["rm", "-q", "--cached", ".lfsconfig"]);
        refused(&project, &project.root);

        // An older version is not brought back.
        project.raw(&["commit", "-q", "-m", "Senza"]);
        let restored = project.open().restore(&old, "Torna", "-", None);
        assert_eq!((restored, project.read(".lfsconfig")), (Err(Error::UnsafeSettings), None));

        // The settings that come with a zip.
        project.git(&["config", "remote.origin.lfsurl", "file:///example.invalid/x"]);
        refused(&project, &project.root);
    }

    #[test]
    fn refuses_settings_that_git_lfs_would_read_as_more_settings() {
        for entry in ["user.a=b\nx", "user.name\nx\ny=z"] {
            assert_eq!(defused(&listing(&[("local", entry)])), None, "{entry}");
            assert_eq!(defused(&listing(&[("worktree", entry)])), None, "{entry}");
            assert!(defused(&listing(&[("global", entry)])).is_some(), "{entry}");
        }
    }

    #[test]
    fn rewrites_addresses_only_towards_servers() {
        let entry = |key: &str, value: &str| defused(&listing(&[("local", &format!("{key}\n{value}"))]));
        for name in ["insteadof", "pushinsteadof"] {
            for good in ["https://example.invalid/", "ssh://git@example.invalid/", "git@example.invalid:"] {
                assert!(entry(&format!("url.{good}.{name}"), "x:").is_some(), "{good}");
            }
            for bad in ["//example.invalid/x/", "file:///example.invalid/", "../x/", "C:/x/", "x:"] {
                assert_eq!(entry(&format!("url.{bad}.{name}"), "x:"), None, "{bad}");
            }
        }
        for bad in ["//example.invalid/x", r"\\example.invalid\x", "file://example.invalid/x"] {
            assert_eq!(entry("lfs.storage", bad), None, "{bad}");
        }
        assert!(entry("lfs.storage", "../x").is_some());
    }

    fn skips_downloads(project: &Project) -> bool {
        let repository = project.open();
        let command = repository.command(&[]);
        command.get_envs().any(|(key, value)| key == "GIT_LFS_SKIP_SMUDGE" && value == Some("1".as_ref()))
    }

    #[test]
    fn refuses_a_folder_that_names_a_network_folder() {
        for key in ["remote.origin.url", "remote.origin.pushurl", "branch.main.remote", "core.worktree"] {
            for value in ["//example.invalid/x", r"\\example.invalid\x", "file://example.invalid/x"] {
                let project = Project::started();
                assert!(!skips_downloads(&project));
                project.raw(&["config", key, value]);
                if key == "core.worktree" {
                    assert_eq!(project.versions.open(&project.root).err(), Some(Error::UnsafeSettings), "{key}={value}");
                } else {
                    // History and saving go on, only the synchronisation is refused.
                    assert!(skips_downloads(&project), "{key}={value}");
                    let synced = project.versions.open(&project.root).unwrap().sync("x", "y", None, None);
                    assert!(matches!(synced, Err(Error::OnlyServers | Error::NoShared)), "{key}={value} {synced:?}");
                }
                let entry = listing(&[("local", &format!("{key}\n{value}"))]);
                assert_eq!(names_network_remote(&entry), key != "core.worktree");
            }
        }
        for file in [
            "[include] path = x",
            "[includeIf \"gitdir:x\"]\n",
            "[a]\nb = \"\"//example.invalid/x\n",
            "[a]\nb = /\\\n/example.invalid/x\n",
            "[a]\nb = \\\\\\\\example.invalid\\\\x\n",
            "[url \"//example.invalid/x\"]\n",
        ] {
            assert!(config_refused(file, false), "{file:?}");
        }
        assert!(!config_refused("# //x\n[core]\n\tbare = false ; //x\n\tsymlinks\n[a \"b]\"]\nc = https://example.invalid//x\n", false));
        let project = Project::new();
        project.write(".git", "gitdir: //example.invalid/x\n");
        let outer = Project::started();
        outer.raw(&["config", "a.b", "//example.invalid/x"]);
        outer.write("capitoli/.git/HEAD", "x");
        assert_eq!(outer.versions.open(&outer.root.join("capitoli")).err(), Some(Error::UnsafeSettings));
        assert_eq!(project.versions.open(&project.root).err(), Some(Error::UnsafeSettings));
    }

    #[test]
    fn refuses_a_file_of_large_file_settings_that_says_too_much() {
        for bad in [
            "[lfs\n",
            "[remote \"origin\"]\nurl = https://example.invalid/a\n",
            "[remote \"origin\"]\npushurl = https://example.invalid/a\n",
            "[lfs]\ngitprotocol = file\n",
        ] {
            let project = Project::started();
            project.write(".lfsconfig", bad);
            assert_eq!(project.versions.open(&project.root).err(), Some(Error::UnsafeSettings), "{bad}");
        }
        let project = Project::started();
        for good in ["", "[lfs]\ngitprotocol = ssh\n[remote \"origin\"]\nlfsurl = https://example.invalid/a\n"] {
            project.write(".lfsconfig", good);
            project.open();
        }
    }

    #[test]
    fn refuses_a_file_of_large_file_settings_written_differently_from_its_version() {
        for attribute in ["filter=x", "working-tree-encoding=UTF-16", "filter=", "ident"] {
            let project = Project::started();
            project.write(".lfsconfig", "[lfs]\nurl = https://example.invalid/a\n");
            project.save("Server");
            project.write(".gitattributes", &format!(".lfsconfig {attribute}\n"));
            assert_eq!(project.versions.open(&project.root).err(), Some(Error::UnsafeSettings), "{attribute}");

            // Also when only a version to go back to says so.
            project.raw(&["add", ".gitattributes"]);
            project.raw(&["commit", "-q", "-m", "Attributo"]);
            let marked = project.raw(&["rev-parse", "HEAD"]).trim_end().to_owned();
            project.raw(&["rm", "-q", ".gitattributes"]);
            project.raw(&["commit", "-q", "-m", "Senza"]);
            assert_eq!(project.open().restore(&marked, "Torna", "-", None), Err(Error::UnsafeSettings), "{attribute}");
        }
    }

    #[test]
    fn a_corrected_file_of_large_file_settings_can_be_saved() {
        let project = Project::started();
        let first = project.id("Inizio");
        project.write(".lfsconfig", "[lfs]\nurl = file:///example.invalid/x\n");
        project.raw(&["add", ".lfsconfig"]);
        project.raw(&["commit", "-q", "-m", "Indirizzo"]);
        project.write(".lfsconfig", "[lfs]\nurl = https://example.invalid/a\n");
        assert!(project.open().restore(&first, "Torna", "Corretto", None).unwrap().is_empty());
        assert_eq!(project.messages()[..2], ["Torna", "Corretto"]);
    }

    #[test]
    fn does_not_go_back_over_a_refused_last_version() {
        let project = Project::started();
        let first = project.id("Inizio");
        project.write(".lfsconfig", "[lfs]\nurl = file:///example.invalid/x\n");
        project.raw(&["add", ".lfsconfig"]);
        project.raw(&["commit", "-q", "-m", "Indirizzo"]);
        // The folder is right, the last version is not, and no new one would correct it.
        project.raw(&["update-index", "--skip-worktree", ".lfsconfig"]);
        project.write(".lfsconfig", "[lfs]\nurl = https://example.invalid/a\n");
        let before = project.raw(&["rev-parse", "HEAD"]);
        assert_eq!(project.open().restore(&first, "Torna", "-", None), Err(Error::UnsafeSettings));
        assert_eq!(project.raw(&["rev-parse", "HEAD"]), before);
    }

    #[test]
    fn does_not_write_an_older_file_of_large_file_settings_under_an_attribute_of_now() {
        let project = Project::started();
        project.write(".lfsconfig", "[lfs]\nurl = https://example.invalid/a\n");
        project.save("Server");
        let server = project.id("Server");
        fs::remove_file(project.root.join(".lfsconfig")).unwrap();
        project.write(".gitattributes", ".lfsconfig working-tree-encoding=UTF-16\n");
        project.save("Attributo");
        assert_eq!(project.open().restore(&server, "Torna", "-", None), Err(Error::UnsafeSettings));
        assert_eq!(project.read(".lfsconfig"), None);
    }

    #[test]
    fn checks_the_protocol_of_large_files_also_in_the_folder_settings() {
        assert_eq!(defused(&listing(&[("local", "lfs.gitprotocol\nfile")])), None);
        assert!(defused(&listing(&[("local", "lfs.gitprotocol\nssh")])).is_some());
    }

    #[test]
    fn sees_a_remote_named_as_a_network_folder() {
        let entry = listing(&[("local", "remote.//example.invalid/x.fetch\nx")]);
        assert!(names_network_remote(&entry));
        assert!(!lfsconfig_safe("remote.//example.invalid/x.lfsurl=https://example.invalid/a\n"));
    }

    #[test]
    fn sees_the_other_way_to_write_a_network_path() {
        assert!(network_path(r"\??\UNC\example.invalid\x"));
    }

    #[test]
    fn accepts_a_value_that_ends_with_a_newline() {
        assert!(defused(&listing(&[("local", "branch.main.description\nBozza\n")])).is_some());
    }

    #[test]
    fn leaves_alone_the_paths_that_git_refuses() {
        assert!(stays_inside("capitoli/è.tex") && stays_inside(".gitignore"));
        for path in ["../x", "/x", "//example.invalid/x"] {
            assert!(!stays_inside(path), "{path}");
        }
        #[cfg(windows)]
        assert!(!stays_inside("C:x"));
    }

    #[test]
    fn refuses_a_history_that_git_does_not_recognise() {
        let project = Project::new();
        project.write(".git/x", "x");
        assert_eq!(project.versions.open(&project.root).err(), Some(Error::UnsafeSettings));
        assert_eq!(fs::read_dir(project.root.join(".git")).unwrap().count(), 1);
        assert!(project.read(".gitignore").is_none());
    }

    #[test]
    fn refuses_a_work_tree_elsewhere() {
        let project = Project::started();
        let own = plain(&project.root).to_string_lossy().into_owned();
        project.git(&["config", "core.worktree", &own]);
        assert!(project.clean() && project.inner("capitoli").clean());
        let other = TempDir::new().unwrap();
        let other = plain(&other.path().canonicalize().unwrap()).to_string_lossy().into_owned();
        fs::create_dir_all(&other).unwrap();
        project.git(&["config", "core.worktree", &other]);
        assert_eq!(project.versions.open(&project.root).err(), Some(Error::UnsafeSettings));
        fs::remove_dir(&other).unwrap();
    }

    /// Nothing may look inside a nested project: its settings are not checked. A broken index there
    /// makes Git fail as soon as it does.
    #[test]
    fn never_looks_inside_a_nested_project() {
        for moved in [false, true] {
            let outer = Project::started();
            fs::create_dir(outer.root.join("altro")).unwrap();
            outer.git(&["init", "-q", "-b", "main", "altro"]);
            let nested = outer.inner("altro");
            nested.write("a.tex", "a\n");
            nested.save("Dentro");
            let recorded = nested.git(&["rev-parse", "HEAD"]);
            if moved {
                nested.write("a.tex", "b\n");
                nested.save("Ancora");
            }
            outer.git(&["update-index", "--add", "--cacheinfo", &format!("160000,{},altro", recorded.trim())]);
            outer.git(&["commit", "-q", "-m", "Altro"]);
            let shared = outer.outside("condiviso.git");
            outer.git(&["init", "-q", "--bare", "-b", "main", &shared]);
            outer.git(&["remote", "add", "origin", &shared]);
            fs::write(outer.root.join("altro/.git/index"), "x").unwrap();

            assert_eq!(outer.clean(), !moved);
            outer.write("main.tex", "Nuovo.\n");
            outer.save("Fuori");
            assert!(outer.clean());
            let first = outer.id("Inizio");
            assert_eq!(outer.open().changes(&first, true).unwrap().len(), 2);
            let synced = outer.open().sync("Modifiche", "Riuniti", None, None).unwrap();
            assert_eq!((synced.sent, synced.problem), (true, None));
            assert!(outer.open().restore(&first, "Torna", "-", None).unwrap().is_empty());
        }
    }

    #[test]
    fn a_refused_restore_leaves_the_text_as_it_was() {
        let project = Project::started();
        project.write("main.tex", "Seconda\n");
        project.write("nuovo.tex", "Nuovo\n");
        project.save("Seconda");
        project.hook("pre-commit", "exit 1");
        let first = project.id("Inizio");
        assert_eq!(project.open().restore(&first, "Torna", "-", None), Err(Error::GitRefused));
        assert_eq!(project.read("main.tex").unwrap(), "Seconda\n");
        assert_eq!(project.read("nuovo.tex").unwrap(), "Nuovo\n");
        assert!(project.clean());
        assert_eq!(project.messages(), ["Seconda", "Inizio"]);
    }

    #[cfg(windows)]
    #[test]
    fn a_file_open_elsewhere_leaves_the_text_as_it_was() {
        use std::os::windows::fs::OpenOptionsExt;
        let project = Project::new();
        project.write("a.tex", "a vecchio\n");
        project.write("solo-prima.tex", "solo prima\n");
        project.write("z.tex", "z vecchio\n");
        project.save("Inizio");
        fs::remove_file(project.root.join("solo-prima.tex")).unwrap();
        for path in ["a.tex", "main.tex", "z.tex"] {
            project.write(path, "seconda\n");
        }
        project.save("Seconda");
        let first = project.id("Inizio");
        const READ_AND_WRITE_ONLY: u32 = 3;
        let open = OpenOptions::new().read(true).share_mode(READ_AND_WRITE_ONLY).open(project.root.join("main.tex"));
        assert_eq!(project.open().restore(&first, "Torna", "-", None), Err(Error::GitLocked));
        drop(open);
        for path in ["a.tex", "main.tex", "z.tex"] {
            assert_eq!(project.read(path).unwrap(), "seconda\n");
        }
        assert_eq!(project.read("solo-prima.tex"), None);
        assert!(project.clean());
        assert_eq!(project.messages(), ["Seconda", "Inizio"]);
    }

    #[test]
    fn never_overwrites_an_ignored_file() {
        let project = Project::new();
        project.write("dati.csv", "vecchi\n");
        project.save("Inizio");
        project.git(&["rm", "-q", "--cached", "dati.csv"]);
        project.write(".gitignore", "dati.csv\n");
        project.write("dati.csv", "nuovi, in nessuna versione\n");
        let first = project.id("Inizio");
        assert_eq!(project.open().restore(&first, "Torna", "-", None).unwrap(), ["dati.csv"]);
        project.save("Dati fuori");
        assert_eq!(project.open().restore(&first, "Torna", "-", None).unwrap(), ["dati.csv"]);
        assert_eq!(project.read("dati.csv").unwrap(), "nuovi, in nessuna versione\n");
        assert_eq!(project.messages(), ["Dati fuori", "Inizio"]);
        assert!(project.clean() && !project.git(&["ls-files"]).contains("dati.csv"));
    }

    #[test]
    fn never_replaces_an_ignored_file_with_a_folder() {
        let project = Project::new();
        project.write("dati/a.csv", "a\n");
        project.save("Inizio");
        fs::remove_dir_all(project.root.join("dati")).unwrap();
        project.write(".gitignore", "dati\n");
        project.write("dati", "in nessuna versione\n");
        project.save("Un file solo");
        let first = project.id("Inizio");
        assert_eq!(project.open().restore(&first, "Torna", "-", None).unwrap(), ["dati"]);
        assert_eq!(project.read("dati").unwrap(), "in nessuna versione\n");
    }

    #[test]
    fn stops_when_another_program_left_a_merge_halfway() {
        let project = Project::started();
        project.git(&["checkout", "-q", "-b", "altra"]);
        project.write("main.tex", "Loro\n");
        project.save("Loro");
        project.git(&["checkout", "-q", "main"]);
        project.write("main.tex", "Mio\n");
        project.save("Mio");
        assert!(!project.open().succeeds(&["merge", "-q", "altra"]).unwrap());
        assert!(matches!(project.open().status(), Err(Error::GitBusy)));
        assert_eq!(project.open().save("x", None), Err(Error::GitBusy));
        let first = project.id("Inizio");
        assert_eq!(project.open().restore(&first, "x", "-", None), Err(Error::GitBusy));

        project.git(&["merge", "--abort"]);
        project.git(&["merge", "-q", "-X", "theirs", "-m", "Insieme", "altra"]);
        let joined = project.id("Insieme");
        let changes = project.open().changes(&joined, false).unwrap();
        assert_eq!(changes, [Change { path: "main.tex".into(), old: None, kind: Kind::Modified }]);
        let pieces = project.open().compare(&joined, false, &changes[0]).unwrap().pieces;
        assert_eq!(pieces[..2], [Piece::Removed("Mio".into()), Piece::Added("Loro".into())]);
        project.git(&["checkout", "-q", "--detach"]);
        project.write("main.tex", "Staccato\n");
        assert_eq!(project.open().save("x", None), Err(Error::GitBusy));
    }

    #[test]
    fn stays_inside_a_folder_of_a_larger_repository() {
        let outer = Project::started();
        outer.write("fuori.tex", "Fuori, preparato da altri\n");
        outer.git(&["add", "fuori.tex"]);
        let inner = Project {
            _temp: TempDir::new().unwrap(),
            root: outer.root.join("capitoli"),
            versions: Versions::default(),
        };
        inner.write("metodo.tex", "Cambiato\n");
        inner.save("Solo capitoli");
        inner.write("nuovo.tex", "Nuovo\n");
        fs::remove_file(inner.root.join("metodo.tex")).unwrap();
        inner.save("Uno nuovo, uno tolto");
        assert_eq!(inner.git(&["ls-files"]), "nuovo.tex\n");
        assert_eq!(inner.messages(), ["Uno nuovo, uno tolto", "Solo capitoli", "Inizio"]);
        let (first, last) = (inner.id("Inizio"), inner.id("Solo capitoli"));
        let changes = inner.open().changes(&last, false).unwrap();
        assert_eq!(changes, [Change { path: "metodo.tex".into(), old: None, kind: Kind::Modified }]);

        outer.write("main.tex", "Fuori non salvato\n");
        inner.open().restore(&first, "Torna", "-", None).unwrap();
        assert_eq!(inner.read("metodo.tex").unwrap(), "Perché il metodo è così.\n");
        assert_eq!(inner.read("nuovo.tex"), None);
        assert_eq!(outer.read("main.tex").unwrap(), "Fuori non salvato\n");
        let status = outer.git(&["status", "--porcelain"]);
        assert_eq!(status, "A  fuori.tex\n M main.tex\n");
    }

    #[test]
    fn leaves_out_folders_with_their_own_history() {
        let project = Project::new();
        project.write("altro/a.tex", "a\n");
        project.open().run(&["init", "-q", "altro"]).unwrap();
        let status = project.open().status().unwrap();
        assert_eq!((status.changes.len(), status.separate), (2, vec!["altro/".to_owned()]));
        project.save("Inizio");
        project.write("main.tex", "Seconda\n");
        let status = project.open().status().unwrap();
        assert_eq!((status.changes.len(), status.separate), (1, vec!["altro/".to_owned()]));
        project.save("Seconda");
        assert!(!project.git(&["ls-files"]).contains("altro"));
    }

    #[test]
    fn a_name_cannot_split_the_fields_of_a_version() {
        let project = Project::started();
        project.write("main.tex", "Due\n");
        project.raw(&["add", "main.tex"]);
        project.raw(&["-c", "user.name=A\u{1f}b", "commit", "-q", "--allow-empty-message", "-m", ""]);
        let list = project.open().list(0).unwrap();
        assert_eq!((list[0].author.as_str(), list[0].message.as_str()), ("A\u{1f}b", ""));
        assert_eq!(list[1].message, "Inizio");
    }

    #[test]
    fn received_attributes_hide_nothing() {
        let project = Project::started();
        project.write(".gitattributes", "*.tex -diff eol=crlf\n");
        project.save("Attributi");
        let first = project.id("Inizio");
        project.write("main.tex", "Uno tre.\r\n");
        let change = Change { path: "main.tex".into(), old: None, kind: Kind::Modified };
        let shown = project.open().compare(&first, true, &change).unwrap();
        assert!(!shown.binary && shown.pieces.contains(&Piece::Removed(" due".into())), "{shown:?}");

        project.write(".git/info/attributes", "*.tex -diff\n");
        assert_eq!(project.versions.open(&project.root).err(), Some(Error::UnsafeSettings));
        assert!(plain_attributes("*.pdf filter=lfs diff=lfs merge=lfs -text\n# x -diff\ndiff.tex text\n", &[]));
        assert_eq!(defused(&listing(&[("local", "merge.default\nunion")])), None);
    }

    #[test]
    fn large_files_go_only_to_the_host_of_origin() {
        let project = Project::started();
        project.git(&["remote", "add", "origin", "git@example.invalid:a/b.git"]);
        project.write(".lfsconfig", "[lfs]\nurl = https://u@Example.invalid:443/a\n");
        assert!(!skips_downloads(&project));
        let others = ["https://other.invalid/a", "https://example.invalid@other.invalid/a", "http://example.invalid/a"];
        for other in others {
            project.write(".lfsconfig", &format!("[lfs]\nurl = {other}\n"));
            assert!(skips_downloads(&project), "{other}");
            assert_eq!(project.open().sync("x", "y", None, None), Err(Error::UnsafeSettings), "{other}");
        }
        project.save("Ancora qui");
        // The same, said in the settings of the folder.
        fs::remove_file(project.root.join(".lfsconfig")).unwrap();
        project.git(&["config", "lfs.url", "https://other.invalid/a"]);
        assert!(skips_downloads(&project));
    }

    #[test]
    fn refuses_links_grafts_and_network_worktrees_under_git() {
        let refused = |project: &Project| project.versions.open(&project.root).err() == Some(Error::UnsafeSettings);
        let project = Project::started();
        let deep = project.root.join(".git/refs/heads/deep");
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_dir(project.root.join("capitoli"), &deep).is_ok();
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(project.root.join("capitoli"), &deep).is_ok();
        // Windows allows links only to some users.
        assert!(!linked || refused(&project));
        for (path, content) in [("info/grafts", ""), ("worktrees/x/gitdir", "//example.invalid/x/.git\n")] {
            let project = Project::started();
            project.write(&format!(".git/{path}"), content);
            assert!(refused(&project), "{path}");
        }
    }

    #[test]
    fn stops_at_the_first_history_git_recognises() {
        let project = Project::started();
        let inner = project.inner("dentro");
        fs::create_dir_all(project.root.join("dentro/.git/objects")).unwrap();
        fs::write(project.root.join(".git/info/grafts"), "").unwrap();
        // Without `HEAD` and `refs` Git goes on to the folder above, and so does the check.
        assert_eq!(project.versions.open(&inner.root).err(), Some(Error::UnsafeSettings));
        fs::create_dir(inner.root.join(".git/refs")).unwrap();
        fs::write(inner.root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        assert!(project.versions.open(&inner.root).is_ok());
    }

    #[test]
    fn goes_on_past_a_head_git_might_not_accept() {
        let id = "a".repeat(40);
        for (head, stops) in [
            ("ref:\u{a0}refs/heads/main\n".to_owned(), false),
            (format!("ref:{}refs/heads/main\n", " ".repeat(300)), false),
            (format!("{id} \n"), false),
            (format!("{id}\r\n"), true),
        ] {
            let project = Project::started();
            let inner = project.inner("dentro");
            for folder in ["objects", "refs"] {
                fs::create_dir_all(inner.root.join(".git").join(folder)).unwrap();
            }
            fs::write(inner.root.join(".git/HEAD"), &head).unwrap();
            fs::write(project.root.join(".git/info/grafts"), "").unwrap();
            // Past it, the grafts of the folder above are found.
            assert_eq!(refuse_network_names(&inner.root).is_ok(), stops, "{head:?}");
        }
    }

    #[test]
    fn refuses_a_pointer_git_could_read_differently() {
        let project = Project::started();
        let inner = project.inner("dentro");
        fs::create_dir_all(&inner.root).unwrap();
        for (named, good) in [
            ("gitdir: ../.git\n", true),
            ("gitdir:  ../.git\n", false),
            ("gitdir:../.git\n", false),
            ("gitdir: ../.git \n", false),
            ("gitdir: ../manca\n", false),
        ] {
            fs::write(inner.root.join(".git"), named).unwrap();
            assert_eq!(refuse_network_names(&inner.root).is_ok(), good, "{named:?}");
        }
        for (named, good) in [(".\n", true), (" .\n", false), ("manca\n", false)] {
            project.write(".git/commondir", named);
            assert_eq!(refuse_network_names(&project.root).is_ok(), good, "{named:?}");
        }
    }

    #[test]
    fn refuses_a_pointer_through_a_link() {
        let project = Project::started();
        let inner = project.inner("dentro");
        fs::create_dir_all(&inner.root).unwrap();
        let (link, target) = (inner.root.join("via"), project.root.join("capitoli"));
        fs::create_dir_all(&target).unwrap();
        // A junction needs no permission, a link does.
        #[cfg(windows)]
        {
            let mut mklink = std::process::Command::new("cmd");
            mklink.args(["/C", "mklink", "/J"]).arg(plain(&link)).arg(plain(&target));
            assert!(mklink.output().unwrap().status.success());
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &link).unwrap();
        for named in ["gitdir: via\n", "gitdir: via/../../.git\n"] {
            fs::write(inner.root.join(".git"), named).unwrap();
            assert!(refuse_network_names(&inner.root).is_err(), "{named:?}");
        }
    }

    #[test]
    fn refuses_a_folder_git_could_take_for_a_history() {
        let project = Project::started();
        let inner = project.inner("dentro");
        fs::create_dir_all(inner.root.join("altro")).unwrap();
        // The folder itself, then one above it, then one with a `.git` Git does not recognise.
        for (folder, dot) in [("", false), ("altro", false), ("altro", true)] {
            let open = inner.root.join(folder);
            if dot {
                fs::create_dir(inner.root.join(".git")).unwrap();
            }
            fs::write(inner.root.join("HEAD"), "ref: refs/heads/main\n").unwrap();
            fs::write(inner.root.join("commondir"), "../.git\n").unwrap();
            assert!(refuse_network_names(&open).is_err(), "{folder} {dot}");
            fs::remove_file(inner.root.join("commondir")).unwrap();
            assert!(refuse_network_names(&open).is_ok(), "{folder} {dot}");
        }
    }

    #[test]
    fn checks_every_history_inside_the_folder() {
        for (path, content) in [
            ("a/b/.git", "gitdir: //example.invalid/x\n"),
            ("a/b/.git/config", "[a]\n\tb = //example.invalid/x\n"),
            ("a/b/.git/config", "[remote \"o\"]\n\turl = //example.invalid/x\n\tpromisor = true\n"),
            ("a/b/.git/commondir", "//example.invalid/x\n"),
        ] {
            let project = Project::started();
            project.write(path, content);
            // Not through `open`: Git must not run if the check is ever lost.
            assert_eq!(check_nested(&project.root), Err(Error::UnsafeSettings), "{path}");
        }
        // Also beside the folder that is open, which Git sees as part of the same history.
        let project = Project::started();
        let inner = project.inner("dentro");
        fs::create_dir_all(&inner.root).unwrap();
        assert!(project.versions.open(&inner.root).is_ok());
        project.write("accanto/.git", "gitdir: manca\n");
        assert_eq!(project.versions.open(&inner.root).err(), Some(Error::UnsafeSettings));
    }

    #[test]
    fn refuses_a_partial_clone_of_a_network_folder() {
        for key in ["remote.origin.promisor", "remote.origin.partialclonefilter", "extensions.partialclone"] {
            let project = Project::started();
            project.raw(&["config", "remote.origin.url", "//example.invalid/x"]);
            project.raw(&["config", key, "origin"]);
            assert_eq!(project.versions.open(&project.root).err(), Some(Error::UnsafeSettings), "{key}");
        }
    }

    #[test]
    fn refuses_remotes_written_in_files() {
        for path in ["remotes/origin", "remotes/.DS_Store", "branches/a/b"] {
            let project = Project::started();
            fs::create_dir_all(project.root.join(".git/remotes/vuota")).unwrap();
            fs::create_dir_all(project.root.join(".git/branches")).unwrap();
            project.open();
            project.write(&format!(".git/{path}"), "x");
            assert_eq!(project.versions.open(&project.root).err(), Some(Error::UnsafeSettings), "{path}");
        }
    }

    #[test]
    fn keeps_large_files_from_a_place_not_known_to_be_the_same() {
        for (remote, skips) in [
            (None, true),
            (Some("file:///x"), true),
            (Some("server:articolo"), true),
            (Some("https://example.invalid/a.git"), false),
        ] {
            let project = Project::started();
            if let Some(remote) = remote {
                project.git(&["remote", "add", "origin", remote]);
            }
            project.git(&["config", "lfs.url", "https://example.invalid/a"]);
            assert_eq!(skips_downloads(&project), skips, "{remote:?}");
        }
    }

    #[test]
    fn proposes_half_an_identity_without_signing_with_it() {
        for (key, name, email) in [("user.name", "Anna", ""), ("user.email", "", "anna@example.org")] {
            let project = Project::started();
            project.raw(&["config", "--unset", "user.name"]);
            project.raw(&["config", "--unset", "user.email"]);
            project.raw(&["config", key, if name.is_empty() { email } else { name }]);
            project.write("main.tex", "Due.\n");
            let proposed = project.open().proposed_author().unwrap().unwrap();
            assert_eq!((proposed.name.as_str(), proposed.email.as_str()), (name, email));
            assert_eq!(project.open().save("x", None), Err(Error::NoAuthor));
        }
    }

    #[test]
    fn allows_a_diff_name_that_starts_nothing() {
        let project = Project::started();
        project.write(".git/info/attributes", "*.tex diff=tex\n");
        project.open();
        project.git(&["config", "diff.tex.textconv", "x"]);
        assert_eq!(project.versions.open(&project.root).err(), Some(Error::UnsafeSettings));
    }

    #[test]
    fn reads_the_version_of_git() {
        assert_eq!(git_version("git version 2.45.1.windows.1\n"), Some((2, 45)));
        assert_eq!(git_version("git version 2.39.5 (Apple Git-154)\n"), Some((2, 39)));
        assert_eq!(git_version("other"), None);
    }

    #[test]
    fn asks_again_who_is_writing_in_a_copied_folder() {
        let project = Project::started();
        let app = TempDir::new().unwrap();
        let author = Author { name: "Anna Rossi".into(), email: "anna@example.org".into() };
        let copy = Versions::default();
        copy.remember_in(app.path());
        project.write("main.tex", "Due.\n");
        assert_eq!(copy.open(&project.root).unwrap().save("x", None), Err(Error::NoAuthor));
        let proposed = copy.open(&project.root).unwrap().proposed_author().unwrap().unwrap();
        assert!(!proposed.name.is_empty() && proposed.email.contains('@'));
        copy.open(&project.root).unwrap().save("x", Some(author)).unwrap();
        let later = Versions::default();
        later.remember_in(app.path());
        assert!(later.open(&project.root).unwrap().author_name(None).is_ok());
    }

    #[test]
    fn compares_word_by_word() {
        for autocrlf in ["true", "false"] {
            let project = Project::started();
            project.git(&["config", "core.autocrlf", autocrlf]);
            project.write("capitoli/metodo.tex", "Perché il \\textbf{lavoro} è così.\r\n");
            let first = project.id("Inizio");
            let changes = project.open().changes(&first, true).unwrap();
            assert_eq!(changes.len(), 1, "{changes:?}");
            let now = project.open().compare(&first, true, &changes[0]).unwrap();
            let shown = |wanted: fn(&Piece) -> Option<&String>| -> String {
                now.pieces.iter().filter_map(wanted).map(|s| s.trim()).collect::<Vec<_>>().join("|")
            };
            assert_eq!(shown(|p| if let Piece::Removed(t) = p { Some(t) } else { None }), "metodo", "{now:?}");
            assert_eq!(shown(|p| if let Piece::Added(t) = p { Some(t) } else { None }), "\\textbf{lavoro}", "{now:?}");
        }
    }

    #[test]
    fn keeps_the_space_of_a_removed_word() {
        let project = Project::started();
        project.write("main.tex", "Uno tre.\n");
        let first = project.id("Inizio");
        let change = Change { path: "main.tex".into(), old: None, kind: Kind::Modified };
        let same = |text: &str| Piece::Same(text.into());
        let pieces = project.open().compare(&first, true, &change).unwrap().pieces;
        assert_eq!(pieces, [same("Uno"), Piece::Removed(" due".into()), same(" tre.\n")]);
    }

    #[test]
    fn shows_what_each_version_changed() {
        let project = Project::started();
        let first = project.id("Inizio");
        assert_eq!(project.open().changes(&first, false).unwrap().len(), 3);
        fs::rename(project.root.join("main.tex"), project.root.join("articolo.tex")).unwrap();
        fs::write(project.root.join("figura.png"), [0u8, 1, 2, 0]).unwrap();
        project.save("Rinominato");
        let id = project.id("Rinominato");
        let changes = project.open().changes(&id, false).unwrap();
        let renamed = Change { path: "articolo.tex".into(), old: Some("main.tex".into()), kind: Kind::Renamed };
        assert!(changes.contains(&renamed), "{changes:?}");
        let figure = changes.iter().find(|c| c.path == "figura.png").unwrap();
        assert!(project.open().compare(&id, false, figure).unwrap().binary);

        project.write("mai-salvato.tex", "x\n");
        let now = project.open().changes(&id, true).unwrap();
        assert_eq!(now, [Change { path: "mai-salvato.tex".into(), old: None, kind: Kind::Added }]);
        let shown = project.open().compare(&id, true, &now[0]).unwrap();
        assert_eq!(shown.pieces, [Piece::Added("x\n".into())]);
        for id in ["--output=x", "HEAD", ""] {
            assert!(project.open().changes(id, false).is_err());
        }
    }
}

//! Brings a shared project to this computer, from the address a collaborator sent.
//! The project appears in its place only when it is complete.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::Duration;

use serde::Serialize;
use tempfile::Builder;

use super::sync::{readable, unreachable};
use super::{IGNORE_DIRTY, Repository, Versions, refusal, text};
use crate::accounts::Accounts;
use crate::files::{allowed, check_name, free};
use crate::project::Error;
use crate::tools::plain;

pub(super) const PROTOCOLS: [&str; 3] = ["https", "http", "ssh"];
const MOMENT: Duration = Duration::from_millis(100);

/// What to show before the download.
#[derive(Debug, PartialEq, Serialize)]
pub struct Proposal {
    /// For the new folder.
    name: String,
    /// Where the project is, without the name and the password the address may contain.
    place: String,
}

pub fn proposal(address: &str) -> Result<Proposal, Error> {
    let place = readable(&clean(address).ok_or(Error::BadAddress)?);
    let last = place.split(['/', ':']).rfind(|part| !part.is_empty()).unwrap_or_default();
    let name = allowed(last).trim_start_matches(['.', '-']).trim_end_matches('.').to_owned();
    Ok(Proposal { name, place })
}

/// The address Git needs, from what people copy: a command, a page of the browser, a server without
/// its protocol. Nothing that Git could read as an option, a program or a folder of this computer.
// shortcut: no IPv6 addresses nor accents in the name of the server, add them when someone has one.
pub fn clean(address: &str) -> Option<String> {
    let address = address.trim();
    let address = address.strip_prefix("git clone ").unwrap_or(address).trim_start();
    if address.contains(|c: char| c.is_control() || c.is_whitespace() || c == '\\') {
        return None;
    }
    let address = address.split(['?', '#']).next()?.trim_end_matches('/');
    let simple = |name: &str| {
        name.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
    };

    // The short form of SSH, `git@host:folder/project.git`.
    if !address.contains("://")
        && let Some((login, path)) = address.split_once(':')
        && let Some((user, host)) = login.split_once('@')
    {
        let good = simple(user) && simple(host) && !path.is_empty() && !path.starts_with(['-', ':']);
        return good.then(|| address.to_owned());
    }

    let (scheme, rest) = address.split_once("://").unwrap_or(("", address));
    let (login, path) = rest.split_once('/')?;
    let (user, server) = login.rsplit_once('@').map_or((None, login), |(user, server)| (Some(user), server));
    let server = server.to_ascii_lowercase();
    let (host, port) = server.split_once(':').map_or((&*server, None), |(host, port)| (host, Some(port)));
    if !simple(host) || port.is_some_and(|port| port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    let scheme = match scheme.to_ascii_lowercase() {
        // Without a point nor a port it looks like a folder.
        none if none.is_empty() => (user.is_none() && (host.contains('.') || port.is_some())).then(|| "https".into())?,
        scheme => PROTOCOLS.contains(&&*scheme).then_some(scheme)?,
    };
    let user = match user {
        Some(user) if scheme == "ssh" => simple(user).then(|| format!("{user}@"))?,
        // Git would write it in the project, password included. The credential manager asks again.
        _ => String::new(),
    };

    // GitLab puts its pages after `/-/`, GitHub after the owner and the project.
    // shortcut: pages of other sites are not recognised, add them when someone pastes one.
    let mut parts: Vec<_> = path.split('/').filter(|part| !part.is_empty()).take_while(|part| *part != "-").collect();
    let github = matches!(host, "github.com" | "www.github.com");
    if github {
        parts.truncate(2);
    }
    if parts.len() < if github { 2 } else { 1 } || parts.iter().any(|part| matches!(*part, "." | "..")) {
        return None;
    }
    let server = if github { server.trim_start_matches("www.") } else { &server };
    Some(format!("{scheme}://{user}{server}/{}", parts.join("/")))
}

/// One download at a time, apart from the versions of the open project.
#[derive(Default)]
pub struct Downloads {
    /// Free again only when nothing is left of an unfinished download.
    turn: Mutex<()>,
    git: Versions,
}

impl Downloads {
    pub fn new(accounts: Arc<Accounts>) -> Self {
        Self { turn: Mutex::default(), git: Versions::new(accounts) }
    }

    /// The address that `download` would contact, protocol included, without name and password of the web ones.
    pub fn address(address: &str) -> Result<String, Error> {
        clean(address).ok_or(Error::BadAddress)
    }

    /// Waits until the unfinished files are gone, but not forever: the app may be closing.
    pub fn stop(&self) {
        self.git.stop();
        for _ in 0..50 {
            if self.turn.try_lock().is_ok() {
                break;
            }
            sleep(MOMENT);
        }
    }

    /// Returns the new folder, `parent/name`. If anything goes wrong, there is no new folder.
    pub fn download(&self, parent: &Path, address: &str, name: &str) -> Result<PathBuf, Error> {
        let address = clean(address).ok_or(Error::BadAddress)?;
        let name = name.trim();
        check_name(name)?;
        let _turn = self.turn.lock().unwrap();
        self.git.network.start();
        let folder = parent.join(name);
        free(&folder)?;
        let temp = Builder::new().prefix(".postilla-").tempdir_in(parent)?;
        // One level down, because only its owner can read the temporary folder.
        let new = temp.path().join("new");
        let result = self.git.open(temp.path()).and_then(|git| git.download(&address, &new)).and_then(|()| {
            patiently(|| {
                // shortcut: a file created here in this very instant would be replaced, as in `files::rename`.
                free(&folder)?;
                Ok(fs::rename(&new, &folder)?)
            })
        });
        let _ = patiently(|| {
            #[cfg(windows)]
            unlock(temp.path());
            Ok(fs::remove_dir_all(temp.path())?)
        });
        result.map(|()| folder)
    }
}

/// On Windows a file stays busy for a moment after its program stops, or while the antivirus reads it.
fn patiently(mut action: impl FnMut() -> Result<(), Error>) -> Result<(), Error> {
    for _ in 0..20 {
        match action() {
            Err(Error::InUse | Error::Io) if cfg!(windows) => sleep(MOMENT),
            result => return result,
        }
    }
    action()
}

/// Git makes its files read-only. On some disks Windows does not delete them.
#[cfg(windows)]
#[allow(clippy::permissions_set_readonly_false)]
fn unlock(folder: &Path) {
    for item in fs::read_dir(folder).into_iter().flatten().flatten() {
        let (Ok(kind), Ok(data)) = (item.file_type(), item.metadata()) else { continue };
        if kind.is_dir() {
            unlock(&item.path());
        } else if kind.is_file() && data.permissions().readonly() {
            let mut permissions = data.permissions();
            permissions.set_readonly(false);
            let _ = fs::set_permissions(item.path(), permissions);
        }
    }
}

impl Repository<'_> {
    /// `new` is a folder that does not exist yet, inside the one this was opened for.
    fn download(mut self, address: &str, new: &Path) -> Result<(), Error> {
        let output = self.stoppable(address, &[
            // For an empty project, when the server does not say how its first line of work is called.
            &["-c", "init.defaultBranch=main", "clone", "-q", "--origin", "origin", "--no-recurse-submodules", "--no-checkout"][..],
            // Stays in the project: a file with a path too long for Windows would look deleted.
            &["-c", "core.longpaths=true", "--", address, &plain(new).to_string_lossy()],
        ])?;
        if !output.status.success() {
            return Err(missed(&output));
        }
        self.folder = plain(new);
        self.prefix = Some(String::new());

        // No file is written before this: the filters of git-lfs would already follow what arrived.
        if self.has_versions()? {
            self.check_lfs_of("HEAD")?;
            self.refuse_lfs_elsewhere()?;
            let output = self.write_files(address, "HEAD", &["checkout", "-q", "-f"])?;
            if !output.status.success() {
                return Err(unreachable(&output));
            }
        } else {
            let lines = text(&self.run(&["for-each-ref", "--format=%(refname:lstrip=2)", "refs/remotes"])?);
            let lines: Vec<_> = lines.lines().collect();
            // The server names a line of work that does not exist: without this the project would look empty.
            let line = match lines[..] {
                [] => return self.is_empty(address).map(|_| ()),
                [only] => only,
                _ => ["origin/main", "origin/master"].into_iter().find(|n| lines.contains(n)).ok_or(Error::NoCounterpart)?,
            };
            self.check_lfs_of(line)?;
            self.refuse_lfs_elsewhere()?;
            let output = self.write_files(address, line, &["switch", "-q", "--track", line])?;
            if !output.status.success() {
                return Err(unreachable(&output));
            }
        }

        // A missing file would look like one the user deleted, and the first exchange would delete it for all.
        let args = ["diff", "--quiet", "--no-ext-diff", "--no-textconv", "--ignore-cr-at-eol", IGNORE_DIRTY, "HEAD"];
        let output = self.tokenless(&args)?;
        if output.status.success() { Ok(()) } else { Err(refusal(&output)) }
    }

    /// Writes the files of `version`. The large ones arrive first: writing needs no token, and so has none.
    fn write_files(&self, address: &str, version: &str, args: &[&str]) -> Result<Output, Error> {
        // Without git-lfs or without access this fails: the writing then says whether anything is missing.
        if let Err(Error::Stopped) = self.stoppable(address, &[&["lfs", "fetch", "origin", version]]) {
            return Err(Error::Stopped);
        }
        self.tokenless(args)
    }

    fn tokenless(&self, args: &[&str]) -> Result<Output, Error> {
        let mut command = self.online(args)?;
        command.envs([("GCM_INTERACTIVE", "never"), ("GIT_ASKPASS", ""), ("SSH_ASKPASS", "")]);
        self.network.run(&mut command)
    }

    /// Whether there is nothing at all in the project at `address`.
    /// For Git a web page written on a single line is an empty project. Only a real server speaks in packets.
    pub(super) fn is_empty(&self, address: &str) -> Result<bool, Error> {
        let more = [("GIT_TRACE_PACKET", "1"), ("GIT_ALLOW_PROTOCOL", &PROTOCOLS.join(":"))];
        let output = self.reach(address, &["ls-remote", "-q", super::sync::UPLOAD_PACK, "--", address], &more)?;
        match text(&output.stderr).contains("packet:") {
            _ if !output.status.success() => Err(missed(&output)),
            false if address.starts_with("http") => Err(Error::NoAccess),
            _ => Ok(output.stdout.is_empty()),
        }
    }

    /// Can be stopped, and reaches only other computers.
    fn stoppable(&self, address: &str, args: &[&[&str]]) -> Result<Output, Error> {
        self.reach(address, &args.concat(), &[("GIT_ALLOW_PROTOCOL", &PROTOCOLS.join(":"))])
    }
}

/// Why the project at an address the user gave cannot be reached.
fn missed(output: &Output) -> Error {
    let message = text(&output.stderr);
    let has = |words: &[&str]| words.iter().any(|word| message.contains(word));
    match unreachable(output) {
        // A page that is not a project, or that sends to the one where you sign in.
        Error::GitRefused if has(&["is this a git repository?", "unable to update url base"]) => Error::NoAccess,
        // The line fell halfway.
        Error::GitRefused if has(&["RPC failed", "early EOF", "unexpected disconnect"]) => Error::Offline,
        error => error,
    }
}

#[cfg(test)]
mod tests {
    use super::super::server::{Server, Style};
    use super::super::sync::Synced;
    use super::super::tests::{Project, raw, script};
    use super::*;
    use std::thread;
    use tempfile::TempDir;

    /// Someone with an own folder for the shared projects, own settings and own credentials.
    struct User {
        temp: TempDir,
        parent: PathBuf,
        downloads: Downloads,
    }

    impl User {
        fn new(name: &str, password: &str) -> Self {
            let temp = TempDir::new().unwrap();
            let parent = temp.path().join("Università perché no");
            fs::create_dir(&parent).unwrap();
            let user = Self { temp, parent, downloads: Downloads::default() };
            user.set(&format!("[user]\nname = {name}\nemail = {name}@example.org\n[http]\nproxy = \"\"\n"));
            if !password.is_empty() {
                let helper = format!("!f() {{ echo username={name}; echo password={password}; }}; f");
                user.set(&format!("[credential]\nhelper = \"{helper}\"\n"));
            }
            user
        }

        fn set(&self, settings: &str) {
            let file = self.temp.path().join("gitconfig");
            let before = fs::read_to_string(&file).unwrap_or_default();
            fs::write(file, before + settings).unwrap();
        }

        fn download(&self, address: &str) -> Result<PathBuf, Error> {
            self.downloads.download(&self.parent, address, "Tesi è qui")
        }

        /// The names in the folder for the shared projects.
        fn names(&self) -> Vec<String> {
            fs::read_dir(&self.parent).unwrap().map(|i| i.unwrap().file_name().into_string().unwrap()).collect()
        }

        fn open(self, address: &str) -> Project {
            let folder = self.download(address).unwrap();
            assert_eq!(self.names(), ["Tesi è qui"]);
            let project = Project::at(self.temp, &folder);
            assert!(project.clean() && project.open().check_ready().is_ok());
            project
        }
    }

    fn anna() -> User {
        User::new("anna", "segreta")
    }

    fn marco() -> User {
        User::new("marco", "segreta")
    }

    fn sync(project: &Project) -> Synced {
        project.open().sync("Modifiche", "Riuniti", None, None).unwrap()
    }

    /// Fills an empty project of the server with the files of `Project::started`, and with these.
    fn fill(folder: &str, files: &[(&str, &str)]) {
        let project = Project::started();
        for (path, text) in files {
            project.write(path, text);
        }
        if !files.is_empty() {
            project.save("Altri file");
        }
        project.git(&["push", "-q", folder, "main"]);
    }

    fn started(style: Style, path: &str) -> Server {
        let server = Server::start(style);
        fill(&server.project(path, "main"), &[]);
        server
    }

    #[test]
    fn understands_the_addresses_people_copy() {
        for (address, expected) in [
            ("https://github.com/anna/articolo", "https://github.com/anna/articolo"),
            ("  https://github.com/anna/articolo.git\n", "https://github.com/anna/articolo.git"),
            ("git clone https://github.com/anna/articolo.git", "https://github.com/anna/articolo.git"),
            ("github.com/anna/articolo", "https://github.com/anna/articolo"),
            ("https://www.GitHub.com/anna/articolo/tree/main/capitoli?tab=readme#uno", "https://github.com/anna/articolo"),
            ("https://github.com/anna/articolo/blob/main/main.tex", "https://github.com/anna/articolo"),
            ("https://gitlab.com/gruppo/sotto/articolo/-/tree/main", "https://gitlab.com/gruppo/sotto/articolo"),
            ("HTTPS://gitlab.uni.it/gruppo/sotto/articolo/", "https://gitlab.uni.it/gruppo/sotto/articolo"),
            ("https://anna:se@greto@github.com/anna/articolo.git", "https://github.com/anna/articolo.git"),
            ("https://gettone@gitlab.com/gruppo/articolo.git?private_token=x", "https://gitlab.com/gruppo/articolo.git"),
            ("http://192.168.1.10:3000/anna/articolo", "http://192.168.1.10:3000/anna/articolo"),
            ("192.168.1.10:3000/anna/articolo", "https://192.168.1.10:3000/anna/articolo"),
            ("http://server/articolo.git", "http://server/articolo.git"),
            ("git@github.com:anna/articolo.git", "git@github.com:anna/articolo.git"),
            ("anna@server:/srv/git/articolo.git", "anna@server:/srv/git/articolo.git"),
            ("ssh://git@github.com/anna/articolo.git", "ssh://git@github.com/anna/articolo.git"),
            ("ssh://git@server:2222/~anna/articolo.git", "ssh://git@server:2222/~anna/articolo.git"),
        ] {
            assert_eq!(clean(address).as_deref(), Some(expected), "{address}");
        }
        for address in [
            "", " ", "ciao", "articolo.git", "git clone ", "https://", "https://github.com", "https://github.com/anna",
            "https://gitlab.com/-/profile", "ext::sh -c whoami", "ext::whoami", "a@b::c", "file:///srv/articolo.git",
            "git://server/articolo", "ftp://server/articolo", "/srv/articolo.git", "./articolo/uno", "../articolo",
            "~/articolo", "capitoli/uno", r"C:\Tesi\articolo", "C:/Tesi/articolo", r"\\server\articolo", "//server/articolo",
            "-uwhoami", "--upload-pack=whoami", "git clone --upload-pack=whoami https://a.b/c", "https://-host/a",
            "-host.it/a/b", "ssh://-oProxyCommand=whoami/a", "ssh://-u@server/a", "ssh://git@-server/a", "-u@server:a",
            "git@-server:a", "git@server:-a", "git@server:", "ssh://anna:segreta@server/a", "anna:segreta@github.com/a/b",
            "https://github.com/anna/arti\ncolo", "https://github.com/anna/arti\0colo", "https://github.com/anna/due parole",
            "https://server/../articolo", "https://server:porta/articolo", "https://sérver/articolo",
        ] {
            assert_eq!(proposal(address), Err(Error::BadAddress), "{address}");
        }
    }

    #[test]
    fn proposes_a_name_and_hides_the_password() {
        for (address, name, place) in [
            ("https://anna:segreta@github.com/anna/articolo.git", "articolo", "github.com/anna/articolo"),
            ("git@github.com:anna/articolo.git", "articolo", "github.com:anna/articolo"),
            ("git@server:articolo.git", "articolo", "server:articolo"),
            ("git@example.org:x@github.com/anna/articolo", "articolo", "example.org:x@github.com/anna/articolo"),
            ("https://example.org/anna/.a%20b.", "a-20b", "example.org/anna/.a%20b."),
        ] {
            assert_eq!(proposal(address), Ok(Proposal { name: name.into(), place: place.into() }));
        }
    }

    #[test]
    fn two_people_work_on_the_same_project() {
        for (style, path) in [
            (Style::GitHub, "anna/articolo.git"),
            (Style::GitLab, "gruppo/sottogruppo/articolo.git"),
            (Style::Lan, "articolo.git"),
        ] {
            let server = started(style, path);
            let address = server.address(path);
            let anna = anna().open(&address.replace("http://", "http://anna:segreta@"));
            // Without the password of the address, hers comes from the credential manager.
            assert_eq!(anna.git(&["remote", "get-url", "origin"]).trim_end(), address);
            assert!(!anna.read(".git/config").unwrap().contains("segreta"));
            let marco = marco().open(&address);
            assert_eq!(marco.read("capitoli/metodo.tex").unwrap(), "Perché il metodo è così.\n");

            anna.write("main.tex", "Di Anna.\n");
            assert!(sync(&anna).sent, "{style:?}");
            marco.write("capitoli/metodo.tex", "Di Marco.\n");
            let done = sync(&marco);
            assert_eq!((done.sent, done.received, done.problem), (true, vec!["main.tex".to_owned()], None));
            assert_eq!(sync(&anna).received, ["capitoli/metodo.tex"]);
            for path in ["main.tex", "capitoli/metodo.tex"] {
                assert_eq!(anna.read(path), marco.read(path));
            }
            assert_eq!(anna.read("main.tex").unwrap(), "Di Anna.\n");
        }
    }

    #[test]
    fn does_not_download_an_address_of_large_files_that_is_not_a_server() {
        let server = Server::start(Style::Lan);
        let shared = server.project("articolo.git", "main");
        fill(&shared, &[]);
        let other = TempDir::new().unwrap();
        raw(other.path(), &["clone", "-q", &shared, "."]);
        fs::write(other.path().join(".lfsconfig"), "[lfs]\nurl = file:///example.invalid/x\n").unwrap();
        raw(other.path(), &["add", ".lfsconfig"]);
        raw(other.path(), &["commit", "-q", "-m", "Indirizzo"]);
        raw(other.path(), &["push", "-q", "origin", "main"]);
        let user = anna();
        assert_eq!(user.download(&server.address("articolo.git")), Err(Error::UnsafeSettings));
        assert!(user.names().is_empty());
    }

    #[test]
    fn says_when_there_is_no_access() {
        for (style, path) in [(Style::GitHub, "anna/articolo.git"), (Style::GitLab, "gruppo/sotto/articolo.git")] {
            let server = started(style, path);
            let without = User::new("dario", "");
            for user in [User::new("carla", "segreta"), User::new("anna", "sbagliata"), without] {
                assert_eq!(user.download(&server.address(path)), Err(Error::NoAccess), "{style:?}");
                assert!(user.names().is_empty());
            }
            assert_eq!(anna().download(&server.address("anna/manca.git")), Err(Error::NoAccess));
        }
        let server = Server::start(Style::Lan);
        for path in ["manca.git", "pagina/uno", "privata/uno", "compatta/uno"] {
            assert_eq!(anna().download(&server.address(path)), Err(Error::NoAccess), "{path}");
        }
    }

    #[test]
    fn says_when_the_server_is_off() {
        let mut server = started(Style::Lan, "articolo.git");
        let address = server.address("articolo.git");
        let anna = anna().open(&address);
        server.turn_off();
        let marco = marco();
        assert_eq!(marco.download(&address), Err(Error::Offline));
        assert!(marco.names().is_empty());
        assert_eq!(sync(&anna).problem, Some(Error::Offline));
    }

    #[test]
    fn says_when_the_line_falls_halfway() {
        let server = started(Style::GitLab, "gruppo/articolo.git");
        let user = anna();
        server.fall();
        assert_eq!(user.download(&server.address("gruppo/articolo.git")), Err(Error::Offline));
        assert!(user.names().is_empty());
    }

    #[test]
    fn leaves_nothing_when_interrupted_and_then_tries_again() {
        let server = started(Style::GitHub, "anna/articolo.git");
        let (user, address) = (anna(), server.address("anna/articolo.git"));
        server.stall();
        thread::scope(|scope| {
            let run = scope.spawn(|| user.download(&address));
            while !server.halfway() && !run.is_finished() {
                sleep(MOMENT);
            }
            assert!(user.names()[0].starts_with(".postilla-"));
            user.downloads.stop();
            // `stop` has waited for the cleaning.
            assert!(user.names().is_empty(), "{:?}", user.names());
            assert_eq!(run.join().unwrap(), Err(Error::Stopped));
        });
        assert_eq!(user.open(&address).read("main.tex").unwrap(), "Uno due tre.\n");
    }

    #[test]
    fn never_touches_what_is_already_there() {
        let server = started(Style::Lan, "articolo.git");
        let address = server.address("articolo.git");
        let user = anna();
        let mine = user.parent.join("Tesi è qui");
        fs::write(&mine, "mio").unwrap();
        assert_eq!(user.download(&address), Err(Error::Exists));
        assert_eq!(fs::read(&mine).unwrap(), b"mio");
        fs::remove_file(&mine).unwrap();
        fs::create_dir(&mine).unwrap();
        assert_eq!(user.download(&address), Err(Error::Exists));
        fs::remove_dir(&mine).unwrap();
        assert_eq!(user.downloads.download(&user.parent, &address, "../fuori"), Err(Error::BadName));

        // Someone creates it during the download.
        let hooks = user.temp.path().join("hooks");
        script(&hooks.join("post-checkout"), "echo mio > '../../Tesi è qui'");
        user.set(&format!("[core]\nhooksPath = \"{}\"\n", hooks.to_string_lossy().replace('\\', "/")));
        assert_eq!(user.download(&address), Err(Error::Exists));
        assert_eq!((user.names(), fs::read(&mine).unwrap()), (vec!["Tesi è qui".to_owned()], b"mio\n".to_vec()));
    }

    /// Opened, it would lead the first exchange to delete the missing files for everybody.
    #[test]
    fn never_opens_an_incomplete_project() {
        let server = Server::start(Style::Lan);
        fill(&server.project("articolo.git", "main"), &[(".gitattributes", "main.tex filter=prova\n"), ("vuoto.tex", "")]);
        let address = server.address("articolo.git");
        let refused = |settings: &dyn Fn(&User) -> String| {
            let user = anna();
            user.set(&settings(&user));
            assert_eq!(user.download(&address), Err(Error::GitRefused));
            assert!(user.names().is_empty());
        };
        // Git fails while it writes the files.
        refused(&|_| "[filter \"prova\"]\nsmudge = false\nrequired = true\n".into());
        // Git says that all is well, but a file is not as it should be, or is not there.
        refused(&|_| "[filter \"prova\"]\nsmudge = echo altro\n".into());
        for file in ["main.tex", "vuoto.tex"] {
            refused(&|user| {
                let hooks = user.temp.path().join("hooks");
                script(&hooks.join("post-checkout"), &format!("rm {file}"));
                format!("[core]\nhooksPath = \"{}\"\n", hooks.to_string_lossy().replace('\\', "/"))
            });
        }
        // Only the line endings differ.
        let user = anna();
        user.set("[core]\nautocrlf = true\n");
        let project = user.open(&address);
        assert_eq!(fs::read(project.root.join("main.tex")).unwrap(), b"Uno due tre.\r\n");
    }

    #[test]
    fn an_empty_project_puts_everybody_on_the_same_line() {
        for (style, line) in [(Style::GitHub, "main"), (Style::GitHub, "master"), (Style::Lan, "main"), (Style::Lan, "master")] {
            let server = Server::start(style);
            server.project("anna/articolo.git", line);
            let address = server.address("anna/articolo.git");
            // Whatever each of them calls a new line of work.
            let [anna, marco, carla] = [(anna(), "altro"), (marco(), "master"), (anna(), "main")].map(|(user, line)| {
                user.set(&format!("[init]\ndefaultBranch = {line}\n"));
                user.open(&address)
            });
            anna.write("main.tex", "Di Anna.\n");
            assert!(sync(&anna).sent, "{style:?} {line}");
            assert_eq!(sync(&marco).received, ["main.tex"], "{style:?} {line}");
            marco.write("main.tex", "Di Marco.\n");
            assert!(sync(&marco).sent);
            assert_eq!(sync(&anna).received, ["main.tex"]);
            assert_eq!(marco.open().sharing().unwrap().place, readable(&address));

            // Who had already written something shares no version with the others: nothing is lost, nothing is sent.
            carla.write("main.tex", "Di Carla.\n");
            let done = sync(&carla);
            assert_eq!((done.sent, done.problem), (false, Some(Error::Unrelated)));
            assert_eq!(carla.read("main.tex").unwrap(), "Di Carla.\n");

            assert_eq!(self::marco().open(&address).read("main.tex").unwrap(), "Di Marco.\n");
        }
    }

    #[test]
    fn finds_the_text_when_the_server_names_a_missing_line() {
        let server = Server::start(Style::Lan);
        let folder = server.project("articolo.git", "master");
        fill(&folder, &[]);
        let address = server.address("articolo.git");
        assert!(anna().open(&address).read("main.tex").is_some());
        let other = Project::started();
        other.git(&["push", "-q", &folder, "main:refs/heads/altro"]);
        let anna = anna().open(&address);
        anna.write("main.tex", "Di Anna.\n");
        assert!(sync(&anna).sent);

        let folder = server.project("due.git", "master");
        other.git(&["push", "-q", &folder, "main:refs/heads/uno", "main:refs/heads/due"]);
        assert_eq!(marco().download(&server.address("due.git")), Err(Error::NoCounterpart));
    }

    #[test]
    fn does_not_follow_other_projects_nor_other_protocols() {
        let server = started(Style::Lan, "articolo.git");
        let address = server.address("articolo.git");
        let outer = Project::started();
        outer.write(".gitmodules", &format!("[submodule \"altro\"]\npath = altro\nurl = {address}\n"));
        outer.git(&["add", ".gitmodules"]);
        let id = outer.git(&["rev-parse", "HEAD"]);
        outer.git(&["update-index", "--add", "--cacheinfo", &format!("160000,{},altro", id.trim_end())]);
        outer.git(&["-c", "user.name=a", "-c", "user.email=a@b.c", "commit", "-qm", "Altro"]);
        outer.git(&["push", "-q", &server.project("fuori.git", "main"), "main"]);
        let user = anna();
        user.set("[submodule]\nrecurse = true\n");
        let project = user.open(&server.address("fuori.git"));
        assert_eq!(fs::read_dir(project.root.join("altro")).unwrap().count(), 0);

        let user = anna();
        let local = server.project("locale.git", "main").replace('\\', "/");
        user.set(&format!("[url \"file:///{local}\"]\ninsteadOf = {address}\n"));
        assert_eq!(user.download(&address), Err(Error::OnlyServers));
        assert!(user.names().is_empty());
    }

    /// The path is short enough while the project is in its temporary folder, and too long for Windows after.
    #[test]
    fn long_paths_do_not_look_deleted() {
        let server = Server::start(Style::Lan);
        let path = format!("{}/{}.tex", "c".repeat(60), "f".repeat(60));
        fill(&server.project("articolo.git", "main"), &[(&path, "Lungo.\n")]);
        let user = anna();
        let folder = user.downloads.download(&user.parent, &server.address("articolo.git"), &"n".repeat(120)).unwrap();
        let project = Project::at(user.temp, &folder);
        assert!(project.clean());
        assert_eq!(project.read(&path).unwrap(), "Lungo.\n");
    }
}

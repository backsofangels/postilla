//! Shares a project that is only on this computer: it goes to a project of its own, new or still empty.
//! Whatever stops halfway, the text stays here and the next try goes on from there.

use std::path::Path;

use serde::Serialize;

use super::download::clean;
use super::sync::{Synced, readable};
use super::{Author, Kind, Repository, text};
use crate::accounts::whereabouts;
use crate::project::Error;
use crate::services::{self, Service};

/// GitHub refuses bigger files, and the versions that contain them, forever.
const HEAVY: u64 = if cfg!(test) { 1 } else { 100 } * 1024 * 1024;

/// Remembers a project whose creation has no answer yet, so that another try does not make a second one.
const PENDING: &str = "postilla.sharing";

/// Where the open project is shared, and who the user is there.
#[derive(Debug, PartialEq, Serialize)]
pub struct Sharing {
    /// For the collaborators: whole, without a password.
    address: String,
    /// The same, shorter, to read.
    pub(super) place: String,
    /// Missing when Postilla knows nothing about the server: then the user sends the address by hand.
    server: Option<String>,
    kind: Option<services::Kind>,
    /// Missing until the user signs in.
    user: Option<String>,
    #[serde(skip)]
    pub path: String,
}

impl Sharing {
    /// Where the user can invite someone.
    pub fn server(&self) -> Result<&str, Error> {
        self.server.as_deref().ok_or(Error::SignInAgain)
    }
}

impl Repository<'_> {
    pub fn sharing(&self) -> Result<Sharing, Error> {
        let address = self.address(&self.shared()?.remote, true)?;
        let place = self.place()?;
        // Something else, like a folder of the network, has no address to clean.
        let address = clean(&address).unwrap_or_else(|| readable(&address));
        let (server, path) = whereabouts(&address).unwrap_or_default();
        let account = self.accounts.all().into_iter().find(|account| account.server == server);
        let kind = account.as_ref().map(|account| account.kind).or(self.accounts.known_kind(&server));
        let server = kind.map(|_| server);
        Ok(Sharing { address, place, server, kind, user: account.map(|account| account.user), path })
    }

    /// Creates a private project on `server` and sends everything there. An error means that the project is
    /// still only here. Otherwise it is shared, and what is missing goes with the next `sync`.
    pub fn share(
        &mut self,
        server: &str,
        name: &str,
        message: &str,
        joined: &str,
        author: Option<Author>,
    ) -> Result<Synced, Error> {
        self.network.start();
        let name = name.trim();
        Service::check_name(name)?;
        let (service, login) = self.accounts.enter(server)?;
        let saved = self.prepare(message, author, service.kind == services::Kind::GitHub)?;
        let path = self.create(&service, &login.token, &login.user, name)?;
        self.connect(&service.address(&path).ok_or(Error::Service)?)?;
        self.first_exchange(message, joined, saved)
    }

    /// Like `share`, with an empty project that someone already prepared.
    pub fn link(&mut self, address: &str, message: &str, joined: &str, author: Option<Author>) -> Result<Synced, Error> {
        self.network.start();
        let address = clean(address).ok_or(Error::BadAddress)?;
        let place = whereabouts(&address).and_then(|(server, _)| self.accounts.service(&server).ok());
        let github = place.is_some_and(|service| service.kind == services::Kind::GitHub);
        let saved = self.prepare(message, author, github)?;
        self.connect(&address)?;
        let synced = self.first_exchange(message, joined, saved);
        // The place does not accept anything: maybe the address is another one.
        if let Ok(Synced { sent: false, problem: Some(Error::NoAccess | Error::PushRefused | Error::GitRefused), .. }) = synced {
            self.run(&["remote", "remove", "origin"])?;
            return Err(synced?.problem.unwrap_or(Error::NoAccess));
        }
        synced
    }

    /// Everything that can go wrong on this computer, before anything exists elsewhere.
    /// Returns whether there is a new version.
    fn prepare(&mut self, message: &str, author: Option<Author>, github: bool) -> Result<bool, Error> {
        if let Some(prefix) = &self.prefix {
            // The whole repository would go, with files the user is not looking at.
            if !prefix.is_empty() {
                return Err(Error::InsideAnother);
            }
            self.check_ready()?;
            // Before anything exists elsewhere.
            self.refuse_lfs_elsewhere()?;
            if !self.run(&["remote"])?.is_empty() {
                let unclear = matches!(self.shared(), Err(Error::Unclear));
                return Err(if unclear { Error::Unclear } else { Error::AlreadyShared });
            }
        }
        if !self.has_versions()? && self.unsaved()?.0.is_empty() {
            return Err(Error::NoChanges);
        }
        self.check_author(&author)?;
        self.begin()?;
        self.check_redirects()?;
        // Also without versions: `.lfsconfig` can already be there.
        self.check_lfs_here()?;
        self.refuse_lfs_elsewhere()?;
        let unsaved = self.unsaved()?.0;
        if github {
            self.check_weight(&unsaved.iter().filter(|c| c.kind != Kind::Deleted).map(|c| &*c.path).collect::<Vec<_>>())?;
        }
        if unsaved.is_empty() {
            self.set_author(author)?;
        } else {
            self.save(message, author)?;
        }
        Ok(!unsaved.is_empty())
    }

    /// The folder's own settings must not choose where the text goes.
    fn check_redirects(&self) -> Result<(), Error> {
        let listing = super::parts(&self.run(&["config", "--show-scope", "--null", "--list"])?);
        let redirect = listing.as_chunks::<2>().0.iter().any(|[scope, entry]| {
            let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
            let (section, rest) = key.split_once('.').unwrap_or((key, ""));
            let name = rest.rsplit_once('.').map_or(rest, |(_, name)| name);
            matches!(scope.as_str(), "local" | "worktree")
                && match (section, name) {
                    ("branch", "remote" | "pushremote") => value != ".",
                    ("url", "insteadof" | "pushinsteadof") => true,
                    _ => false,
                }
        });
        if redirect { Err(Error::UnsafeSettings) } else { Ok(()) }
    }

    /// Looks at the files of the next version, and at those of every version before it.
    fn check_weight(&self, next: &[&str]) -> Result<(), Error> {
        let heavy = |path: &&&str| self.folder.join(Path::new(path)).symlink_metadata().is_ok_and(|data| data.len() > HEAVY);
        if let Some(path) = next.iter().find(heavy) {
            return Err(Error::TooHeavy((*path).to_owned()));
        }
        if self.has_versions()? {
            let filter = format!("--filter=blob:limit={}", HEAVY + 1);
            let left = text(&self.run(&["rev-list", "--objects", &filter, "--filter-print-omitted", "HEAD"])?);
            if let Some(id) = left.lines().find_map(|line| line.strip_prefix('~')) {
                let find = format!("--find-object={id}");
                let names = self.run(&["log", "-z", "-m", "--format=", "--name-only", "--no-renames", &find, "HEAD"])?;
                let name = super::parts(&names).into_iter().next().unwrap_or_default();
                return Err(Error::TooHeavy(name.trim().to_owned()));
            }
        }
        Ok(())
    }

    fn create(&self, service: &Service, token: &str, user: &str, name: &str) -> Result<String, Error> {
        let wanted = format!("{}/{user}/{name}", service.server);
        let again = self.setting(PENDING)?.as_ref() == Some(&wanted);
        self.run(&["config", "--local", PENDING, &wanted])?;
        match service.create(token, name) {
            Err(Error::NameTaken) if again => service.own(token, user, name)?.ok_or(Error::NameTaken),
            // It may be there all the same.
            Err(error @ (Error::Offline | Error::Service)) => Err(error),
            Err(error) => {
                self.forget_pending()?;
                Err(error)
            }
            Ok(path) => Ok(path),
        }
    }

    fn forget_pending(&self) -> Result<(), Error> {
        // Not being there is fine.
        self.output(&["config", "--local", "--unset-all", PENDING], None).map(|_| ())
    }

    /// From here on the project is shared at `address`, if there is nothing there.
    fn connect(&self, address: &str) -> Result<(), Error> {
        if !self.is_empty(address)? {
            return Err(Error::NotEmpty);
        }
        // Refuses to replace one that is already there.
        self.run(&["remote", "add", "origin", address])?;
        // What is sent next must go there. Before forgetting, so that another try finds the project.
        let shared = self.shared();
        if !matches!(&shared, Ok(shared) if shared.remote == "origin") {
            self.run(&["remote", "remove", "origin"])?;
            return Err(shared.err().unwrap_or(Error::UnsafeSettings));
        }
        self.forget_pending()?;
        self.agree_to_contact();
        Ok(())
    }

    fn first_exchange(&self, message: &str, joined: &str, saved: bool) -> Result<Synced, Error> {
        let mut synced = self.exchange_all(message, joined, None, None)?;
        synced.saved |= saved;
        Ok(synced)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::process::Command;
    use std::sync::Arc;

    use serde_json::{Value, json};

    use super::super::server::{Server, Style};
    use super::super::tests::Project;
    use super::super::{Downloads, Versions};
    use super::*;
    use crate::accounts::tests::{services, signed_in};
    use crate::services::Invitation;

    fn author(name: &str) -> Option<Author> {
        Some(Author { name: name.into(), email: format!("{name}@example.org") })
    }

    /// The Git settings of who opens `project`, with a credential manager that writes down what it is told.
    /// It knows nothing but `password`, if there is one.
    fn settle(project: &Project, password: &str) {
        let log = project.outside("gestore.log").replace('\\', "/");
        let answer = if password.is_empty() { String::new() } else { format!("; echo username=anna; echo password={password}") };
        let helper = format!("!f() {{ echo \\\"$1\\\" >> '{log}'; cat >> '{log}'; test \\\"$1\\\" = get || exit 0{answer}; }}; f");
        let settings = format!("[http]\nproxy = \"\"\n[credential]\nhelper = \"{helper}\"\n");
        fs::write(project.outside("gitconfig"), settings).unwrap();
    }

    fn told(project: &Project) -> String {
        fs::read_to_string(project.outside("gestore.log")).unwrap_or_default()
    }

    /// A folder without versions, opened by Anna, who has signed in to both services.
    fn fresh(github: &Server, gitlab: &Server) -> Project {
        let mut project = Project::empty();
        project.write("main.tex", "Uno due tre.\n");
        project.versions = Versions::new(Arc::new(signed_in("anna", github, gitlab)));
        settle(&project, "");
        project
    }

    fn share(project: &Project, server: &Server, name: &str) -> Result<Synced, Error> {
        project.open().share(&server.origin(), name, "Prima versione", "Riuniti", author("anna"))
    }

    fn remotes(project: &Project) -> String {
        if project.root.join(".git").exists() { project.git(&["remote"]) } else { String::new() }
    }

    /// The versions that arrived in the project of Anna.
    fn arrived(server: &Server, name: &str) -> usize {
        let folder = server.project(&format!("anna/{name}.git"), "main");
        let project = Project::empty();
        project.git_init();
        project.git(&["ls-remote", &folder]).lines().filter(|line| line.contains("refs/heads/")).count()
    }

    #[test]
    fn a_received_folder_cannot_choose_where_it_is_shared() {
        let (github, gitlab) = services();
        let other = "https://example.invalid/x.git";
        let insteads = [format!("url.{other}.insteadOf"), format!("url.{other}.pushInsteadOf")];
        for (key, value) in [
            ("branch.main.remote", other),
            ("branch.main.pushRemote", other),
            (&insteads[0], &*github.origin()),
            (&insteads[1], &*github.origin()),
        ] {
            let anna = fresh(&github, &gitlab);
            anna.git_init();
            anna.git(&["symbolic-ref", "HEAD", "refs/heads/main"]);
            anna.git(&["config", key, value]);
            anna.git(&["config", "branch.main.merge", "refs/heads/main"]);
            assert_eq!(share(&anna, &github, "articolo"), Err(Error::UnsafeSettings), "{key}");
            assert!(github.api().projects.is_empty() && remotes(&anna).is_empty(), "{key}");
        }
        // Without versions yet, a `.lfsconfig` is looked at all the same.
        let anna = fresh(&github, &gitlab);
        anna.write(".lfsconfig", "[lfs]\nurl = https://example.invalid/lfs\n");
        assert_eq!(share(&anna, &github, "articolo"), Err(Error::UnsafeSettings));
        assert!(github.api().projects.is_empty());
    }

    #[test]
    fn writing_the_files_of_a_download_has_no_token() {
        let (github, gitlab) = services();
        share(&fresh(&github, &gitlab), &github, "articolo").unwrap();
        let parent = tempfile::TempDir::new().unwrap();
        let hooks = parent.path().join("hooks");
        let told = parent.path().join("told").to_string_lossy().replace('\\', "/");
        super::super::tests::script(&hooks.join("post-checkout"), &format!("echo ${{POSTILLA_TOKEN:-none}} > '{told}'"));
        let hooks = hooks.to_string_lossy().replace('\\', "/");
        let settings = format!("[http]\nproxy = \"\"\n[core]\nhooksPath = \"{hooks}\"\n");
        fs::write(parent.path().join("gitconfig"), settings).unwrap();
        let anna = Downloads::new(Arc::new(signed_in("anna", &github, &gitlab)));
        anna.download(parent.path(), &format!("{}/anna/articolo.git", github.origin()), "articolo").unwrap();
        assert_eq!(fs::read_to_string(told).unwrap().trim(), "none");
    }

    #[test]
    fn two_people_start_from_a_folder() {
        let (github, gitlab) = services();
        for server in [&github, &gitlab] {
            let anna = fresh(&github, &gitlab);
            let shared = share(&anna, server, "articolo").unwrap();
            assert!(shared.saved && shared.sent && shared.problem.is_none(), "{shared:?}");
            let address = format!("{}/anna/articolo.git", server.origin());
            assert_eq!(anna.git(&["remote", "get-url", "origin"]).trim_end(), address);
            assert_eq!(anna.messages(), ["Prima versione"]);
            assert!(server.api().projects.iter().any(|project| project.path == "anna/articolo" && project.private));

            assert!(anna.versions.agreed(&anna.open().contact().unwrap()));
            let sharing = anna.open().sharing().unwrap();
            assert_eq!((sharing.address.as_str(), sharing.user.as_deref()), (&*address, Some("anna")));
            let marco = Arc::new(signed_in("marco", &github, &gitlab));
            let parent = tempfile::TempDir::new().unwrap();
            fs::write(parent.path().join("gitconfig"), "[http]\nproxy = \"\"\n").unwrap();
            let download = || Downloads::new(marco.clone()).download(parent.path(), &address, "articolo");
            assert_eq!(download(), Err(Error::NoAccess));

            let (service, login) = anna.versions.accounts.enter(sharing.server().unwrap()).unwrap();
            let invited = service.invite(&login.token, &login.user, &sharing.path, "marco").unwrap();
            if invited == Invitation::Invited {
                assert_eq!(download(), Err(Error::NoAccess));
                let project = &mut server.api().projects[0];
                project.members.push("marco".into());
            }
            let folder = download().unwrap();
            let mut project = Project::at(parent, &folder);
            project.versions = Versions::new(marco);
            project.write("main.tex", "Di Marco.\n");
            assert!(project.open().sync("Modifiche", "Riuniti", None, author("marco")).unwrap().sent);
            assert_eq!(anna.open().sync("Modifiche", "Riuniti", None, None).unwrap().received, ["main.tex"]);
            assert_eq!(anna.read("main.tex").unwrap(), "Di Marco.\n");

            // The credential manager of the computer never heard of any of this.
            assert_eq!(told(&anna), "");
            for project in [&anna, &project] {
                let settings = project.read(".git/config").unwrap();
                assert!(!settings.contains("chiave") && !settings.contains("postilla"), "{settings}");
            }
        }
    }

    #[test]
    fn the_credentials_of_the_computer_stay_as_they_are() {
        let (github, gitlab) = services();
        let anna = fresh(&github, &gitlab);
        share(&anna, &github, "articolo").unwrap();
        // The token is no longer good for this project: Git would tell everybody to delete it.
        github.api().tokens.clear();
        anna.write("main.tex", "Altro.\n");
        let sync = || anna.open().sync("Modifiche", "Riuniti", None, None).unwrap();
        assert_eq!(sync().problem, Some(Error::NoAccess));
        assert!(!told(&anna).contains("chiave-anna"), "{}", told(&anna));

        // Someone let in the credentials of the computer, and not Postilla.
        settle(&anna, "segreta");
        fs::remove_file(anna.outside("gestore.log")).unwrap();
        assert!(sync().sent);
        assert!(told(&anna).contains("get\n") && !told(&anna).contains("erase"), "{}", told(&anna));
        assert!(!told(&anna).contains("chiave-anna"));
    }

    #[test]
    fn the_token_does_not_follow_a_server_that_sends_elsewhere() {
        let (github, gitlab) = services();
        let anna = fresh(&github, &gitlab);
        share(&anna, &github, "articolo").unwrap();
        for elsewhere in [gitlab.origin(), gitlab.origin().replace("127.0.0.1", "localhost")] {
            gitlab.api().log.clear();
            github.api().elsewhere = Some(elsewhere);
            anna.write("main.tex", &format!("{:?}\n", github.api().elsewhere));
            let synced = anna.open().sync("Modifiche", "Riuniti", None, None).unwrap();
            assert!(!synced.sent && synced.problem.is_some());
            let log = gitlab.api().log.clone();
            // Git did go there, with empty hands.
            assert!(!log.is_empty());
            assert!(log.iter().all(|(_, authorization)| authorization.is_empty()), "{log:?}");
        }
    }

    #[test]
    fn the_token_travels_only_with_the_protocol_of_its_server() {
        let (github, gitlab) = services();
        let anna = fresh(&github, &gitlab);
        share(&anna, &github, "articolo").unwrap();
        let project = anna.open();
        let login = anna.versions.accounts.login(&github.origin()).unwrap().unwrap();
        let all = [("GIT_ALLOW_PROTOCOL", "https:http:ssh")];
        for (server, protocol) in [("https://github.com", "https"), (&*github.origin(), "http")] {
            let command = project.online_as(server, &login, &["ls-remote"], &all).unwrap();
            let allowed = command.get_envs().find(|(name, _)| *name == "GIT_ALLOW_PROTOCOL").unwrap().1;
            assert_eq!(allowed.unwrap(), protocol);
        }

        // Only `http` works here: these other protocols would stop Git, if they counted.
        let address = format!("{}/anna/articolo.git", github.origin());
        let ask = |more: &[(&str, &str)]| project.reach(&address, &["ls-remote", "-q", "--", &address], more).unwrap();
        assert!(ask(&[("GIT_ALLOW_PROTOCOL", "https")]).status.success());

        // Someone may prefer another way to the same server, as with SSH: it goes there, without the token.
        project.run(&["config", "url.https://127.0.0.1:1/.insteadOf", &format!("{}/", github.origin())]).unwrap();
        assert_eq!(super::super::sync::unreachable(&ask(&all)), Error::Offline);
    }

    #[test]
    fn an_address_that_climbs_asks_the_service_nothing() {
        let (github, gitlab) = services();
        for (name, server) in [("github.com", &github), ("gitlab.com", &gitlab)] {
            let anna = fresh(&github, &gitlab);
            share(&anna, server, "articolo").unwrap();
            let (service, login) = anna.versions.accounts.enter(name).unwrap();
            for path in ["../../user/anna/articolo", "anna/../articolo", "anna/articolo/.."] {
                // Whoever prepared the folder wrote this.
                anna.git(&["config", "remote.origin.url", &format!("git@{name}:{path}")]);
            let sharing = anna.open().sharing().unwrap();
                assert_eq!(sharing.path, path);
                server.api().log.clear();
                assert_eq!(service.invite(&login.token, &login.user, &sharing.path, "marco"), Err(Error::BadAddress));
                let log = server.api().log.clone();
                assert!(log.is_empty(), "{log:?}");
            }
        }
    }

    #[test]
    fn a_share_that_stops_anywhere_goes_on_later() {
        let (github, gitlab) = services();
        for server in [&github, &gitlab] {
            let anna = fresh(&github, &gitlab);
            let count = |start: &str| server.api().projects.iter().filter(|project| project.path.starts_with(start)).count();
            let creation = if server.origin() == github.origin() { "POST /api/v3/user/repos" } else { "POST /api/v4/projects" };
            let git = "GET /anna/articolo.git/info/refs";

            // Before anything exists elsewhere.
            for (status, answer, error) in [
                (403, json!({ "message": "Forbidden" }), Error::NoAccess),
                (404, json!({ "message": "Not Found" }), Error::NoAccess),
                (403, json!({ "message": "API rate limit exceeded" }), Error::TooMany),
                (401, Value::Null, Error::SignInAgain),
            ] {
                let other = fresh(&github, &gitlab);
                server.api().canned = vec![(creation.into(), status, answer)];
                assert_eq!(share(&other, server, "articolo"), Err(error), "{status}");
                assert!(!other.read(".git/config").unwrap().contains("postilla") && remotes(&other).is_empty());
            }
            assert_eq!(anna.open().share(&server.origin(), "articolo", "Prima", "Riuniti", None), Err(Error::NoAuthor));
            assert!(!anna.root.join(".git").exists());
            for name in ["", "due parole", "perché", "../x", "a/b", ".nascosto", "x.git"] {
                assert_eq!(share(&anna, server, name), Err(Error::BadName), "{name}");
            }
            assert!(!anna.root.join(".git").exists());
            assert_eq!(count("anna/"), 0);

            // The project is made, but nobody hears about it.
            server.api().lost = Some(creation.into());
            assert_eq!(share(&anna, server, "articolo"), Err(Error::Offline));
            assert_eq!((count("anna/"), &*remotes(&anna), anna.messages().len()), (1, "", 1));
            // Then the project cannot be reached.
            anna.write("main.tex", "Scritto nel frattempo.\n");
            server.api().canned = vec![(git.into(), 500, Value::Null)];
            assert!(share(&anna, server, "articolo").is_err());
            assert_eq!((count("anna/"), &*remotes(&anna)), (1, ""));
            // Then it is there, but the versions do not leave.
            server.api().canned = vec![("POST /anna/articolo.git/git-receive-pack".into(), 503, Value::Null)];
            let shared = share(&anna, server, "articolo").unwrap();
            assert!(!shared.sent && shared.problem.is_some(), "{shared:?}");
            assert_eq!((count("anna/"), remotes(&anna).trim_end()), (1, "origin"));
            assert_eq!(share(&anna, server, "articolo"), Err(Error::AlreadyShared));

            // From here on it is a shared project like the others.
            assert!(anna.open().sync("Modifiche", "Riuniti", None, None).unwrap().sent);
            assert_eq!(anna.read("main.tex").unwrap(), "Scritto nel frattempo.\n");
            assert_eq!((anna.messages().len(), arrived(server, "articolo")), (2, 1));
        }
    }

    #[test]
    fn stops_when_the_user_asks_and_then_goes_on() {
        let (github, gitlab) = services();
        let anna = fresh(&github, &gitlab);
        github.api().slow = Some("POST /api/v3/user/repos".into());
        std::thread::scope(|scope| {
            let run = scope.spawn(|| share(&anna, &github, "articolo"));
            // The server has the question, and has not answered yet.
            while anna.root.join(".git/config").metadata().is_err() || !anna.read(".git/config").unwrap().contains("postilla") {
                std::thread::yield_now();
            }
            anna.versions.stop();
            assert_eq!(run.join().unwrap(), Err(Error::Stopped));
        });
        assert_eq!((&*remotes(&anna), anna.read("main.tex").unwrap()), ("", "Uno due tre.\n".to_owned()));
        assert!(share(&anna, &github, "articolo").unwrap().sent);
        assert_eq!(github.api().projects.len(), 1);
    }

    #[test]
    fn never_uses_a_project_that_is_not_new() {
        let (github, gitlab) = services();
        for server in [&github, &gitlab] {
            // A name already used, by a project that this folder did not ask for.
            share(&fresh(&github, &gitlab), server, "articolo").unwrap();
            let anna = fresh(&github, &gitlab);
            assert_eq!(share(&anna, server, "articolo"), Err(Error::NameTaken));
            assert_eq!(share(&anna, server, "articolo"), Err(Error::NameTaken));
            assert_eq!((&*remotes(&anna), anna.messages().len()), ("", 1));
            assert!(!anna.read(".git/config").unwrap().contains("postilla"));
            assert!(share(&anna, server, "secondo").unwrap().sent);

            // The answer was lost, and meanwhile someone wrote there.
            let creation = if server.origin() == github.origin() { "POST /api/v3/user/repos" } else { "POST /api/v4/projects" };
            let anna = fresh(&github, &gitlab);
            server.api().lost = Some(creation.into());
            assert_eq!(share(&anna, server, "terzo"), Err(Error::Offline));
            Project::started().git(&["push", "-q", &server.project("anna/terzo.git", "main"), "main:refs/heads/altro"]);
            assert_eq!(share(&anna, server, "terzo"), Err(Error::NotEmpty));
            assert_eq!(remotes(&anna), "");

            // Everybody could see it: nothing goes there, not even later.
            let anna = fresh(&github, &gitlab);
            server.api().public = true;
            assert_eq!(share(&anna, server, "pubblico"), Err(Error::Service));
            server.api().public = false;
            assert_eq!(share(&anna, server, "pubblico"), Err(Error::NameTaken));
            assert_eq!((&*remotes(&anna), arrived(server, "pubblico")), ("", 0));
        }
    }

    #[test]
    fn refuses_folders_that_are_not_ready() {
        let (github, gitlab) = services();
        let accounts = || Versions::new(Arc::new(signed_in("anna", &github, &gitlab)));
        let mut empty = Project::empty();
        empty.versions = accounts();
        assert_eq!(share(&empty, &github, "articolo"), Err(Error::NoChanges));
        assert!(!empty.root.join(".git").exists());

        let outer = Project::started();
        let mut inner = outer.inner("capitoli");
        inner.versions = accounts();
        assert_eq!(share(&inner, &github, "articolo"), Err(Error::InsideAnother));
        assert_eq!(inner.open().link("http://127.0.0.1:1/a/b", "Prima", "Riuniti", None), Err(Error::InsideAnother));

        let mut anna = Project::started();
        anna.versions = accounts();
        assert_eq!(anna.open().sharing(), Err(Error::NoShared));
        anna.git(&["remote", "add", "uno", "https://github.com/anna/uno.git"]);
        let anna_shares = || share(&anna, &github, "articolo");
        assert_eq!(anna_shares(), Err(Error::AlreadyShared));
        // Two places, and neither is the usual one: the two panels say the same.
        anna.git(&["remote", "add", "due", "https://github.com/anna/due.git"]);
        assert_eq!((anna_shares(), anna.open().sharing()), (Err(Error::Unclear), Err(Error::Unclear)));
        assert_eq!(anna.open().sync("x", "x", None, None).err(), Some(Error::Unclear));
        anna.git(&["remote", "rename", "due", "origin"]);
        assert_eq!(anna_shares(), Err(Error::AlreadyShared));
        assert!(anna.open().sharing().is_ok());

        assert_eq!(github.api().projects.len(), 0);
        let mut nobody = Project::started();
        nobody.versions = Versions::new(Arc::new(crate::accounts::Accounts::pretend(&github.origin(), &gitlab.origin())));
        assert_eq!(share(&nobody, &github, "articolo"), Err(Error::SignInAgain));
    }

    #[test]
    fn finds_the_files_that_github_refuses_before_a_version_holds_them() {
        let (github, gitlab) = services();
        let anna = fresh(&github, &gitlab);
        let big = |path: &str| {
            anna.write(path, "");
            fs::File::options().write(true).open(anna.root.join(path)).unwrap().set_len(HEAVY + 1).unwrap();
        };
        big("dati/misure è.csv");
        let heavy = share(&anna, &github, "articolo").unwrap_err();
        assert_eq!(serde_json::to_value(heavy).unwrap(), json!({ "too_heavy": "dati/misure è.csv" }));
        assert!(anna.messages().is_empty());
        assert_eq!(github.api().projects.len(), 0);
        // One that no version would hold is not in the way.
        anna.write(".gitignore", "dati/\n");
        assert!(share(&anna, &github, "articolo").unwrap().sent);

        // Already in a version, and then deleted.
        let anna = fresh(&github, &gitlab);
        let path = "dati/vecchie è.csv";
        anna.write(path, &"x".repeat(HEAVY as usize + 1));
        anna.save("Con i dati");
        fs::remove_file(anna.root.join(path)).unwrap();
        assert_eq!(share(&anna, &github, "secondo"), Err(Error::TooHeavy(path.into())));
        assert_eq!(anna.messages(), ["Con i dati"]);
        // GitLab has other limits.
        assert!(share(&anna, &gitlab, "secondo").unwrap().sent);
    }

    #[test]
    fn links_an_empty_project_of_the_local_network() {
        let (github, gitlab) = services();
        let lan = Server::start(Style::Lan);
        let anna = fresh(&github, &gitlab);
        let link = |address: &str| anna.open().link(address, "Prima", "Riuniti", author("anna"));
        assert_eq!(link("non un indirizzo"), Err(Error::BadAddress));
        assert_eq!(link(&lan.address("gruppo/manca.git")), Err(Error::NoAccess));
        assert_eq!(link(&lan.address("compatta/uno")), Err(Error::NoAccess));
        Project::started().git(&["push", "-q", &lan.project("gruppo/pieno.git", "main"), "main"]);
        assert_eq!(link(&lan.address("gruppo/pieno.git")), Err(Error::NotEmpty));
        assert_eq!(remotes(&anna), "");

        // Anyone can read this one, and nobody can write.
        let closed = lan.project("gruppo/chiuso.git", "main");
        Project::started().git(&["--git-dir", &closed, "config", "http.receivepack", "false"]);
        assert_eq!(link(&lan.address("gruppo/chiuso.git")), Err(Error::NoAccess));
        assert_eq!(remotes(&anna), "");

        lan.project("gruppo/vuoto.git", "main");
        assert!(link(&lan.address("gruppo/vuoto.git")).unwrap().sent);
        let sharing = serde_json::to_value(anna.open().sharing().unwrap()).unwrap();
        let address = lan.address("gruppo/vuoto.git");
        let place = address.trim_end_matches(".git");
        let nobody = json!({ "address": address, "place": place, "server": null, "kind": null, "user": null });
        assert_eq!(sharing, nobody);
        // No account of Postilla is for this server.
        assert!(lan.api().log.iter().all(|(_, authorization)| authorization.is_empty()));
    }

    #[test]
    fn says_where_a_project_is_shared() {
        let project = Project::started();
        for (address, shown, server, kind) in [
            ("https://anna:segreta@github.com/anna/uno.git", "https://github.com/anna/uno.git", json!("https://github.com"), json!("github")),
            ("git@github.com:anna/uno.git", "git@github.com:anna/uno.git", json!("https://github.com"), json!("github")),
            ("https://gitlab.com/gruppo/sotto/uno", "https://gitlab.com/gruppo/sotto/uno", json!("https://gitlab.com"), json!("gitlab")),
            ("ssh://git@server:2222/~anna/uno.git", "ssh://git@server:2222/~anna/uno.git", json!(null), json!(null)),
            ("http://192.168.1.10:3000/anna/uno", "http://192.168.1.10:3000/anna/uno", json!(null), json!(null)),
        ] {
            project.git(&["remote", "add", "origin", address]);
            let sharing = serde_json::to_value(project.open().sharing().unwrap()).unwrap();
            assert_eq!((&sharing["address"], &sharing["server"], &sharing["kind"], &sharing["user"]), (&json!(shown), &server, &kind, &json!(null)));
            project.git(&["remote", "remove", "origin"]);
        }
    }

    #[test]
    fn a_refusal_of_the_server_is_told() {
        let (github, gitlab) = services();
        let anna = fresh(&github, &gitlab);
        share(&anna, &github, "articolo").unwrap();
        let folder = github.project("anna/articolo.git", "main");
        super::super::tests::script(&Path::new(&folder).join("hooks/pre-receive"), "exit 1");
        anna.write("main.tex", "Altro.\n");
        let synced = anna.open().sync("Modifiche", "Riuniti", None, None).unwrap();
        assert_eq!((synced.saved, synced.sent, synced.problem), (true, false, Some(Error::PushRefused)));
    }

    /// Runs the tests that use tokens in another process, and reads everything they print.
    #[test]
    fn nothing_printed_holds_a_token() {
        let run = |tests: &[&str], more: &[(&str, &str)]| {
            let mut command = Command::new(std::env::current_exe().unwrap());
            command.args(tests).args(["--nocapture", "--show-output"]).envs(more.iter().copied());
            let output = command.output().unwrap();
            let said = text(&output.stdout) + &text(&output.stderr);
            assert!(output.status.success() && !said.contains(" 0 passed"), "{said}");
            // As they are, and as Git sends them.
            let sent = ["YW5uYTpjaGlhdmUtYW", "bWFyY286Y2hpYXZlLW", "b2F1dGgyOmNoaWF2ZS"];
            for secret in ["chiave-anna", "chiave-marco", "gettone-", "rinnovo-", "segreto-"].iter().chain(&sent) {
                assert!(!said.contains(secret), "{secret}");
            }
            said
        };
        run(&["share::tests::a_share", "share::tests::the_", "share::tests::two_people", "accounts::tests::"], &[]);
        // Someone asked Git to tell everything, secrets included.
        let all = [("GIT_TRACE", "1"), ("GIT_TRACE_CURL", "1"), ("GIT_TRACE_REDACT", "0")];
        assert!(run(&["share::tests::a_refusal"], &all).contains("Authorization: Basic <redacted>"));
    }
}

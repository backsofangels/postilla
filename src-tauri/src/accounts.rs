//! Who the user is on GitHub, on GitLab, or on another GitLab. The tokens stay in the keychain of the computer,
//! and each one goes only to the server that gave it. The web side never sees one.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use crate::project::Error;
use crate::services::{Device, Grant, Kind, LOCAL, Progress, Service, is_token};
use crate::versions::clean;

/// Public names of Postilla on the two services, from the page where its owner registers it. While they
/// are empty, people sign in with a key.
const GITHUB_CLIENT: &str = "Ov23liseOWQIL7Pc06mz";
const GITLAB_CLIENT: &str = "680c14e80b3173852e56016fa7a08f9508595ea16cf4072dfbdd0e29680f7a7b";

/// A token that ends within this time could end during an exchange.
const MARGIN: u64 = 300;
const MOMENT: Duration = Duration::from_millis(100);
/// How many times in a row the server can be silent while the user is in the browser.
const SILENCES: usize = 5;

/// Where the tokens stay. The tests have their own.
pub trait Vault: Send + Sync {
    fn get(&self, server: &str) -> Option<Vec<u8>>;
    fn set(&self, server: &str, secret: &[u8]) -> bool;
    /// True if nothing is left.
    fn delete(&self, server: &str) -> bool;
}

/// The keychain of the computer.
pub struct Keychain(pub &'static str);

impl Vault for Keychain {
    fn get(&self, server: &str) -> Option<Vec<u8>> {
        keyring::v1::Entry::new(self.0, server).ok()?.get_secret().ok()
    }

    fn set(&self, server: &str, secret: &[u8]) -> bool {
        keyring::v1::Entry::new(self.0, server).is_ok_and(|entry| entry.set_secret(secret).is_ok())
    }

    fn delete(&self, server: &str) -> bool {
        let deleted = keyring::v1::Entry::new(self.0, server).and_then(|entry| entry.delete_credential());
        matches!(deleted, Ok(()) | Err(keyring::v1::Error::NoEntry))
    }
}

/// Without `Debug`: a token must not end up in a message.
#[derive(Clone, Serialize, Deserialize)]
pub struct Login {
    pub kind: Kind,
    pub user: String,
    pub token: String,
    renewal: Option<String>,
    /// In seconds, for a token that expires.
    until: Option<u64>,
}

impl Login {
    fn new(kind: Kind, user: String, grant: Grant) -> Self {
        let until = grant.lasts.map(|seconds| now().saturating_add(seconds));
        Self { kind, user, token: grant.token, renewal: grant.renewal, until }
    }

    fn ending(&self) -> bool {
        self.until.is_some_and(|until| until < now() + MARGIN)
    }

    /// The name that goes with the token when Git asks.
    pub fn git_user(&self) -> &str {
        if self.kind == Kind::GitLab { "oauth2" } else { &self.user }
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// What can be written in a normal file.
#[derive(Clone, Serialize, Deserialize)]
struct Known {
    kind: Kind,
    user: String,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Account {
    pub server: String,
    pub kind: Kind,
    pub user: String,
    /// False when the computer has no keychain: next time the user signs in again.
    remembered: bool,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Ways {
    server: String,
    kind: Kind,
    /// Whether the user can confirm in the browser. Otherwise a key is needed.
    browser: bool,
}

/// What the user needs to confirm in the browser.
#[derive(Debug, PartialEq, Serialize)]
pub struct Code {
    code: String,
    page: String,
    minutes: u64,
}

struct Place {
    server: String,
    client: &'static str,
}

struct SignIn {
    service: Service,
    client: &'static str,
    device: Device,
    until: Instant,
}

pub struct Accounts {
    github: Place,
    gitlab: Place,
    /// Without one, the accounts last as long as the app.
    vault: Option<Box<dyn Vault>>,
    /// The list of the accounts in the vault, without secrets.
    list: PathBuf,
    open: Mutex<BTreeMap<String, Login>>,
    /// A renewal ends the token before it, so two together would sign the user out.
    turn: Mutex<()>,
    sign_in: Mutex<Option<SignIn>>,
    /// Other servers the user said yes to, until the app closes.
    approved: Mutex<BTreeSet<String>>,
}

impl Default for Accounts {
    fn default() -> Self {
        Self::new(None, PathBuf::new())
    }
}

/// `https://server` from the address of a project, or nothing if it is not on the web.
pub fn origin(address: &str) -> Option<String> {
    let (scheme, rest) = address.split_once("://")?;
    let host = rest.split('/').next()?;
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    let web = matches!(scheme, "https" | "http") && !host.is_empty();
    web.then(|| format!("{scheme}://{}", host.to_ascii_lowercase()))
}

/// The server and the path of a project, also when it is reached through SSH.
pub fn whereabouts(address: &str) -> Option<(String, String)> {
    let (server, path) = match address.split_once("://") {
        Some(("ssh", rest)) => {
            let (login, path) = rest.split_once('/')?;
            let host = login.rsplit_once('@').map_or(login, |(_, host)| host).split(':').next()?;
            (format!("https://{}", host.to_ascii_lowercase()), path)
        }
        Some((_, rest)) => (origin(address)?, rest.split_once('/')?.1),
        None => {
            let (login, path) = address.split_once(':')?;
            (format!("https://{}", login.rsplit_once('@')?.1.to_ascii_lowercase()), path)
        }
    };
    let path = path.trim_matches('/').trim_end_matches(".git");
    path.contains('/').then(|| (server, path.to_owned()))
}

impl Accounts {
    pub fn new(vault: Option<Box<dyn Vault>>, list: PathBuf) -> Self {
        Self {
            github: Place { server: "https://github.com".into(), client: GITHUB_CLIENT },
            gitlab: Place { server: "https://gitlab.com".into(), client: GITLAB_CLIENT },
            vault,
            list,
            open: Mutex::default(),
            turn: Mutex::default(),
            sign_in: Mutex::default(),
            approved: Mutex::default(),
        }
    }

    /// Two servers of this computer stand for GitHub and GitLab, and nothing is kept.
    #[cfg(any(test, debug_assertions))]
    pub fn pretend(github: &str, gitlab: &str) -> Self {
        let place = |server: &str| {
            assert!(server.starts_with("http://127.0.0.1:"), "only this computer can stand for a service");
            Place { server: server.to_owned(), client: "postilla-prova" }
        };
        Self { github: place(github), gitlab: place(gitlab), ..Self::default() }
    }

    /// The service at the address the user wrote, or in the address of a project.
    pub fn service(&self, text: &str) -> Result<Service, Error> {
        let text = text.trim().trim_end_matches('/');
        let server = clean(&format!("{text}/x/x")).as_deref().and_then(origin).ok_or(Error::BadAddress)?;
        // The names of the real services, also when others stand for them.
        let server = match &*server {
            "https://github.com" => self.github.server.clone(),
            "https://gitlab.com" => self.gitlab.server.clone(),
            _ => server,
        };
        if !(server.starts_with("https://") || LOCAL && server.starts_with("http://127.0.0.1:")) {
            return Err(Error::Insecure);
        }
        let kind = self.known_kind(&server).unwrap_or(Kind::GitLab);
        Ok(Service { kind, server })
    }

    fn client(&self, server: &str) -> &'static str {
        [&self.github, &self.gitlab].into_iter().find(|place| place.server == server).map_or("", |place| place.client)
    }

    /// The server to ask the user about before anything goes there: none of the two services everybody
    /// uses, without an account, and not yet approved.
    pub fn unapproved(&self, server: &str) -> Result<Option<String>, Error> {
        let server = self.service(server)?.server;
        let known = self.known_kind(&server).is_some()
            || self.known().contains_key(&server)
            || self.open.lock().unwrap().contains_key(&server)
            || self.approved.lock().unwrap().contains(&server);
        Ok((!known).then_some(server))
    }

    pub fn approve(&self, server: String) {
        self.approved.lock().unwrap().insert(server);
    }

    /// The kind of the two services everybody uses.
    pub fn known_kind(&self, server: &str) -> Option<Kind> {
        match server {
            _ if server == self.github.server => Some(Kind::GitHub),
            _ if server == self.gitlab.server => Some(Kind::GitLab),
            _ => None,
        }
    }

    /// How to sign in. Of a server nobody knows, asks first whether it is a GitLab.
    pub fn ways(&self, server: &str) -> Result<Ways, Error> {
        let service = self.service(server)?;
        if self.known_kind(&service.server).is_none() {
            service.check_gitlab()?;
        }
        let Service { kind, server } = service;
        Ok(Ways { browser: !self.client(&server).is_empty(), server, kind })
    }

    fn known(&self) -> BTreeMap<String, Known> {
        let list = fs::read(&self.list).ok().filter(|_| self.vault.is_some());
        list.and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default()
    }

    /// Another window may have changed the list: only one account changes here.
    fn write_known(&self, server: &str, known: Option<Known>) -> bool {
        let mut all = self.known();
        match known {
            Some(known) => drop(all.insert(server.to_owned(), known)),
            None if all.remove(server).is_none() => return true,
            None => {}
        }
        let write = || {
            let folder = self.list.parent()?;
            fs::create_dir_all(folder).ok()?;
            let mut file = NamedTempFile::new_in(folder).ok()?;
            file.write_all(&serde_json::to_vec_pretty(&all).ok()?).ok()?;
            file.persist(&self.list).ok()
        };
        write().is_some()
    }

    pub fn all(&self) -> Vec<Account> {
        let known = self.known();
        let open = self.open.lock().unwrap();
        let passing = open.iter().filter(|(server, _)| !known.contains_key(*server));
        let account = |server: &String, kind, user: &String, remembered| Account {
            server: server.clone(),
            kind,
            user: user.clone(),
            remembered,
        };
        (known.iter().map(|(server, known)| account(server, known.kind, &known.user, true)))
            .chain(passing.map(|(server, login)| account(server, login.kind, &login.user, false)))
            .collect()
    }

    /// Kept in the keychain before anyone uses it: a renewed token has no other copy.
    fn keep(&self, server: &str, login: Login) -> Account {
        let known = Known { kind: login.kind, user: login.user.clone() };
        let secret = serde_json::to_vec(&login).unwrap_or_default();
        let remembered = self.vault.as_ref().is_some_and(|vault| vault.set(server, &secret))
            && self.write_known(server, Some(known.clone()));
        if !remembered {
            // What is left there is no longer valid.
            self.forget(server);
        }
        self.open.lock().unwrap().insert(server.to_owned(), login);
        Account { server: server.to_owned(), kind: known.kind, user: known.user, remembered }
    }

    /// True if the computer keeps nothing.
    fn forget(&self, server: &str) -> bool {
        self.vault.as_ref().is_none_or(|vault| vault.delete(server)) && self.write_known(server, None)
    }

    fn stored(&self, server: &str) -> Option<Login> {
        let secret = self.vault.as_ref().filter(|_| self.known().contains_key(server))?.get(server)?;
        serde_json::from_slice(&secret).ok()
    }

    /// The account on this server, with a token that lasts. Nothing if the user never signed in there.
    pub fn login(&self, server: &str) -> Result<Option<Login>, Error> {
        let _turn = self.turn.lock().unwrap();
        let open = self.open.lock().unwrap().get(server).cloned();
        let login = match open.or_else(|| self.stored(server)) {
            Some(login) => login,
            // The keychain is locked, or someone emptied it.
            None if self.known().contains_key(server) => return Err(Error::SignInAgain),
            None => return Ok(None),
        };
        let login = if login.ending() { self.renew(server, login)? } else { login };
        self.open.lock().unwrap().insert(server.to_owned(), login.clone());
        Ok(Some(login))
    }

    fn renew(&self, server: &str, login: Login) -> Result<Login, Error> {
        // Another window may have renewed it already.
        let newer = || self.stored(server).filter(|stored| stored.token != login.token && !stored.ending());
        if let Some(newer) = newer() {
            return Ok(newer);
        }
        let renewal = login.renewal.as_deref().ok_or(Error::SignInAgain)?;
        let service = Service { kind: login.kind, server: server.to_owned() };
        match service.renew(self.client(server), renewal) {
            Ok(mut grant) => {
                grant.renewal = grant.renewal.or(login.renewal.clone());
                let renewed = Login::new(login.kind, login.user.clone(), grant);
                self.keep(server, renewed.clone());
                Ok(renewed)
            }
            Err(Error::SignInAgain) => newer().ok_or(Error::SignInAgain),
            Err(error) => Err(error),
        }
    }

    /// The service and the account to use there.
    pub fn enter(&self, server: &str) -> Result<(Service, Login), Error> {
        let service = self.service(server)?;
        let login = self.login(&service.server)?.ok_or(Error::SignInAgain)?;
        Ok((service, login))
    }

    pub fn start_sign_in(&self, server: &str) -> Result<Code, Error> {
        let service = self.service(server)?;
        let client = self.client(&service.server);
        if client.is_empty() {
            return Err(Error::Service);
        }
        self.stop_sign_in();
        let device = service.start_sign_in(client)?;
        let minutes = device.lasts.as_secs() / 60;
        let shown = Code { code: device.code.clone(), page: device.page.clone(), minutes };
        let until = Instant::now() + device.lasts;
        *self.sign_in.lock().unwrap() = Some(SignIn { service, client, device, until });
        Ok(shown)
    }

    /// The page to open in the browser.
    pub fn sign_in_page(&self) -> Result<String, Error> {
        self.sign_in.lock().unwrap().as_ref().map(|sign_in| sign_in.device.ready.clone()).ok_or(Error::Stopped)
    }

    pub fn stop_sign_in(&self) {
        *self.sign_in.lock().unwrap() = None;
    }

    /// Waits until the user has confirmed in the browser.
    pub fn finish_sign_in(&self) -> Result<Account, Error> {
        let (service, client, device, until) = match &*self.sign_in.lock().unwrap() {
            Some(it) => (it.service.clone(), it.client, it.device.clone(), it.until),
            None => return Err(Error::Stopped),
        };
        let current = || self.sign_in.lock().unwrap().as_ref().is_some_and(|it| it.device.secret == device.secret);
        let result = (|| {
            let (mut pause, mut silences) = (device.pause, 0);
            loop {
                let next = Instant::now() + pause;
                while Instant::now() < next {
                    if !current() {
                        return Err(Error::Stopped);
                    }
                    sleep(MOMENT.min(pause));
                }
                if Instant::now() >= until {
                    return Err(Error::Expired);
                }
                match service.check_sign_in(client, &device, pause) {
                    Ok(Progress::Wait(longer)) => (pause, silences) = (longer, 0),
                    Ok(Progress::Done(grant)) => {
                        let user = service.user(&grant.token)?;
                        return Ok(Login::new(service.kind, user, grant));
                    }
                    Err(Error::Offline) if silences < SILENCES => silences += 1,
                    Err(error) => return Err(error),
                }
            }
        })();
        // Stopped while the last answer was arriving.
        if !current() {
            return Err(Error::Stopped);
        }
        self.stop_sign_in();
        let _turn = self.turn.lock().unwrap();
        result.map(|login| self.keep(&service.server, login))
    }

    pub fn key_page(&self, server: &str) -> Result<String, Error> {
        Ok(self.service(server)?.key_page())
    }

    /// A key is kept only if the server knows it.
    pub fn sign_in_with_key(&self, server: &str, key: &str) -> Result<Account, Error> {
        let service = self.service(server)?;
        let key = key.trim();
        if !is_token(key) {
            return Err(Error::BadKey);
        }
        let user = service.check_key(key)?;
        let grant = Grant { token: key.to_owned(), renewal: None, lasts: None };
        let _turn = self.turn.lock().unwrap();
        Ok(self.keep(&service.server, Login::new(service.kind, user, grant)))
    }

    /// The token leaves this computer. The service still lists it until the user removes it there.
    pub fn sign_out(&self, server: &str) -> Result<(), Error> {
        let server = self.service(server)?.server;
        let _turn = self.turn.lock().unwrap();
        self.open.lock().unwrap().remove(&server);
        let kept = self.known().contains_key(&server);
        // Without a keychain there is nothing to delete, and no way to say so.
        if self.forget(&server) || !kept { Ok(()) } else { Err(Error::Io) }
    }
}

#[cfg(test)]
pub mod tests;

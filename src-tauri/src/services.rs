//! What Postilla asks GitHub and GitLab, beyond Git itself.
//! Everything here is said to one server only: no answer can send a token elsewhere.

use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ureq::tls::{RootCerts, TlsConfig};
use ureq::{Agent, RequestExt};

use crate::project::Error;

/// Test servers and trial apps talk to this computer without a certificate. The release never does.
pub const LOCAL: bool = cfg!(any(test, debug_assertions));

const PATIENCE: Duration = Duration::from_secs(15);
const PAGE: usize = 100;
const MAX_PAGES: usize = 10;
/// Enough projects to stop looking in the next pages.
const ENOUGH: usize = 20;
/// On GitLab a "Developer" cannot send to the main line of work, unless someone changes the project.
const MAINTAINER: u8 = 40;

static AGENT: LazyLock<Agent> = LazyLock::new(|| {
    let tls = TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build();
    let config = Agent::config_builder().tls_config(tls).https_only(!LOCAL).http_status_as_error(false);
    // Each address is built here: a server that sends elsewhere does not get to choose where.
    // shortcut: a project renamed on GitHub answers so too, follow it on the same server when someone has one.
    config.max_redirects(0).user_agent("Postilla").accept("application/json").build().into()
});

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    GitHub,
    GitLab,
}

#[derive(Clone)]
pub struct Service {
    pub kind: Kind,
    /// Protocol, name and port, as in `https://github.com`.
    pub server: String,
}

/// A sign-in to confirm in the browser. Without `Debug`, like everything that holds a secret.
#[derive(Clone)]
pub struct Device {
    /// Only for the server.
    pub secret: String,
    /// The one the user copies.
    pub code: String,
    /// Where to copy it.
    pub page: String,
    /// The same page with the code already in it, when the server has one.
    pub ready: String,
    pub lasts: Duration,
    pub pause: Duration,
}

/// What the server gives at the end of a sign-in.
pub struct Grant {
    pub token: String,
    pub renewal: Option<String>,
    pub lasts: Option<u64>,
}

pub enum Progress {
    Wait(Duration),
    Done(Grant),
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Listed {
    name: String,
    /// With its owner.
    path: String,
    address: String,
    updated: String,
    private: bool,
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Projects {
    projects: Vec<Listed>,
    /// The page to ask for next, if there may be others.
    next: Option<usize>,
}

/// A user of the service, or an email address.
#[derive(Debug, PartialEq, Serialize)]
pub struct Person {
    user: Option<String>,
    name: Option<String>,
    email: Option<String>,
    #[serde(skip)]
    id: u64,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Invitation {
    /// They have to accept.
    Invited,
    /// They can already enter.
    Added,
    Already,
}

/// The kind of a body, and the body.
type Sent = (&'static str, String);

fn sent(body: Value) -> Option<Sent> {
    Some(("application/json", body.to_string()))
}

/// What the sign-in standard asks for.
fn form(fields: &[(&str, &str)]) -> Option<Sent> {
    let fields: Vec<_> = fields.iter().map(|(name, value)| format!("{name}={}", encode(value))).collect();
    Some(("application/x-www-form-urlencoded", fields.join("&")))
}

struct Answer {
    status: u16,
    scopes: Option<String>,
    body: Value,
}

impl Answer {
    fn good(&self) -> bool {
        (200..300).contains(&self.status)
    }

    fn text(&self, name: &str) -> Option<String> {
        self.body[name].as_str().filter(|text| !text.is_empty()).map(str::to_owned)
    }

    /// Everything the server says about what went wrong, to look for words in it.
    fn words(&self) -> String {
        self.body.to_string().to_lowercase()
    }

    /// When the status does not mean anything special for the request.
    fn problem(&self) -> Error {
        match self.status {
            401 => Error::SignInAgain,
            429 => Error::TooMany,
            403 if self.words().contains("rate limit") => Error::TooMany,
            status => {
                eprintln!("service: unexpected answer {status}");
                Error::Service
            }
        }
    }
}

/// A name from a server, as long as a name can be. Never for secrets nor addresses.
fn short(text: String) -> String {
    text.chars().take(255).collect()
}

/// For a part of an address.
fn encode(text: &str) -> String {
    text.bytes().fold(String::new(), |all, byte| match byte {
        b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => all + &char::from(byte).to_string(),
        _ => all + &format!("%{byte:02X}"),
    })
}

/// Tokens go in a header and in a variable for Git: one line, without spaces.
pub fn is_token(text: &str) -> bool {
    (1..=2000).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_graphic())
}

impl Service {
    fn api(&self, path: &str) -> String {
        match self.kind {
            Kind::GitHub if self.server == "https://github.com" => format!("https://api.github.com{path}"),
            Kind::GitHub => format!("{}/api/v3{path}", self.server),
            Kind::GitLab => format!("{}/api/v4{path}", self.server),
        }
    }

    fn ask(&self, method: &str, address: &str, token: &str, body: Option<Sent>) -> Result<Answer, Error> {
        self.ask_within(PATIENCE, method, address, token, body)
    }

    fn ask_within(
        &self,
        patience: Duration,
        method: &str,
        address: &str,
        token: &str,
        body: Option<Sent>,
    ) -> Result<Answer, Error> {
        let mut request = ureq::http::Request::builder().method(method).uri(address);
        if !token.is_empty() {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        if let Some((kind, _)) = body {
            request = request.header("Content-Type", kind);
        }
        let body = body.map(|(_, body)| body).unwrap_or_default();
        let request = request.body(body).map_err(|_| Error::Service)?.with_agent(&*AGENT);
        let mut request = request.configure().timeout_global(Some(patience));
        if LOCAL && address.contains("://127.0.0.1:") {
            request = request.proxy(None);
        }
        let mut answer = request.run().map_err(|error| match error {
            ureq::Error::Rustls(_) | ureq::Error::Tls(_) => Error::Untrusted,
            ureq::Error::Io(error) if error.kind() == ErrorKind::InvalidData => {
                // Otherwise it does not even speak the language of certificates.
                if error.to_string().contains("certificate") { Error::Untrusted } else { Error::Service }
            }
            ureq::Error::Io(_)
            | ureq::Error::Timeout(_)
            | ureq::Error::HostNotFound
            | ureq::Error::ConnectionFailed => Error::Offline,
            _ => Error::Service,
        })?;
        let status = answer.status().as_u16();
        let scopes = answer.headers().get("x-oauth-scopes").and_then(|value| value.to_str().ok()).map(str::to_owned);
        let body = match answer.body_mut().read_json() {
            Ok(body) => body,
            // The line fell halfway.
            Err(ureq::Error::Io(_) | ureq::Error::Timeout(_)) => return Err(Error::Offline),
            // Many answers have no text, or a page for people.
            Err(_) => Value::Null,
        };
        Ok(Answer { status, scopes, body })
    }

    /// Who owns the token, and what GitHub says the token can do.
    fn owner(&self, token: &str) -> Result<(String, Option<String>), Error> {
        let answer = self.ask("GET", &self.api("/user"), token, None)?;
        let name = answer.text(if self.kind == Kind::GitHub { "login" } else { "username" });
        let name = name.filter(|name| answer.good() && is_token(name)).map(short).ok_or_else(|| answer.problem())?;
        Ok((name, answer.scopes))
    }

    pub fn user(&self, token: &str) -> Result<String, Error> {
        self.owner(token).map(|(name, _)| name)
    }

    /// The name of who owns a key made by hand, if it can do what Postilla needs.
    pub fn check_key(&self, key: &str) -> Result<String, Error> {
        let bad = |error| if error == Error::SignInAgain { Error::BadKey } else { error };
        let (user, scopes) = self.owner(key).map_err(bad)?;
        let enough = match self.kind {
            // The newer kind of key does not say what it can do.
            Kind::GitHub => scopes.is_none_or(|all| all.split(',').any(|scope| scope.trim() == "repo")),
            Kind::GitLab => {
                let answer = self.ask("GET", &self.api("/personal_access_tokens/self"), key, None)?;
                let scopes = answer.body["scopes"].as_array().filter(|_| answer.good());
                scopes.is_none_or(|all| all.iter().any(|scope| scope == "api"))
            }
        };
        if enough { Ok(user) } else { Err(Error::BadKey) }
    }

    /// A GitLab says who can ask for its version, also to someone it does not know.
    pub fn check_gitlab(&self) -> Result<(), Error> {
        let answer = match self.ask("GET", &self.api("/version"), "", None) {
            Err(Error::Offline) if self.listens() => return Err(Error::Service),
            answer => answer?,
        };
        let speaks = answer.body["message"].is_string() || answer.body["version"].is_string();
        if matches!(answer.status, 200 | 401) && speaks { Ok(()) } else { Err(Error::Service) }
    }

    /// Whether someone is there, whatever language they speak.
    fn listens(&self) -> bool {
        let (scheme, host) = self.server.split_once("://").unwrap_or_default();
        let usual = if scheme == "http" { 80 } else { 443 };
        let (host, port) = host.split_once(':').map_or((host, usual), |(host, port)| (host, port.parse().unwrap_or(usual)));
        let places = (host, port).to_socket_addrs().into_iter().flatten();
        places.take(2).any(|place| TcpStream::connect_timeout(&place, Duration::from_secs(3)).is_ok())
    }

    pub fn key_page(&self) -> String {
        match self.kind {
            Kind::GitHub => format!("{}/settings/tokens/new?description=Postilla&scopes=repo", self.server),
            Kind::GitLab => {
                format!("{}/-/user_settings/personal_access_tokens?name=Postilla&scopes=api", self.server)
            }
        }
    }

    /// A page the server names, or `usual` if it is not one of its own.
    fn page(&self, named: Option<String>, usual: &str) -> String {
        let clean = |page: &String| page.bytes().all(|b| b.is_ascii_graphic() && !b"\"'<>\\^`{|}".contains(&b));
        let own = |page: &String| page.strip_prefix(&self.server).is_some_and(|rest| rest.starts_with('/'));
        named.filter(|page| clean(page) && own(page)).unwrap_or_else(|| usual.to_owned())
    }

    /// Asks for a code to copy in the browser. `client` says to the server which app is asking.
    pub fn start_sign_in(&self, client: &str) -> Result<Device, Error> {
        let (path, scope, page) = match self.kind {
            Kind::GitHub => ("/login/device/code", "repo", "/login/device"),
            Kind::GitLab => ("/oauth/authorize_device", "api write_repository", "/oauth/device"),
        };
        let body = form(&[("client_id", client), ("scope", scope)]);
        let answer = self.ask("POST", &format!("{}{path}", self.server), "", body)?;
        let (Some(secret), Some(code)) = (answer.text("device_code"), answer.text("user_code").map(short)) else {
            return Err(refused(&answer));
        };
        let seconds = |name: &str, usual| Duration::from_secs(answer.body[name].as_u64().unwrap_or(usual));
        let page = self.page(answer.text("verification_uri"), &format!("{}{page}", self.server));
        Ok(Device {
            ready: self.page(answer.text("verification_uri_complete"), &page),
            page,
            secret,
            code,
            lasts: seconds("expires_in", 900).min(Duration::from_secs(3600)),
            // A server cannot have the app ask without a break. The fake one of the tests answers at once.
            pause: seconds("interval", 5).clamp(
                Duration::from_secs(u64::from(!(LOCAL && self.server.starts_with("http://127.0.0.1:")))),
                Duration::from_secs(60),
            ),
        })
    }

    fn token_address(&self) -> String {
        self.server.clone() + if self.kind == Kind::GitHub { "/login/oauth/access_token" } else { "/oauth/token" }
    }

    /// Whether the user has confirmed.
    pub fn check_sign_in(&self, client: &str, device: &Device, pause: Duration) -> Result<Progress, Error> {
        let grant = "urn:ietf:params:oauth:grant-type:device_code";
        let body = form(&[("client_id", client), ("device_code", &device.secret), ("grant_type", grant)]);
        let answer = self.ask("POST", &self.token_address(), "", body)?;
        match answer.body["error"].as_str() {
            Some("authorization_pending") => Ok(Progress::Wait(pause)),
            Some("slow_down") => Ok(Progress::Wait(slower(pause, &answer.body))),
            Some("expired_token") => Err(Error::Expired),
            Some("access_denied") => Err(Error::Denied),
            _ => grant_of(&answer).map(Progress::Done).ok_or_else(|| refused(&answer)),
        }
    }

    /// A new token for one that expires. The old pair is no longer valid.
    pub fn renew(&self, client: &str, renewal: &str) -> Result<Grant, Error> {
        let body = form(&[("client_id", client), ("refresh_token", renewal), ("grant_type", "refresh_token")]);
        let answer = self.ask("POST", &self.token_address(), "", body)?;
        match grant_of(&answer) {
            Some(grant) => Ok(grant),
            None if answer.body["error"].is_string() => Err(Error::SignInAgain),
            None => Err(answer.problem()),
        }
    }

    /// The projects where the user can write, the most recent first.
    pub fn projects(&self, token: &str, query: &str, page: usize) -> Result<Projects, Error> {
        let query = query.trim().to_lowercase();
        let (started, mut found) = (Instant::now(), Projects::default());
        for page in page.max(1)..page.max(1).saturating_add(MAX_PAGES) {
            let address = self.api(&match self.kind {
                Kind::GitHub => format!("/user/repos?sort=pushed&per_page={PAGE}&page={page}"),
                Kind::GitLab => format!(
                    "/projects?membership=true&min_access_level=30&archived=false&order_by=last_activity_at\
                     &search={}&per_page={PAGE}&page={page}",
                    encode(&query)
                ),
            });
            found.next = Some(page);
            // The whole search takes the time of one request: what is missing is in the next one.
            let left = PATIENCE.saturating_sub(started.elapsed());
            let answer = match self.ask_within(left.max(Duration::from_millis(1)), "GET", &address, token, None) {
                Err(Error::Offline) if !found.projects.is_empty() || left.is_zero() => return Ok(found),
                answer => answer?,
            };
            let all = answer.body.as_array().filter(|_| answer.good()).ok_or_else(|| answer.problem())?;
            found.projects.extend(all.iter().filter_map(|item| self.listed(item, &query)));
            found.next = (all.len() == PAGE).then_some(page + 1);
            if found.next.is_none() || found.projects.len() >= ENOUGH {
                break;
            }
        }
        Ok(found)
    }

    fn listed(&self, item: &Value, query: &str) -> Option<Listed> {
        let text = |name: &str| item[name].as_str().map(str::to_owned);
        let (path, updated, private) = match self.kind {
            Kind::GitHub => {
                let path = text("full_name")?;
                let useful = item["archived"] != true && item["permissions"]["push"] == true;
                if !useful || !path.to_lowercase().contains(query) {
                    return None;
                }
                (path, text("pushed_at"), item["private"] == true)
            }
            Kind::GitLab => (text("path_with_namespace")?, text("last_activity_at"), item["visibility"] == "private"),
        };
        let (name, address) = (text("name")?, self.address(&path)?);
        let updated = short(updated.unwrap_or_default());
        Some(Listed { name: short(name), path, address, updated, private })
    }

    /// Never the address the server gives: it could lead elsewhere.
    pub fn address(&self, path: &str) -> Option<String> {
        let part = |part: &str| {
            !matches!(part, "" | "." | ".." | "-") && part.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        };
        (path.contains('/') && path.split('/').all(part)).then(|| format!("{}/{path}.git", self.server))
    }

    /// Names that the service keeps as they are: a different one would surprise.
    pub fn check_name(name: &str) -> Result<(), Error> {
        let end = |c: char| c.is_ascii_alphanumeric();
        let good = (1..=100).contains(&name.len())
            && name.chars().all(|c| end(c) || "._-".contains(c))
            && name.starts_with(end)
            && name.ends_with(end)
            && ![".git", ".atom"].iter().any(|last| name.to_lowercase().ends_with(last));
        if good { Ok(()) } else { Err(Error::BadName) }
    }

    /// A new project, empty and private. Returns its path.
    pub fn create(&self, token: &str, name: &str) -> Result<String, Error> {
        let (address, body) = match self.kind {
            Kind::GitHub => ("/user/repos", json!({ "name": name, "private": true, "auto_init": false })),
            Kind::GitLab => ("/projects", json!({ "name": name, "path": name, "visibility": "private" })),
        };
        let answer = self.ask("POST", &self.api(address), token, sent(body))?;
        if answer.good() {
            return self.private_path(&answer.body).ok_or(Error::Service);
        }
        let words = answer.words();
        match answer.status {
            400 | 422 if words.contains("already") => Err(Error::NameTaken),
            // GitHub calls "missing" what the token cannot do.
            403 | 404 if !words.contains("rate limit") => Err(Error::NoAccess),
            400 | 422 if words.contains("name") || words.contains("path") => Err(Error::BadName),
            _ => Err(answer.problem()),
        }
    }

    /// A project of `user` with this name, if it is private.
    pub fn own(&self, token: &str, user: &str, name: &str) -> Result<Option<String>, Error> {
        let address = match self.kind {
            Kind::GitHub => format!("/repos/{}/{}", encode(user), encode(name)),
            Kind::GitLab => format!("/projects/{}", encode(&format!("{user}/{name}"))),
        };
        let answer = self.ask("GET", &self.api(&address), token, None)?;
        match answer.status {
            200 => {
                let path = self.private_path(&answer.body);
                Ok(path.filter(|path| path.to_lowercase() == format!("{user}/{name}").to_lowercase()))
            }
            404 => Ok(None),
            _ => Err(answer.problem()),
        }
    }

    /// The path of a project, only if the server says that nobody else can see it.
    fn private_path(&self, project: &Value) -> Option<String> {
        let (path, private) = match self.kind {
            Kind::GitHub => ("full_name", project["private"] == true),
            Kind::GitLab => ("path_with_namespace", project["visibility"] == "private"),
        };
        let path = project[path].as_str().filter(|path| private && self.address(path).is_some());
        path.map(str::to_owned)
    }

    /// Who the user means, before giving them access.
    pub fn person(&self, token: &str, who: &str) -> Result<Person, Error> {
        let who = who.trim();
        let who = who.strip_prefix('@').unwrap_or(who);
        if let Some((name, host)) = who.split_once('@') {
            if self.kind == Kind::GitHub {
                return Err(Error::NeedUsername);
            }
            // A comma would be a list of people.
            let part = |text: &str| !text.is_empty() && !text.contains(|c: char| c.is_whitespace() || c.is_control() || ",;<>\"@".contains(c));
            if who.len() > 254 || !part(name) || !part(host) || !host.contains('.') {
                return Err(Error::NoPerson);
            }
            return Ok(Person { user: None, name: None, email: Some(who.to_owned()), id: 0 });
        }
        if who.is_empty() || who.len() > 255 || !who.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) {
            return Err(Error::NoPerson);
        }
        let address = match self.kind {
            Kind::GitHub => format!("/users/{}", encode(who)),
            Kind::GitLab => format!("/users?username={}", encode(who)),
        };
        let answer = self.ask("GET", &self.api(&address), token, None)?;
        if answer.status == 404 {
            return Err(Error::NoPerson);
        }
        if !answer.good() {
            return Err(answer.problem());
        }
        let (found, login) = match self.kind {
            // Organisations have a page like people.
            Kind::GitHub => (Some(&answer.body).filter(|body| body["type"] == "User"), "login"),
            Kind::GitLab => (answer.body.get(0), "username"),
        };
        let found = found.ok_or(Error::NoPerson)?;
        let user = found[login].as_str().filter(|user| user.eq_ignore_ascii_case(who)).ok_or(Error::Service)?;
        let name = found["name"].as_str().filter(|name| !name.is_empty()).map(str::to_owned).map(short);
        Ok(Person { user: Some(user.to_owned()), name, email: None, id: found["id"].as_u64().unwrap_or(0) })
    }

    /// Lets someone read and write the project at `path`.
    pub fn invite(&self, token: &str, me: &str, path: &str, who: &str) -> Result<Invitation, Error> {
        // It comes from the settings of the project, which someone else may have written.
        self.address(path).ok_or(Error::BadAddress)?;
        let person = self.person(token, who)?;
        if person.user.as_deref().is_some_and(|user| user.eq_ignore_ascii_case(me)) {
            return Ok(Invitation::Already);
        }
        let answer = match (self.kind, &person.user) {
            (Kind::GitHub, Some(user)) => {
                let path: Vec<_> = path.split('/').map(encode).collect();
                let address = format!("/repos/{}/collaborators/{}", path.join("/"), encode(user));
                self.ask("PUT", &self.api(&address), token, sent(json!({})))?
            }
            _ => {
                let mut body = json!({ "access_level": MAINTAINER });
                match &person.email {
                    Some(email) => body["email"] = json!(email),
                    None => body["user_id"] = json!(person.id),
                }
                self.ask("POST", &self.api(&format!("/projects/{}/invitations", encode(path))), token, sent(body))?
            }
        };
        let words = answer.words();
        let already = ["already", "inherited membership"].iter().any(|text| words.contains(text));
        match answer.status {
            204 if self.kind == Kind::GitHub => Ok(Invitation::Already),
            // GitLab says that all is well, and then in the text that it is not.
            200..300 if self.kind == Kind::GitLab && answer.body["status"] != "success" => {
                if already { Ok(Invitation::Already) } else { Err(answer.problem()) }
            }
            200..300 if self.kind == Kind::GitLab && person.email.is_none() => Ok(Invitation::Added),
            200..300 => Ok(Invitation::Invited),
            // Without the right to invite, the project may also look missing.
            403 if !words.contains("rate limit") => Err(Error::NotOwner),
            404 => Err(Error::NotOwner),
            409 | 422 if already => Ok(Invitation::Already),
            422 if words.contains("limit") || words.contains("spam") => Err(Error::TooMany),
            _ => Err(answer.problem()),
        }
    }
}

/// Before the sign-in there is nobody to sign in again: the server refuses the app.
fn refused(answer: &Answer) -> Error {
    match answer.problem() {
        Error::SignInAgain => Error::Service,
        error => error,
    }
}

fn slower(pause: Duration, answer: &Value) -> Duration {
    let named = answer["interval"].as_u64().map(Duration::from_secs).filter(|named| *named > pause);
    named.unwrap_or(pause + Duration::from_secs(5)).min(Duration::from_secs(60))
}

fn grant_of(answer: &Answer) -> Option<Grant> {
    let token = answer.text("access_token").filter(|token| answer.good() && is_token(token))?;
    let renewal = answer.text("refresh_token").filter(|token| is_token(token));
    Some(Grant { token, renewal, lasts: answer.body["expires_in"].as_u64() })
}

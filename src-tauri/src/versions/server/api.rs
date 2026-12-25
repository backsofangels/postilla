//! What GitHub and GitLab answer outside Git, as far as Postilla asks. Everything is invented and lives in memory.

use std::collections::HashMap;
use std::path::Path;

use serde_json::{Value, json};

use super::{Style, create};

const PEOPLE: [(&str, &str); 3] = [("anna", "Anna Rossi"), ("marco", "Marco Bianchi"), ("carla", "Carla Verdi")];
const PAGE: usize = 100;

pub struct Project {
    pub path: String,
    pub private: bool,
    pub archived: bool,
    pub members: Vec<String>,
}

struct Device {
    code: String,
    script: Vec<&'static str>,
    /// Who confirmed.
    user: Option<String>,
}

#[derive(Default)]
pub struct Api {
    /// Whose each token is, and what it can do.
    pub tokens: HashMap<String, (String, String)>,
    /// The renewal of each pair, with its token and its owner.
    renewals: HashMap<String, (String, String)>,
    devices: HashMap<String, Device>,
    pub projects: Vec<Project>,
    /// Who has not accepted yet, on GitHub.
    pub waiting: Vec<(String, String)>,
    /// The answers to the next questions that start so, instead of the usual ones.
    pub canned: Vec<(String, u16, Value)>,
    /// Method and address, and what came with them to say who asks.
    pub log: Vec<(String, String)>,
    /// What the next sign-in answers before the user confirms.
    pub script: Vec<&'static str>,
    /// Who confirms at once, without a browser.
    pub confirms: Option<String>,
    pub pause: u64,
    /// How long the tokens last, in seconds.
    pub lasts: u64,
    /// Everything is done, but the answer to what starts so never arrives.
    pub lost: Option<String>,
    /// The answer to what starts so takes a second.
    pub slow: Option<String>,
    /// New projects are visible to everybody, whatever was asked.
    pub public: bool,
    /// Sends everybody to the same path elsewhere.
    pub elsewhere: Option<String>,
    count: usize,
}

pub struct Request<'a> {
    pub style: Style,
    pub method: &'a str,
    pub path: &'a str,
    pub query: &'a str,
    pub token: &'a str,
    pub body: &'a [u8],
    pub root: &'a Path,
    pub server: &'a str,
}

pub enum Reply {
    Json(u16, Value),
    Page(String),
}

fn decode(text: &str) -> String {
    let bytes = text.replace('+', " ").into_bytes();
    let (mut out, mut at) = (Vec::new(), 0);
    while at < bytes.len() {
        let hex = bytes.get(at + 1..at + 3).and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
        match hex.filter(|_| bytes[at] == b'%') {
            Some(byte) => (out.push(byte), at += 3),
            None => (out.push(bytes[at]), at += 1),
        };
    }
    String::from_utf8(out).unwrap()
}

fn fields(text: &str) -> HashMap<String, String> {
    text.split('&').filter_map(|pair| pair.split_once('=')).map(|(name, value)| (decode(name), decode(value))).collect()
}

fn id_of(user: &str) -> u64 {
    PEOPLE.iter().position(|(login, _)| *login == user).unwrap() as u64 + 1
}

impl Api {
    /// A key made by hand.
    pub fn key(&mut self, key: &str, user: &str, scopes: &str) {
        self.tokens.insert(key.into(), (user.into(), scopes.into()));
    }

    pub fn add(&mut self, path: &str, members: &[&str]) {
        let members = members.iter().map(|user| user.to_string()).collect();
        self.projects.push(Project { path: path.into(), private: true, archived: false, members });
    }

    /// Whether `user` can enter. Projects made by hand in a test are not in the list, and have their own rules.
    pub fn lets_in(&self, path: &str, user: &str) -> bool {
        let project = self.projects.iter().find(|project| path.trim_start_matches('/').starts_with(&format!("{}.git/", project.path)));
        project.is_none_or(|project| project.members.iter().any(|member| member == user))
    }

    fn grant(&mut self, style: Style, user: &str) -> Value {
        self.count += 1;
        let (token, renewal) = (format!("gettone-{user}-{}", self.count), format!("rinnovo-{user}-{}", self.count));
        self.key(&token, user, if style == Style::GitHub { "repo" } else { "api" });
        self.renewals.insert(renewal.clone(), (token.clone(), user.into()));
        json!({ "access_token": token, "token_type": "bearer", "expires_in": self.lasts, "refresh_token": renewal })
    }

    fn project(&self, style: Style, project: &Project) -> Value {
        let (owner, name) = project.path.rsplit_once('/').unwrap();
        let wrong = "http://example.invalid/altrove.git";
        if style == Style::GitHub {
            json!({ "name": name, "full_name": project.path, "private": project.private, "archived": project.archived,
                "owner": { "login": owner }, "permissions": { "push": true }, "pushed_at": "2026-12-20T10:00:00Z", "clone_url": wrong })
        } else {
            json!({ "name": name, "path_with_namespace": project.path, "last_activity_at": "2026-12-20T10:00:00Z",
                "visibility": if project.private { "private" } else { "public" }, "http_url_to_repo": wrong })
        }
    }

    /// Nothing if the question is not for this part of the service.
    pub fn reply(&mut self, ask: &Request) -> Option<Reply> {
        let query = fields(ask.query);
        let github = ask.style == Style::GitHub;
        let refused = |status, error: &str| Some(Reply::Json(status, json!({ "error": error })));
        match (ask.method, ask.path) {
            ("POST", "/login/device/code" | "/oauth/authorize_device") => {
                let form = fields(std::str::from_utf8(ask.body).unwrap());
                if form["client_id"] != "postilla-prova" {
                    return refused(401, "invalid_client");
                }
                assert_eq!(form["scope"], if github { "repo" } else { "api write_repository" });
                self.count += 1;
                let (secret, code) = (format!("segreto-{}", self.count), format!("PROV-{:04}", self.count));
                let page = format!("{}/{}/device", ask.server, if github { "login" } else { "oauth" });
                let mut answer = json!({ "device_code": secret, "user_code": code, "verification_uri": page,
                    "expires_in": 900, "interval": self.pause });
                if !github {
                    answer["verification_uri_complete"] = json!(format!("{page}?user_code={code}"));
                }
                let device = Device { code, script: std::mem::take(&mut self.script), user: self.confirms.clone() };
                self.devices.insert(secret, device);
                return Some(Reply::Json(200, answer));
            }
            ("POST", "/login/oauth/access_token" | "/oauth/token") => {
                let form = fields(std::str::from_utf8(ask.body).unwrap());
                // GitHub says 200 also when something is wrong.
                let wrong = if github { 200 } else { 400 };
                if form["grant_type"] == "refresh_token" {
                    let Some((token, user)) = self.renewals.remove(&form["refresh_token"]) else {
                        return refused(wrong, if github { "bad_refresh_token" } else { "invalid_grant" });
                    };
                    self.tokens.remove(&token);
                    return Some(Reply::Json(200, self.grant(ask.style, &user)));
                }
                let Some(device) = self.devices.get_mut(&form["device_code"]) else {
                    return refused(wrong, "expired_token");
                };
                if !device.script.is_empty() {
                    return refused(wrong, device.script.remove(0));
                }
                return match device.user.clone().as_deref() {
                    Some("") => refused(wrong, "access_denied"),
                    Some(user) => {
                        self.devices.remove(&form["device_code"]);
                        Some(Reply::Json(200, self.grant(ask.style, user)))
                    }
                    None => refused(wrong, "authorization_pending"),
                };
            }
            ("GET", "/login/device" | "/oauth/device") => {
                if let (Some(code), Some(user)) = (query.get("user_code"), query.get("chi")) {
                    let device = self.devices.values_mut().find(|device| device.code == *code);
                    let known = device.map(|device| device.user = Some(user.clone())).is_some();
                    let text = if known { "Fatto. Torna in Postilla." } else { "Codice sconosciuto." };
                    return Some(Reply::Page(text.into()));
                }
                let code = query.get("user_code").filter(|code| code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
                let code = code.map_or("", |code| code);
                return Some(Reply::Page(format!(
                    "<h1>Accesso di prova</h1><form><p><label>Codice <input name=user_code value='{code}'></label></p>\
                     <button name=chi value=anna>Consenti come Anna</button> \
                     <button name=chi value=marco>Consenti come Marco</button> \
                     <button name=chi value=''>Rifiuta</button></form>"
                )));
            }
            ("GET", "/settings/tokens/new" | "/-/user_settings/personal_access_tokens") => {
                return Some(Reply::Page("<h1>Chiavi di prova</h1><p>Anna: <code>chiave-anna</code></p><p>Marco: <code>chiave-marco</code></p>".into()));
            }
            ("GET", "/inviti") => {
                if let Some((path, user)) = query.get("n").and_then(|n| n.parse().ok()).filter(|n| *n < self.waiting.len()).map(|n: usize| self.waiting.remove(n)) {
                    self.projects.iter_mut().filter(|project| project.path == path).for_each(|project| project.members.push(user.clone()));
                }
                let links = self.waiting.iter().enumerate();
                let links: String = links.map(|(n, (path, user))| format!("<p>{user}: <a href='?n={n}'>accetta {path}</a></p>")).collect();
                return Some(Reply::Page(format!("<h1>Inviti in attesa</h1>{links}")));
            }
            _ => {}
        }

        let path = ask.path.strip_prefix(if github { "/api/v3" } else { "/api/v4" })?;
        let Some((me, scopes)) = self.tokens.get(ask.token).cloned() else {
            return Some(Reply::Json(401, json!({ "message": "Bad credentials" })));
        };
        let message = |status, text: &str| Some(Reply::Json(status, json!({ "message": text })));
        let body: Value = serde_json::from_slice(ask.body).unwrap_or_default();
        let parts: Vec<_> = path.trim_start_matches('/').split('/').map(decode).collect();
        let parts: Vec<_> = parts.iter().map(String::as_str).collect();
        let person = |user: &str| PEOPLE.iter().find(|(login, _)| login.eq_ignore_ascii_case(user)).map(|(login, name)| {
            json!({ "id": id_of(login), "name": name, "type": "User", if github { "login" } else { "username" }: login })
        });
        let status = match (ask.method, &parts[..]) {
            ("GET", ["user"]) => return Some(Reply::Json(200, person(&me).unwrap())),
            ("GET", ["personal_access_tokens", "self"]) => {
                return Some(Reply::Json(200, json!({ "scopes": scopes.split(' ').collect::<Vec<_>>() })));
            }
            ("GET", ["user", "repos"] | ["projects"]) => {
                let search = query.get("search").map(String::as_str).unwrap_or_default();
                let mine = self.projects.iter().filter(|project| {
                    project.members.contains(&me) && project.path.contains(search) && (github || !project.archived)
                });
                let page: usize = query["page"].parse().unwrap();
                let all: Vec<_> = mine.map(|project| self.project(ask.style, project)).skip((page - 1) * PAGE).take(PAGE).collect();
                return Some(Reply::Json(200, json!(all)));
            }
            ("POST", ["user", "repos"] | ["projects"]) => {
                assert!(body["private"] == true || body["visibility"] == "private");
                let path = format!("{me}/{}", body["name"].as_str().unwrap());
                if self.projects.iter().any(|project| project.path == path) {
                    return if github {
                        let error = json!({ "message": "name already exists on this account", "field": "name" });
                        Some(Reply::Json(422, json!({ "message": "Repository creation failed.", "errors": [error] })))
                    } else {
                        Some(Reply::Json(400, json!({ "message": { "path": ["has already been taken"] } })))
                    };
                }
                create(ask.root, &format!("{path}.git"), "main");
                self.add(&path, &[&me]);
                let public = self.public;
                let project = self.projects.last_mut().unwrap();
                project.private = !public;
                return Some(Reply::Json(201, self.project(ask.style, self.projects.last().unwrap())));
            }
            ("GET", ["repos", owner, name]) => self.find(ask.style, &format!("{owner}/{name}"), &me),
            ("GET", ["projects", path]) => self.find(ask.style, path, &me),
            ("GET", ["users", who]) => person(who).map(|person| Reply::Json(200, person)),
            ("GET", ["users"]) => {
                return Some(Reply::Json(200, json!(person(&query["username"]).into_iter().collect::<Vec<_>>())));
            }
            ("PUT", ["repos", owner, name, "collaborators", who]) => {
                let path = format!("{owner}/{name}");
                if *owner != me {
                    return message(403, "Must have admin rights to Repository.");
                }
                let project = self.projects.iter().find(|project| project.path == path)?;
                if project.members.iter().any(|member| member == who) {
                    return Some(Reply::Json(204, Value::Null));
                }
                let invited = (path, who.to_string());
                if !self.waiting.contains(&invited) {
                    self.waiting.push(invited);
                }
                return Some(Reply::Json(201, json!({ "id": 1 })));
            }
            ("POST", ["projects", path, "invitations"]) => {
                assert_eq!(body["access_level"], 40);
                let project = self.projects.iter_mut().find(|project| project.path == *path && project.members.contains(&me))?;
                if let Some(id) = body["user_id"].as_u64() {
                    let user = PEOPLE[id as usize - 1].0.to_owned();
                    if project.members.contains(&user) {
                        let error = json!({ user: "User already exists in source" });
                        return Some(Reply::Json(201, json!({ "status": "error", "message": error })));
                    }
                    project.members.push(user);
                }
                return Some(Reply::Json(201, json!({ "status": "success" })));
            }
            _ => None,
        };
        status.or_else(|| message(404, "Not Found"))
    }

    fn find(&self, style: Style, path: &str, me: &str) -> Option<Reply> {
        let project = self.projects.iter().find(|project| project.path == path && project.members.iter().any(|user| user == me));
        project.map(|project| Reply::Json(200, self.project(style, project)))
    }
}

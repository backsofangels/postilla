//! Stands in for GitHub, GitLab and a server of the local network, for the tests only. The projects are real:
//! `git http-backend` serves them, on this computer and nowhere else.

mod api;

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::thread::{self, JoinHandle};

use tempfile::TempDir;

use crate::tools::{plain, quiet};
use api::{Api, Reply, Request};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Style {
    GitHub,
    GitLab,
    /// No sign-in, and too old to know the second version of the protocol.
    Lan,
}

pub struct Server {
    address: SocketAddr,
    folder: TempDir,
    state: Arc<State>,
    thread: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct State {
    off: AtomicBool,
    /// The next project stops halfway, then `halfway` becomes true.
    stall: AtomicBool,
    halfway: AtomicBool,
    /// Halfway, the line falls instead of waiting.
    fall: AtomicBool,
    api: Mutex<Api>,
}

/// A new empty project, on disk only.
fn create(root: &Path, path: &str, line: &str) -> PathBuf {
    let folder = root.join(path);
    fs::create_dir_all(&folder).unwrap();
    for args in [&["init", "-q", "--bare", "-b", line][..], &["config", "http.receivepack", "true"]] {
        assert!(git(&folder).args(args).status().unwrap().success());
    }
    folder
}

/// Only what these tests need: letters, numbers and `=`.
fn from_base64(text: &str) -> String {
    let value = |b: u8| b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/".iter().position(|x| *x == b);
    let bits: Vec<_> = text.bytes().filter_map(value).flat_map(|six| (0..6).rev().map(move |n| six >> n & 1)).collect();
    let bytes = bits.as_chunks::<8>().0.iter().map(|bits| bits.iter().fold(0, |byte, bit| byte << 1 | *bit as u8)).collect();
    String::from_utf8(bytes).unwrap_or_default()
}

fn git(folder: &Path) -> Command {
    let mut command = Command::new("git");
    command.envs([("GIT_CONFIG_NOSYSTEM", "1"), ("GIT_CONFIG_GLOBAL", "/dev/null")]).current_dir(plain(folder));
    quiet(&mut command);
    command
}

impl Server {
    pub fn start(style: Style) -> Self {
        Self::start_at(style, 0)
    }

    fn start_at(style: Style, port: u16) -> Self {
        let folder = TempDir::new().unwrap();
        let programs = String::from_utf8(git(folder.path()).arg("--exec-path").output().unwrap().stdout).unwrap();
        let backend = PathBuf::from(programs.trim()).join(format!("git-http-backend{}", std::env::consts::EXE_SUFFIX));
        assert!(backend.is_file(), "these tests need `git http-backend`, which this Git does not have: {backend:?}");

        let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
        let (address, state) = (listener.local_addr().unwrap(), Arc::new(State::default()));
        let (shared, root) = (state.clone(), folder.path().to_owned());
        let thread = thread::spawn(move || {
            for stream in listener.incoming() {
                if shared.off.load(SeqCst) {
                    break;
                }
                let (shared, root) = (shared.clone(), root.clone());
                thread::spawn(move || answer(stream.unwrap(), style, &root, &shared));
            }
        });
        Self { address, folder, state, thread: Some(thread) }
    }

    /// An empty project, with `line` as its main line of work. Returns its folder.
    pub fn project(&self, path: &str, line: &str) -> String {
        plain(&create(self.folder.path(), path, line)).to_string_lossy().into_owned()
    }

    /// What the service knows and does outside Git.
    pub fn api(&self) -> MutexGuard<'_, Api> {
        self.state.api.lock().unwrap()
    }

    /// `http://127.0.0.1:port`
    pub fn origin(&self) -> String {
        format!("http://{}", self.address)
    }

    pub fn address(&self, path: &str) -> String {
        format!("http://{}/{path}", self.address)
    }

    pub fn stall(&self) {
        self.state.stall.store(true, SeqCst);
    }

    pub fn fall(&self) {
        self.state.fall.store(true, SeqCst);
        self.stall();
    }

    pub fn halfway(&self) -> bool {
        self.state.halfway.load(SeqCst)
    }

    /// From now on nobody listens at this address.
    pub fn turn_off(&mut self) {
        if let Some(thread) = self.thread.take() {
            self.state.off.store(true, SeqCst);
            let _ = TcpStream::connect(self.address);
            thread.join().unwrap();
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.turn_off();
    }
}

fn answer(mut stream: TcpStream, style: Style, root: &Path, state: &State) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut lines = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        if line.trim_end().is_empty() {
            break;
        }
        lines.push(line.trim_end().to_owned());
    }
    let mut request = lines[0].split(' ');
    let (method, target) = (request.next().unwrap(), request.next().unwrap());
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let headers: HashMap<_, _> =
        lines[1..].iter().filter_map(|l| l.split_once(": ")).map(|(name, value)| (name.to_lowercase(), value)).collect();
    let header = |name: &str| headers.get(name).copied().unwrap_or_default();
    assert_eq!(header("transfer-encoding"), "", "this server reads only small projects");
    let mut body = vec![0; header("content-length").parse().unwrap_or(0)];
    reader.read_exact(&mut body).unwrap();

    let mut send = |status: &str, more: &str, body: &[u8]| {
        let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{more}\r\n", body.len());
        let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(body));
    };
    if path.starts_with("/pagina") {
        return send("200 OK", "Content-Type: text/html\r\n", b"<!DOCTYPE html>\n<html>\n</html>\n");
    }
    if path.starts_with("/compatta") {
        return send("200 OK", "Content-Type: text/html\r\n", b"<!DOCTYPE html><html></html>");
    }
    if path.starts_with("/privata") {
        return send("302 Found", "Location: /pagina\r\n", b"");
    }
    let authorization = header("authorization");
    let user = {
        let mut api = state.api.lock().unwrap();
        api.log.push((format!("{method} {target}"), authorization.to_owned()));
        if let Some(elsewhere) = &api.elsewhere {
            return send("302 Found", &format!("Location: {elsewhere}{target}\r\n"), b"");
        }
        let question = format!("{method} {path}");
        let json = "Content-Type: application/json\r\n";
        if let Some(at) = api.canned.iter().position(|(start, ..)| question.starts_with(start)) {
            let (_, status, answer) = api.canned.remove(at);
            return send(&format!("{status} Canned"), json, answer.to_string().as_bytes());
        }
        let server = format!("http://{}", header("host"));
        let token = authorization.strip_prefix("Bearer ").unwrap_or_default();
        let ask = Request { style, method, path, query, token, body: &body, root, server: &server };
        let reply = if style == Style::Lan { None } else { api.reply(&ask) };
        if api.slow.as_ref().is_some_and(|start| question.starts_with(start)) {
            api.slow = None;
            thread::sleep(std::time::Duration::from_secs(1));
        }
        if reply.is_some() && api.lost.as_ref().is_some_and(|start| question.starts_with(start)) {
            api.lost = None;
            return;
        }
        match reply {
            Some(Reply::Json(status, answer)) => {
                let text = if status == 204 { String::new() } else { answer.to_string() };
                let scopes = api.tokens.get(token).filter(|_| style == Style::GitHub).map(|(_, scopes)| scopes.replace(' ', ", "));
                let scopes = scopes.map(|scopes| format!("X-OAuth-Scopes: {scopes}\r\n")).unwrap_or_default();
                return send(&format!("{status} Answer"), &format!("{json}{scopes}"), text.as_bytes());
            }
            Some(Reply::Page(text)) => {
                let text = format!("<!DOCTYPE html><meta charset=utf-8><title>Prova</title>{text}");
                return send("200 OK", "Content-Type: text/html\r\n", text.as_bytes());
            }
            None => {}
        }
        let login = from_base64(authorization.strip_prefix("Basic ").unwrap_or_default());
        let (name, password) = login.split_once(':').unwrap_or_default();
        let user = match password {
            "segreta" => name.to_owned(),
            token => api.tokens.get(token).map(|(user, _)| user.clone()).unwrap_or_default(),
        };
        if style != Style::Lan && !user.is_empty() && !api.lets_in(path, &user) {
            // As for `carla` here below.
            "carla".to_owned()
        } else {
            user
        }
    };
    let user = &*user;
    match (style, user) {
        (Style::GitHub, "") => {
            return send("401 Unauthorized", "WWW-Authenticate: Basic realm=\"GitHub\"\r\n", b"Repository not found.\n");
        }
        (Style::GitHub, "carla") => return send("404 Not Found", "Content-Type: text/plain\r\n", b"Repository not found.\n"),
        (Style::GitLab, "") => {
            let access = "WWW-Authenticate: Basic realm=\"GitLab\"\r\nContent-Type: text/plain\r\n";
            return send("401 Unauthorized", access, b"HTTP Basic: Access denied\n");
        }
        (Style::GitLab, "carla") => {
            let words = b"You are not allowed to download code from this project.\n";
            return send("403 Forbidden", "Content-Type: text/plain\r\n", words);
        }
        _ => {}
    }

    let mut backend = git(root);
    backend
        .arg("http-backend")
        .env("GIT_PROJECT_ROOT", plain(root))
        .envs([("GIT_HTTP_EXPORT_ALL", "1"), ("REQUEST_METHOD", method), ("PATH_INFO", path), ("QUERY_STRING", query)])
        .env("CONTENT_TYPE", header("content-type"))
        .env("CONTENT_LENGTH", body.len().to_string())
        .env("HTTP_CONTENT_ENCODING", header("content-encoding"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    if style != Style::Lan {
        backend.env("GIT_PROTOCOL", header("git-protocol")).env("REMOTE_USER", user);
    }
    let mut child = backend.spawn().unwrap();
    child.stdin.take().unwrap().write_all(&body).unwrap();
    let output = child.wait_with_output().unwrap().stdout;
    let end = output.windows(4).position(|w| w == b"\r\n\r\n").expect("an answer from git http-backend");
    let (head, body) = (String::from_utf8_lossy(&output[..end]).into_owned() + "\r\n", &output[end + 4..]);
    let status = head.lines().find_map(|line| line.strip_prefix("Status: ")).unwrap_or("200 OK").to_owned();

    if body.windows(4).any(|w| w == b"PACK") && state.stall.swap(false, SeqCst) {
        let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n{head}\r\n", body.len());
        stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(&body[..body.len() / 2])).unwrap();
        state.halfway.store(true, SeqCst);
        if !state.fall.load(SeqCst) {
            // Until the other side goes away.
            let _ = reader.read(&mut [0]);
        }
        return;
    }
    send(&status, &head, body);
}

#[cfg(test)]
mod tests {
    use super::super::tests::Project;
    use super::*;

    /// Not a test: three servers for someone who tries the app by hand, until they stop it. See `POSTILLA_FAKE`.
    /// Without `POSTILLA_FAKE_PORT` it ends at once.
    #[test]
    #[ignore = "serves someone who tries the app by hand"]
    fn serves_a_trial() {
        let Ok(port) = std::env::var("POSTILLA_FAKE_PORT") else { return };
        let port: u16 = port.parse().expect("a port in POSTILLA_FAKE_PORT");
        let article = Project::started();
        article.write("main.tex", "\\documentclass{article}\n\\begin{document}\nUna prova condivisa.\n\\end{document}\n");
        article.save("Articolo di prova");
        let servers = [Style::GitHub, Style::GitLab, Style::Lan].map(|style| {
            let server = Server::start_at(style, port + style as u16);
            let group = ["anna", "gruppo/sotto", "lan"][style as usize];
            for (name, members) in [("articolo", &["anna", "marco"][..]), ("vuoto", &["anna"])] {
                let folder = server.project(&format!("{group}/{name}.git"), "main");
                if name == "articolo" {
                    article.git(&["push", "-q", &folder, "main"]);
                }
                server.api().add(&format!("{group}/{name}"), members);
            }
            let mut api = server.api();
            (api.pause, api.lasts) = (2, 7200);
            for user in ["anna", "marco"] {
                api.key(&format!("chiave-{user}"), user, "repo api");
            }
            drop(api);
            println!("{style:?}: {}", server.origin());
            server
        });
        println!("POSTILLA_FAKE=\"{} {}\"", servers[0].origin(), servers[1].origin());
        loop {
            thread::park();
        }
    }
}

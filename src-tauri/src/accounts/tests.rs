use std::collections::HashMap;
use std::fmt::Debug;
use std::marker::PhantomData;
use std::sync::Arc;
use std::thread;

use serde_json::{Value, json};
use tempfile::TempDir;

use super::*;
use crate::services::Invitation;
use crate::versions::server::{Server, Style};

type Secrets = HashMap<String, Vec<u8>>;

/// A keychain in memory, or a computer without one: these tests never open the real one.
#[derive(Clone, Default)]
struct Drawer(Arc<Mutex<Option<Secrets>>>);

impl Drawer {
    fn working() -> Self {
        Self(Arc::new(Mutex::new(Some(HashMap::new()))))
    }

    fn text(&self, server: &str) -> String {
        String::from_utf8(self.get(server).unwrap_or_default()).unwrap()
    }
}

impl Vault for Drawer {
    fn get(&self, server: &str) -> Option<Vec<u8>> {
        self.0.lock().unwrap().as_ref()?.get(server).cloned()
    }

    fn set(&self, server: &str, secret: &[u8]) -> bool {
        let mut inside = self.0.lock().unwrap();
        inside.as_mut().map(|all| all.insert(server.to_owned(), secret.to_owned())).is_some()
    }

    fn delete(&self, server: &str) -> bool {
        self.0.lock().unwrap().as_mut().map(|all| all.remove(server)).is_some()
    }
}

struct World {
    github: Server,
    gitlab: Server,
    drawer: Drawer,
    folder: TempDir,
}

impl World {
    fn new(drawer: Drawer) -> Self {
        let (github, gitlab) = services();
        Self { github, gitlab, drawer, folder: TempDir::new().unwrap() }
    }

    /// Postilla, opened once more on the same computer.
    fn window(&self) -> Accounts {
        let list = self.folder.path().join("conti/accounts.json");
        let accounts = Accounts::pretend(&self.github.origin(), &self.gitlab.origin());
        Accounts { vault: Some(Box::new(self.drawer.clone())), list, ..accounts }
    }

    fn list(&self) -> String {
        fs::read_to_string(self.folder.path().join("conti/accounts.json")).unwrap_or_default()
    }
}

/// The two services, where Anna and Marco have a key.
pub fn services() -> (Server, Server) {
    let pair = [Style::GitHub, Style::GitLab].map(|style| {
        let server = Server::start(style);
        server.api().lasts = 7200;
        for user in ["anna", "marco"] {
            server.api().key(&format!("chiave-{user}"), user, "repo api");
        }
        server
    });
    pair.into()
}

/// Someone who has signed in to both services.
pub fn signed_in(user: &str, github: &Server, gitlab: &Server) -> Accounts {
    let accounts = Accounts::pretend(&github.origin(), &gitlab.origin());
    for server in ["github.com", "gitlab.com"] {
        accounts.sign_in_with_key(server, &format!("chiave-{user}")).unwrap();
    }
    accounts
}

fn sign_in(accounts: &Accounts, server: &Server, script: &[&'static str], user: Option<&str>) -> Result<Account, Error> {
    server.api().script = script.to_vec();
    server.api().confirms = user.map(str::to_owned);
    accounts.start_sign_in(&server.origin())?;
    accounts.finish_sign_in()
}

fn count(server: &Server, start: &str) -> usize {
    server.api().log.iter().filter(|(question, _)| question.starts_with(start)).count()
}

const RENEWAL: [&str; 2] = ["POST /login/oauth/access_token", "POST /oauth/token"];

#[test]
fn signs_in_with_the_browser_and_remembers() {
    let world = World::new(Drawer::working());
    let window = world.window();
    for (name, server, kind) in [("github.com", &world.github, Kind::GitHub), ("gitlab.com", &world.gitlab, Kind::GitLab)] {
        let origin = server.origin();
        assert_eq!(window.ways(name), Ok(Ways { server: origin.clone(), kind, browser: true }));
        let account = Account { server: origin.clone(), kind, user: "anna".into(), remembered: true };
        assert_eq!(sign_in(&window, server, &["authorization_pending"; 2], Some("anna")).as_ref(), Ok(&account));
        // The keychain holds the token, the normal file does not.
        assert!(world.drawer.text(&origin).contains("gettone-anna"));
        assert!(world.list().contains(&origin) && !world.list().contains("gettone"), "{}", world.list());
        assert!(world.window().all().contains(&account));
        assert!(world.window().login(&origin).unwrap().is_some_and(|login| login.token.contains("gettone-anna")));

        window.sign_out(name).unwrap();
        assert_eq!(world.drawer.text(&origin), "");
        assert!(!world.list().contains(&origin));
        for window in [&window, &world.window()] {
            assert!(window.login(&origin).unwrap().is_none());
            assert_eq!(window.enter(name).err(), Some(Error::SignInAgain));
        }
    }
    assert_eq!(window.all(), []);
}

#[test]
fn tells_a_gitlab_from_another_server() {
    let world = World::new(Drawer::working());
    let window = world.window();
    let mut own = Server::start(Style::GitLab);
    let ways = Ways { server: own.origin(), kind: Kind::GitLab, browser: false };
    assert_eq!(window.ways(&own.origin()), Ok(ways));
    assert_eq!(window.ways(&Server::start(Style::Lan).origin()), Err(Error::Service));
    for (status, answer) in [(200, Value::Null), (401, Value::Null), (302, Value::Null), (500, json!({ "message": "x" }))] {
        own.api().canned = vec![("GET /api/v4/version".into(), status, answer)];
        assert_eq!(window.ways(&own.origin()), Err(Error::Service), "{status}");
    }
    // Written without `http://`, as people do: the server is there, but does not speak so.
    assert_eq!(window.ways(own.origin().trim_start_matches("http://")), Err(Error::Service));
    let mute = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let place = mute.local_addr().unwrap();
    thread::spawn(move || mute.incoming().for_each(drop));
    assert_eq!(window.ways(&format!("http://{place}")), Err(Error::Service));
    own.turn_off();
    assert_eq!(window.ways(&own.origin()), Err(Error::Offline));
    // The usual two are not asked.
    assert_eq!((world.github.api().log.len(), world.gitlab.api().log.len()), (0, 0));
    assert!(window.ways("github.com").is_ok() && window.ways("gitlab.com").is_ok());
    assert_eq!((world.github.api().log.len(), world.gitlab.api().log.len()), (0, 0));
}

#[test]
fn says_how_a_sign_in_ended() {
    let mut world = World::new(Drawer::working());
    let window = world.window();
    for server in [&world.github, &world.gitlab] {
        assert_eq!(sign_in(&window, server, &[], Some("")), Err(Error::Denied));
        assert_eq!(sign_in(&window, server, &["authorization_pending", "expired_token"], Some("anna")), Err(Error::Expired));
        server.api().canned = vec![("POST /".into(), 500, Value::Null)];
        assert_eq!(sign_in(&window, server, &[], None), Err(Error::Service));
        // The app is not registered there.
        server.api().canned = vec![("POST /".into(), 401, json!({ "error": "invalid_client" }))];
        assert_eq!(sign_in(&window, server, &[], None), Err(Error::Service));
    }
    assert_eq!(window.finish_sign_in(), Err(Error::Stopped));
    assert_eq!(window.sign_in_page(), Err(Error::Stopped));

    // The user changes their mind, also while the app waits.
    world.github.api().confirms = None;
    world.github.api().pause = 60;
    window.start_sign_in("github.com").unwrap();
    thread::scope(|scope| {
        let run = scope.spawn(|| window.finish_sign_in());
        sleep(MOMENT);
        window.stop_sign_in();
        assert_eq!(run.join().unwrap(), Err(Error::Stopped));
    });

    // The server says to slow down, and how much.
    world.gitlab.api().canned = vec![("POST /oauth/token".into(), 400, json!({ "error": "slow_down", "interval": 1 }))];
    let started = Instant::now();
    assert!(sign_in(&window, &world.gitlab, &[], Some("marco")).is_ok());
    assert!(started.elapsed() >= Duration::from_secs(1));

    world.gitlab.turn_off();
    assert_eq!(window.start_sign_in("gitlab.com"), Err(Error::Offline));
    assert!(window.all().iter().all(|account| account.server != world.github.origin()));
}

#[test]
fn opens_only_pages_of_the_server() {
    let world = World::new(Drawer::working());
    let window = world.window();
    let origin = world.gitlab.origin();
    let shown = window.start_sign_in("gitlab.com").unwrap();
    assert_eq!((shown.page, shown.minutes), (format!("{origin}/oauth/device"), 15));
    assert_eq!(window.sign_in_page(), Ok(format!("{origin}/oauth/device?user_code={}", shown.code)));
    for page in ["https://example.invalid/device", &format!("{origin}.example.invalid/x"), &format!("{origin}/a\" & calc"), "file:///c:/x"] {
        let answer = json!({ "device_code": "a", "user_code": "b", "verification_uri": page, "verification_uri_complete": page });
        world.gitlab.api().canned = vec![("POST /oauth/authorize_device".into(), 200, answer)];
        assert_eq!(window.start_sign_in("gitlab.com").unwrap().page, format!("{origin}/oauth/device"), "{page}");
        assert_eq!(window.sign_in_page(), Ok(format!("{origin}/oauth/device")));
    }
    assert!(window.key_page("gitlab.com").unwrap().starts_with(&format!("{origin}/-/user_settings/")));
    let real = Accounts::default();
    assert_eq!(real.key_page("github.com").unwrap(), "https://github.com/settings/tokens/new?description=Postilla&scopes=repo");
}

#[test]
fn keeps_a_key_only_if_the_server_knows_it() {
    let world = World::new(Drawer::working());
    let window = world.window();
    for server in [&world.github, &world.gitlab] {
        let origin = server.origin();
        server.api().key("solo-lettura", "anna", "read_user");
        for key in ["sbagliata", "solo-lettura", "", "due parole", "a\r\nX: y", "perché"] {
            assert_eq!(window.sign_in_with_key(&origin, key), Err(Error::BadKey), "{key}");
        }
        server.api().canned = vec![("GET /api".into(), 500, Value::Null)];
        assert_eq!(window.sign_in_with_key(&origin, "chiave-anna"), Err(Error::Service));
        assert_eq!((window.all(), world.drawer.text(&origin), world.list()), (vec![], String::new(), String::new()));
    }
    for server in [&world.github, &world.gitlab] {
        assert_eq!(window.sign_in_with_key(&server.origin(), " chiave-anna\n").unwrap().user, "anna");
        assert!(world.window().login(&server.origin()).unwrap().is_some_and(|login| login.token == "chiave-anna"));
    }
}

#[test]
fn works_without_a_keychain() {
    let world = World::new(Drawer::default());
    let window = world.window();
    let account = window.sign_in_with_key("github.com", "chiave-anna").unwrap();
    assert!(!account.remembered);
    assert_eq!(window.all(), [account]);
    assert!(window.enter("github.com").is_ok());
    assert!(!world.list().contains("anna"));
    assert_eq!(world.window().all(), []);
    window.sign_out("github.com").unwrap();
    assert_eq!(window.all(), []);
}

#[test]
fn renews_once_for_two_requests_together() {
    let world = World::new(Drawer::working());
    for (server, renewal) in [&world.github, &world.gitlab].into_iter().zip(RENEWAL) {
        let (window, other) = (world.window(), world.window());
        let origin = server.origin();
        // It ends at once.
        server.api().lasts = 1;
        sign_in(&window, server, &[], Some("anna")).unwrap();
        let old = world.drawer.text(&origin);
        // The other window has read the first pair too.
        other.open.lock().unwrap().insert(origin.clone(), serde_json::from_str(&old).unwrap());
        server.api().lasts = 7200;
        let before = count(server, renewal);
        let tokens: Vec<_> = thread::scope(|scope| {
            let runs = [0; 2].map(|_| scope.spawn(|| window.login(&origin).unwrap().unwrap().token));
            runs.into_iter().map(|run| run.join().unwrap()).collect()
        });
        assert_eq!(count(server, renewal) - before, 1);
        assert_eq!(tokens[0], tokens[1]);
        assert!(!old.contains(&tokens[0]) && world.drawer.text(&origin).contains(&tokens[0]));
        assert!(server.api().tokens.contains_key(&tokens[0]));
        // A second renewal with the first pair would sign the user out.
        assert_eq!(other.login(&origin).unwrap().unwrap().token, tokens[0]);
        assert_eq!(count(server, renewal) - before, 1);
    }
}

#[test]
fn asks_to_sign_in_again_when_a_renewal_is_refused() {
    let world = World::new(Drawer::working());
    for (server, renewal) in [&world.github, &world.gitlab].into_iter().zip(RENEWAL) {
        let window = world.window();
        let origin = server.origin();
        server.api().lasts = 1;
        sign_in(&window, server, &[], Some("anna")).unwrap();
        // The server is busy: the pair is still good.
        server.api().canned = vec![(renewal.into(), 503, Value::Null)];
        assert_eq!(window.login(&origin).err(), Some(Error::Service));
        server.api().canned = vec![(renewal.into(), 400, json!({ "error": "invalid_grant" }))];
        assert_eq!(window.login(&origin).err(), Some(Error::SignInAgain));
        assert_eq!(window.all().iter().filter(|account| account.server == origin).count(), 1);
        server.api().lasts = 7200;
        assert!(window.login(&origin).unwrap().is_some());
    }
    // A pair without a renewal, as GitLab may give.
    let window = world.window();
    let origin = world.gitlab.origin();
    let grant = Grant { token: "gettone".into(), renewal: None, lasts: Some(1) };
    window.keep(&origin, Login::new(Kind::GitLab, "anna".into(), grant));
    assert_eq!(window.login(&origin).err(), Some(Error::SignInAgain));
}

#[test]
fn a_token_never_goes_to_another_server() {
    let world = World::new(Drawer::working());
    let window = signed_in("anna", &world.github, &world.gitlab);
    for (server, other) in [(&world.github, &world.gitlab), (&world.gitlab, &world.github)] {
        let (service, login) = window.enter(&server.origin()).unwrap();
        other.api().log.clear();
        server.api().elsewhere = Some(other.origin());
        assert_eq!(service.projects(&login.token, "", 1), Err(Error::Service));
        assert_eq!(service.create(&login.token, "articolo"), Err(Error::Service));
        assert_eq!(service.person(&login.token, "marco"), Err(Error::Service));
        assert_eq!(window.sign_in_with_key(&server.origin(), "chiave-anna"), Err(Error::Service));
        assert_eq!(window.start_sign_in(&server.origin()), Err(Error::Service));
        assert_eq!(other.api().log, []);
        server.api().elsewhere = None;
    }
}

#[test]
fn understands_the_servers_people_write() {
    let real = Accounts::default();
    for (text, expected) in [
        ("github.com", Ok("https://github.com")),
        (" https://www.GitHub.com/anna/articolo ", Ok("https://github.com")),
        ("gitlab.com", Ok("https://gitlab.com")),
        ("gitlab.uni.it/", Ok("https://gitlab.uni.it")),
        ("https://anna:segreta@GitLab.uni.it:8443/gruppo", Ok("https://gitlab.uni.it:8443")),
        ("http://gitlab.uni.it", Err(Error::Insecure)),
        ("http://192.168.1.10:3000", Err(Error::Insecure)),
        ("http://127.0.0.1.example.invalid", Err(Error::Insecure)),
        ("git@github.com:anna/articolo", Err(Error::BadAddress)),
        ("ssh://git@server", Err(Error::BadAddress)),
        ("file:///srv", Err(Error::BadAddress)),
        ("ciao", Err(Error::BadAddress)),
        ("", Err(Error::BadAddress)),
    ] {
        let found = real.service(text).map(|service| service.server);
        assert_eq!(found, expected.map(str::to_owned), "{text}");
    }
    assert_eq!(real.service("github.com").unwrap().kind, Kind::GitHub);
    assert_eq!(real.service("gitlab.uni.it").unwrap().kind, Kind::GitLab);

    let place = |address| whereabouts(address).map(|(server, path)| format!("{server} {path}"));
    for address in ["https://github.com/anna/articolo.git", "git@github.com:anna/articolo.git", "ssh://git@github.com:22/anna/articolo"] {
        assert_eq!(place(address).as_deref(), Some("https://github.com anna/articolo"));
    }
    assert_eq!(place("http://server:3000/gruppo/sotto/articolo.git").as_deref(), Some("http://server:3000 gruppo/sotto/articolo"));
    assert_eq!((place("/srv/articolo.git"), place("http://server/articolo.git")), (None, None));
}

fn paths(found: &Value) -> Vec<&str> {
    found["projects"].as_array().unwrap().iter().map(|project| project["path"].as_str().unwrap()).collect()
}

#[test]
fn lists_the_projects_a_page_at_a_time() {
    let world = World::new(Drawer::working());
    let window = signed_in("anna", &world.github, &world.gitlab);
    for server in [&world.github, &world.gitlab] {
        let (service, login) = window.enter(&server.origin()).unwrap();
        let ask = |query: &str, page| serde_json::to_value(service.projects(&login.token, query, page).unwrap()).unwrap();
        assert_eq!(ask("", 1), json!({ "projects": [], "next": null }));
        for n in 0..250 {
            server.api().add(&format!("anna/prova-{n:03}"), &["anna"]);
        }
        server.api().add("marco/segreto", &["marco"]);
        server.api().add("marco/articolo", &["anna", "marco"]);
        server.api().projects.last_mut().unwrap().private = false;
        server.api().add("anna/vecchio", &["anna"]);
        server.api().projects.last_mut().unwrap().archived = true;

        let first = ask("", 1);
        assert_eq!((paths(&first).len(), &first["next"]), (100, &json!(2)));
        assert_eq!(ask("", 3)["next"], json!(null));
        // On another page, and never at the address the server gives.
        let found = ask("Articolo", 1);
        let address = format!("{}/marco/articolo.git", server.origin());
        let expected = json!({ "name": "articolo", "path": "marco/articolo", "address": address,
            "updated": "2026-12-20T10:00:00Z", "private": false });
        assert_eq!(found, json!({ "projects": [expected], "next": null }));
        assert!(paths(&ask("vecchio", 1)).is_empty());

        server.api().canned = vec![("GET /api".into(), 401, json!({ "message": "Bad credentials" }))];
        assert_eq!(service.projects(&login.token, "", 1), Err(Error::SignInAgain));
        server.api().canned = vec![("GET /api".into(), 403, json!({ "message": "API rate limit exceeded" }))];
        assert_eq!(service.projects(&login.token, "", 1), Err(Error::TooMany));
    }
}

#[test]
fn invites_with_every_outcome() {
    let world = World::new(Drawer::working());
    let window = signed_in("anna", &world.github, &world.gitlab);
    let marco = signed_in("marco", &world.github, &world.gitlab);
    for server in [&world.github, &world.gitlab] {
        server.api().add("anna/articolo", &["anna"]);
        let github = server.origin() == world.github.origin();
        let (service, login) = window.enter(&server.origin()).unwrap();
        let person = |who: &str| service.person(&login.token, who).map(|person| serde_json::to_value(person).unwrap());
        let marco_himself = json!({ "user": "marco", "name": "Marco Bianchi", "email": null });
        assert_eq!(person(" @Marco "), Ok(marco_himself));
        for who in ["nessuno", "", "due parole", "../anna", "marco?x=1"] {
            assert_eq!(person(who), Err(Error::NoPerson), "{who}");
        }

        let invite = |who: &str| service.invite(&login.token, &login.user, "anna/articolo", who);
        let start = if github { "PUT /api" } else { "POST /api" };
        let answers = |status, body: Value| {
            server.api().canned = vec![(start.into(), status, body)];
            invite("marco")
        };
        assert_eq!(answers(403, json!({ "message": "Forbidden" })), Err(Error::NotOwner));
        assert_eq!(answers(404, json!({ "message": "Not Found" })), Err(Error::NotOwner));
        assert_eq!(answers(403, json!({ "message": "You have exceeded a secondary rate limit" })), Err(Error::TooMany));
        assert_eq!(answers(429, Value::Null), Err(Error::TooMany));
        assert_eq!(answers(401, Value::Null), Err(Error::SignInAgain));
        assert_eq!(answers(500, Value::Null), Err(Error::Service));
        assert_eq!(answers(302, Value::Null), Err(Error::Service));

        assert_eq!(invite("nessuno"), Err(Error::NoPerson));
        assert_eq!(invite("anna"), Ok(Invitation::Already));
        let calls = count(server, start);
        if github {
            assert_eq!(invite("marco@example.org"), Err(Error::NeedUsername));
            assert_eq!(count(server, start), calls);
            assert_eq!(invite("marco"), Ok(Invitation::Invited));
            // Twice, before he accepts.
            assert_eq!(invite("marco"), Ok(Invitation::Invited));
            server.api().projects[0].members.push("marco".into());
            assert_eq!(answers(422, json!({ "message": "Validation Failed: invitations limit" })), Err(Error::TooMany));
        } else {
            for who in ["marco@example", "a@b.it,c@d.it", "@@x.it", "a b@c.it"] {
                assert_eq!(invite(who), Err(Error::NoPerson), "{who}");
            }
            assert_eq!(count(server, start), calls);
            assert_eq!(invite("nuovo@example.org"), Ok(Invitation::Invited));
            // Everything is well for HTTP, not for GitLab.
            let refused = |text: &str| json!({ "status": "error", "message": { "marco": text } });
            assert_eq!(answers(201, refused("Access level is not included in the list")), Err(Error::Service));
            assert_eq!(answers(201, refused("Invite email has already been taken")), Ok(Invitation::Already));
            assert_eq!(answers(201, Value::Null), Err(Error::Service));
            assert_eq!(invite("marco"), Ok(Invitation::Added));
        }
        assert_eq!(invite("marco"), Ok(Invitation::Already));
        if github {
            let (service, login) = marco.enter("github.com").unwrap();
            assert_eq!(service.invite(&login.token, "marco", "anna/articolo", "carla"), Err(Error::NotOwner));
        }
    }
}

struct Probe<T>(PhantomData<T>);

trait Silent {
    const SPEAKS: bool = false;
}

impl<T> Silent for Probe<T> {}

impl<T: Debug> Probe<T> {
    const SPEAKS: bool = true;
}

#[test]
fn what_holds_a_secret_cannot_be_printed() {
    let speaks = [Probe::<Login>::SPEAKS, Probe::<Grant>::SPEAKS, Probe::<Device>::SPEAKS, Probe::<Accounts>::SPEAKS];
    assert_eq!((Probe::<Account>::SPEAKS, speaks), (true, [false; 4]));
}

#[test]
fn another_server_needs_a_yes_once() {
    let accounts = Accounts::default();
    assert_eq!(accounts.unapproved("github.com"), Ok(None));
    assert_eq!(accounts.unapproved("gitlab.com"), Ok(None));
    let server = accounts.unapproved("Git.Example.invalid").unwrap().unwrap();
    assert_eq!(server, "https://git.example.invalid");
    accounts.approve(server);
    assert_eq!(accounts.unapproved("git.example.invalid/a/b"), Ok(None));
}

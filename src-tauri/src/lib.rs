mod accounts;
mod comments;
mod compile;
mod files;
mod project;
mod search;
// Built for tests everywhere, so that Linux checks the pure part too.
#[cfg(any(windows, test))]
mod spelling;
mod services;
mod symbols;
mod synctex;
mod templates;
mod tools;
mod update;
mod versions;

use std::env::consts;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use accounts::{Account, Accounts, Code, Keychain, Ways};
use comments::{Comments, Message};
use compile::{Allowed, Compiler, Outcome, Source};
use project::{Entry, Error};
use search::{Found, LastReplacement, Replaced};
use services::{Invitation, Person, Projects};
use symbols::Symbols;
use synctex::Place;
use templates::{Language, Template};
use tools::Installable;
use tauri::ipc::Response;
use tauri::plugin::{self, TauriPlugin};
use tauri::{AppHandle, Manager, RunEvent, State, WebviewWindow, Wry};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
use versions::{
    Author, Change, Comparison, Downloads, Others, Proposal, Repository, Resolution, Sharing, Status, Synced, Version,
    Versions,
};

/// The open project folder. Only the folder dialog can change it, or a project just downloaded or created
/// in a new folder, so the web side cannot reach files the user did not choose. With it, whether the user said that
/// it may run code, which the web side cannot say in their place. A sync that changes files takes that back.
#[derive(Default)]
struct Root(Mutex<Option<OpenFolder>>);

#[derive(Clone)]
struct OpenFolder {
    path: PathBuf,
    trusted: bool,
    /// Whether the user started something with Git here. Until then Git does not run on its own:
    /// the settings of a received folder can have it contact a server just by reading them.
    git: bool,
}

impl Root {
    fn get(&self) -> Result<PathBuf, Error> {
        self.current().map(|(folder, _)| folder)
    }

    /// The folder and whether it is trusted, as they are in the same instant.
    fn current(&self) -> Result<(PathBuf, bool), Error> {
        let open = self.0.lock().unwrap().clone().ok_or(Error::Missing)?;
        Ok((open.path, open.trusted))
    }

    /// The folder, if Git may run in it without the user asking.
    fn with_git(&self) -> Result<Option<PathBuf>, Error> {
        let open = self.0.lock().unwrap().clone().ok_or(Error::Missing)?;
        Ok(open.git.then_some(open.path))
    }

    fn allow_git(&self, folder: &Path) {
        if let Some(open) = self.0.lock().unwrap().as_mut().filter(|open| open.path == folder) {
            open.git = true;
        }
    }

    /// False if `folder` is no longer the open one.
    fn trust(&self, folder: &Path) -> bool {
        match self.0.lock().unwrap().as_mut() {
            Some(open) if open.path == folder => {
                open.trusted = true;
                open.git = true;
                true
            }
            _ => false,
        }
    }

    /// Takes back the permission, and says whether there was one. False if `folder` is no longer the open one.
    fn distrust(&self, folder: &Path) -> bool {
        match self.0.lock().unwrap().as_mut() {
            Some(open) if open.path == folder => std::mem::take(&mut open.trusted),
            _ => false,
        }
    }

    /// Runs `work`, which may change the files of `folder` and then says that it did. The permission is
    /// off meanwhile, and `stop` ends a run that had it: nothing compiles received files without a new yes.
    fn changing<T>(&self, folder: &Path, stop: impl Fn(), work: impl FnOnce() -> (T, bool)) -> T {
        let trusted = self.distrust(folder);
        stop();
        let (result, changed) = work();
        if changed {
            self.distrust(folder);
            // A run allowed while the work was going on may still be there.
            stop();
        } else if trusted {
            self.trust(folder);
        }
        result
    }

    /// Returns the folder name.
    fn open(&self, folder: PathBuf) -> Result<String, Error> {
        self.open_with(folder, false)
    }

    fn open_with(&self, folder: PathBuf, git: bool) -> Result<String, Error> {
        let folder = folder.canonicalize()?;
        let name = folder.file_name().unwrap_or(folder.as_os_str()).to_string_lossy().into_owned();
        *self.0.lock().unwrap() = Some(OpenFolder { path: folder, trusted: false, git });
        Ok(name)
    }
}

/// Where the shared projects go, if the user chose it. Like `Root`, the web side cannot set it.
#[derive(Default)]
struct SharedFolder(Mutex<Option<PathBuf>>);

impl SharedFolder {
    fn get(&self, app: &AppHandle) -> Result<PathBuf, Error> {
        if let Some(folder) = self.0.lock().unwrap().clone() {
            return Ok(folder);
        }
        let documents = app.path().document_dir().ok().filter(|folder| folder.is_dir());
        documents.or_else(|| app.path().home_dir().ok()).ok_or(Error::Missing)
    }
}

/// Returns the folder name, or nothing if the user closes the dialog.
#[tauri::command(async)]
fn open_folder(window: WebviewWindow, root: State<Root>) -> Result<Option<String>, Error> {
    let Some(picked) = window.dialog().file().set_parent(&window).blocking_pick_folder() else {
        return Ok(None);
    };
    root.open(picked.into_path().map_err(|_| Error::Io)?).map(Some)
}

#[tauri::command(async)]
fn shared_name(address: &str) -> Result<Proposal, Error> {
    versions::proposal(address)
}

#[tauri::command(async)]
fn shared_folder(app: AppHandle, folder: State<SharedFolder>) -> Result<String, Error> {
    Ok(folder.get(&app)?.to_string_lossy().into_owned())
}

/// Returns the new folder, or nothing if the user closes the dialog.
#[tauri::command(async)]
fn choose_shared_folder(window: WebviewWindow, folder: State<SharedFolder>) -> Result<Option<String>, Error> {
    let Some(picked) = window.dialog().file().set_parent(&window).blocking_pick_folder() else {
        return Ok(None);
    };
    let picked = picked.into_path().map_err(|_| Error::Io)?;
    let shown = picked.to_string_lossy().into_owned();
    *folder.0.lock().unwrap() = Some(picked);
    Ok(Some(shown))
}

/// The question before a download, with the address in it. Unencrypted `http` has its own.
fn download_question(language: &str, address: &str) -> Result<[String; 3], Error> {
    let address = Downloads::address(address)?;
    if !showable(&address) {
        return Err(Error::BadAddress);
    }
    let keys = if address.starts_with("http://") { DOWNLOAD_HTTP } else { DOWNLOAD };
    let [question, yes, no] = dialog_texts(language, keys)?;
    Ok([question.replace("{address}", &address), yes, no])
}

/// Downloads a shared project in a new folder and opens it. Returns the folder name.
/// Asked here first: the web side alone cannot have the computer contact a server.
#[tauri::command(async)]
fn open_shared(
    window: WebviewWindow,
    app: AppHandle,
    root: State<Root>,
    folder: State<SharedFolder>,
    downloads: State<Downloads>,
    versions: State<Versions>,
    address: &str,
    name: &str,
    // shortcut: optional until the web side sends it; then make it required.
    language: Option<&str>,
) -> Result<String, Error> {
    let [question, yes, no] = download_question(language.unwrap_or_default(), address)?;
    if !confirm(window, question, yes, no) {
        return Err(Error::Stopped);
    }
    let name = root.open_with(downloads.download(&folder.get(&app)?, address, name)?, true)?;
    // The user has just agreed to this address.
    if let Ok(repository) = root.get().and_then(|folder| versions.open(&folder)) {
        repository.agree_to_contact();
    }
    Ok(name)
}

/// Where the personal templates are. The web side only names them.
fn template_store(app: &AppHandle) -> Result<PathBuf, Error> {
    Ok(config_folder(app)?.join("templates"))
}

#[tauri::command(async)]
fn save_template(app: AppHandle, root: State<Root>, name: &str) -> Result<(), Error> {
    templates::save(&root.get()?, &template_store(&app)?, name)
}

#[tauri::command(async)]
fn list_templates(app: AppHandle) -> Result<Vec<String>, Error> {
    templates::list(&template_store(&app)?)
}

/// Moves a personal template to the trash. Asked here, with words the web side cannot change. False if the user said no.
#[tauri::command(async)]
fn remove_template(window: WebviewWindow, name: &str, interface: &str) -> Result<bool, Error> {
    let store = template_store(window.app_handle())?;
    // Refused before the question.
    templates::personal(&store, name)?;
    let name = name.trim();
    let [question, yes, no] = remove_template_question(interface, name);
    if !confirm(window, question, yes, no) {
        return Ok(false);
    }
    // Looked at again: the question can stay open for long.
    templates::personal(&store, name)?;
    files::remove(&store.canonicalize()?, name)?;
    Ok(true)
}

fn remove_template_question(language: &str, name: &str) -> [String; 3] {
    let (question, yes, no) = match language {
        "it" => (format!("Sposto il modello \"{name}\" nel cestino?"), "Sposta nel cestino", "Annulla"),
        _ => (format!("Move the template \"{name}\" to the trash?"), "Move to trash", "Cancel"),
    };
    [question, yes.to_owned(), no.to_owned()]
}

/// Creates a project from a template in the folder of the shared projects and opens it. Returns its name.
/// Asked here first: the web side alone cannot write a folder on the computer. `interface` is the language
/// of the question, `language` the one of the text. With `custom`, the personal template of that name is
/// copied, and `template` and `language` do not count.
#[tauri::command(async)]
fn create_project(
    window: WebviewWindow,
    app: AppHandle,
    root: State<Root>,
    folder: State<SharedFolder>,
    template: Template,
    language: Language,
    name: &str,
    interface: &str,
    custom: Option<String>,
) -> Result<String, Error> {
    // Before the question: a template that is not there is not asked about.
    let custom = custom.map(|custom| templates::personal(&template_store(&app)?, &custom)).transpose()?;
    let parent = folder.get(&app)?;
    let [question, yes, no] = create_question(interface, &parent, name)?;
    if !confirm(window, question, yes, no) {
        return Err(Error::Stopped);
    }
    // Again after the question: the folder must still not be a link.
    if let Some(source) = &custom
        && !source.symlink_metadata()?.is_dir()
    {
        return Err(Error::Missing);
    }
    let made = match custom {
        Some(source) => templates::copy(&source, &parent, name)?,
        None => templates::create(&parent, template, language, name)?,
    };
    root.open(made)
}

/// The question before a new project, with where it goes. A name that would be refused is not shown.
fn create_question(language: &str, parent: &Path, name: &str) -> Result<[String; 3], Error> {
    let name = name.trim();
    files::check_name(name)?;
    let [question, yes, no] = dialog_texts(language, CREATE)?;
    // The folder last: its own path may contain `{name}`.
    Ok([question.replace("{name}", name).replace("{folder}", &parent.to_string_lossy()), yes, no])
}

#[tauri::command(async)]
fn stop_shared(downloads: State<Downloads>) {
    downloads.stop();
}

#[tauri::command(async)]
fn list_folder(root: State<Root>, path: &str) -> Result<Vec<Entry>, Error> {
    project::list(&root.get()?, path)
}

#[tauri::command(async)]
fn read_file(root: State<Root>, path: &str) -> Result<String, Error> {
    project::read(&root.get()?, path)
}

#[tauri::command(async)]
fn save_file(root: State<Root>, path: &str, text: &str, expected: &str) -> Result<(), Error> {
    project::save(&root.get()?, path, text, expected)
}

#[tauri::command(async)]
fn save_copy(root: State<Root>, path: &str, text: &str) -> Result<String, Error> {
    project::save_copy(&root.get()?, path, text)
}

#[tauri::command(async)]
fn create_item(root: State<Root>, folder: &str, name: &str, is_folder: bool) -> Result<String, Error> {
    files::create(&root.get()?, folder, name, is_folder)
}

#[tauri::command(async)]
fn rename_item(root: State<Root>, path: &str, name: &str) -> Result<String, Error> {
    let root = root.get()?;
    let renamed = files::rename(&root, path, name)?;
    // The file has its new name in any case. A comment left behind is still shown, as one without its file.
    if let Err(error) = comments::follow(&root, path, &renamed) {
        eprintln!("comments: {error:?}");
    }
    Ok(renamed)
}

#[tauri::command(async)]
fn list_comments(root: State<Root>) -> Result<Comments, Error> {
    comments::list(&root.get()?)
}

#[tauri::command]
async fn add_comment(app: AppHandle, message: Message, author: Option<Author>) -> Result<(), Error> {
    background(app, move |root, versions| {
        let root = root.get()?;
        let name = versions.open(&root)?.author_name(author)?;
        comments::add(&root, message, name)
    })
    .await
}

#[tauri::command(async)]
fn remove_item(root: State<Root>, path: &str) -> Result<(), Error> {
    files::remove(&root.get()?, path)
}

/// The user picks the files here, so the web side cannot reach the rest of the computer.
#[tauri::command(async)]
fn add_files(window: WebviewWindow, root: State<Root>, folder: &str) -> Result<Vec<String>, Error> {
    let picked = window.dialog().file().set_parent(&window).blocking_pick_files().unwrap_or_default();
    let sources: Result<Vec<_>, _> = picked.into_iter().map(|file| file.into_path().map_err(|_| Error::Io)).collect();
    files::add(&root.get()?, folder, &sources?)
}

#[tauri::command(async)]
fn search_project(root: State<Root>, query: &str, match_case: bool) -> Result<Found, Error> {
    search::search(&root.get()?, query, match_case)
}

#[tauri::command(async)]
fn replace_in_project(
    root: State<Root>,
    last: State<LastReplacement>,
    query: &str,
    match_case: bool,
    with: &str,
    files: Vec<String>,
) -> Result<Replaced, Error> {
    last.replace(&root.get()?, query, match_case, with, &files)
}

#[tauri::command(async)]
fn undo_replacement(root: State<Root>, last: State<LastReplacement>) -> Result<Vec<String>, Error> {
    last.undo(&root.get()?)
}

#[tauri::command(async)]
fn project_symbols(root: State<Root>) -> Result<Symbols, Error> {
    Ok(symbols::collect(&root.get()?))
}

/// Asks before giving up text. The sentences come translated from the web side.
#[tauri::command(async)]
fn confirm(window: WebviewWindow, question: String, yes: String, no: String) -> bool {
    let buttons = MessageDialogButtons::OkCancelCustom(yes, no);
    window.dialog().message(question).title("Postilla").buttons(buttons).parent(&window).blocking_show()
}

/// The question, the button that accepts and the one that does not, from the files of the interface.
fn dialog_texts(language: &str, keys: [&str; 3]) -> Result<[String; 3], Error> {
    let file = match language {
        "it" => include_str!("../../src/i18n/it.json"),
        _ => include_str!("../../src/i18n/en.json"),
    };
    let all: serde_json::Value = serde_json::from_str(file).map_err(|_| Error::Io)?;
    let text = |key: &str| all[key].as_str().map(str::to_owned).ok_or(Error::Io);
    let [question, yes, no] = keys;
    Ok([text(question)?, text(yes)?, text(no)?])
}

const TRUST: [&str; 3] = ["pdf.trustWarning", "pdf.allowTrust", "files.keep"];
const LUALATEX: [&str; 3] = ["lualatex.warning", "lualatex.allow", "files.keep"];
const DOWNLOAD: [&str; 3] = ["shared.warning", "shared.confirm", "files.keep"];
const DOWNLOAD_HTTP: [&str; 3] = ["shared.httpWarning", "shared.confirm", "files.keep"];
const CREATE: [&str; 3] = ["project.warning", "project.confirm", "files.keep"];
const HOST: [&str; 3] = ["native.host", "native.hostConfirm", "files.keep"];
const LINK: [&str; 3] = ["native.link", "native.linkConfirm", "files.keep"];
const LINK_HTTP: [&str; 3] = ["native.linkHttp", "native.linkConfirm", "files.keep"];
const SHARE: [&str; 3] = ["native.share", "native.shareConfirm", "files.keep"];
const SYNC: [&str; 3] = ["native.sync", "native.syncConfirm", "files.keep"];
const INVITE: [&str; 3] = ["native.invite", "native.inviteConfirm", "files.keep"];
const UPDATE: [&str; 3] = ["native.update", "native.updateConfirm", "files.keep"];

/// Asks here, with words the web side cannot change. True if the open project is now trusted.
#[tauri::command(async)]
fn trust_project(window: WebviewWindow, root: State<Root>, language: &str) -> Result<bool, Error> {
    let folder = root.get()?;
    let [question, yes, no] = dialog_texts(language, TRUST)?;
    Ok(confirm(window, question, yes, no) && root.trust(&folder))
}

fn config_folder(app: &AppHandle) -> Result<PathBuf, Error> {
    app.path().app_config_dir().map_err(|_| Error::Io)
}

#[tauri::command(async)]
fn lualatex_allowed(app: AppHandle) -> Result<bool, Error> {
    Ok(compile::lualatex_allowed(&config_folder(&app)?))
}

/// Turning it on is asked here, with words the web side cannot change. Returns whether it is on now.
#[tauri::command(async)]
fn set_lualatex(
    window: WebviewWindow,
    compiler: State<Compiler>,
    allow: bool,
    language: &str,
) -> Result<bool, Error> {
    let config = config_folder(window.app_handle())?;
    if allow {
        let [question, yes, no] = dialog_texts(language, LUALATEX)?;
        if confirm(window, question, yes, no) {
            compile::allow_lualatex(&config, true)?;
        }
    } else {
        compile::allow_lualatex(&config, false)?;
        // A run that started while it was on has more passes to go.
        compiler.stop();
    }
    Ok(compile::lualatex_allowed(&config))
}

#[tauri::command(async)]
fn main_file(root: State<Root>, path: &str, shown: &str) -> Result<String, Error> {
    Compiler::main_file(&root.get()?, path, shown)
}

#[tauri::command(async)]
fn compile(
    app: AppHandle,
    root: State<Root>,
    compiler: State<Compiler>,
    path: &str,
    shown: &str,
) -> Result<Outcome, Error> {
    let cache = app.path().app_cache_dir().map_err(|_| Error::Io)?.join("build");
    let folder = root.get()?;
    let config = config_folder(&app)?;
    // Read when the run starts, not now: a sync may take the permission back while this one waits.
    let trusted = || root.current().is_ok_and(|(open, trusted)| trusted && open == folder);
    let allowed = Allowed { project: &trusted, config: &config };
    compiler.compile(&folder, path, shown, allowed, &cache)
}

#[tauri::command(async)]
fn read_pdf(compiler: State<Compiler>) -> Result<Response, Error> {
    compiler.read_pdf().map(Response::new)
}

/// Saves the PDF on screen where the user says. Returns the file name, or nothing if the dialog is closed.
#[tauri::command(async)]
fn save_pdf(window: WebviewWindow, compiler: State<Compiler>) -> Result<Option<String>, Error> {
    let (name, bytes) = compiler.shown_pdf()?;
    let mut dialog = window.dialog().file().set_parent(&window).add_filter("PDF", &["pdf"]).set_file_name(name);
    if let Ok(downloads) = window.path().download_dir() {
        dialog = dialog.set_directory(downloads);
    }
    let Some(picked) = dialog.blocking_save_file() else {
        return Ok(None);
    };
    let path = picked.into_path().map_err(|_| Error::Io)?;
    project::replace_or_create(&path, &bytes)?;
    Ok(path.file_name().map(|name| name.to_string_lossy().into_owned()))
}

#[tauri::command(async)]
fn find_in_pdf(
    root: State<Root>,
    compiler: State<Compiler>,
    path: &str,
    line: usize,
) -> Result<Option<Place>, Error> {
    compiler.find_in_pdf(&root.get()?, path, line)
}

#[tauri::command(async)]
fn find_in_source(
    root: State<Root>,
    compiler: State<Compiler>,
    page: usize,
    x: f64,
    y: f64,
) -> Result<Option<Source>, Error> {
    Ok(compiler.find_in_source(&root.get()?, page, x, y))
}

#[derive(serde::Serialize)]
struct Programs {
    git: GitProgram,
    miktex: MiktexProgram,
}

#[derive(serde::Serialize)]
struct GitProgram {
    state: &'static str,
    version: Option<String>,
    installable: bool,
}

#[derive(serde::Serialize)]
struct MiktexProgram {
    state: &'static str,
    /// Which LaTeX the state is about: "miktex", "mactex" or "either".
    latex: &'static str,
    installable: bool,
}

/// Looked up again every time: the user may have just installed them.
fn programs(folders: &[PathBuf], root: Option<&Path>, winget: Option<&Path>) -> Result<Programs, Error> {
    // An install does not repair a broken Git, and xcode-select only adds tools that are not there at all.
    let installable = |what, state| {
        !matches!(state, "ready" | "broken") && (consts::OS != "macos" || state == "missing") && tools::installer(consts::OS, what, winget).is_some()
    };
    let (state, version) = match versions::find_git(folders, root, |command| Ok(tools::quiet(command).output()?))? {
        versions::Git::Ready(_, _, version) => ("ready", Some(version)),
        versions::Git::Old(version) => ("old", Some(version)),
        versions::Git::Broken => ("broken", None),
        versions::Git::Missing => ("missing", None),
    };
    let git = GitProgram { state, version, installable: installable(Installable::Git, state) };
    let (state, latex) = compile::miktex_state(folders, consts::OS, Path::new(compile::MACTEX), root);
    let miktex = MiktexProgram { state, latex, installable: installable(Installable::Miktex, state) };
    Ok(Programs { git, miktex })
}

/// Does not wait for the turn of Git: the settings must not hang during a synchronisation.
#[tauri::command]
async fn check_programs(app: AppHandle) -> Result<Programs, Error> {
    background(app, |root, _| {
        let root = root.get().ok().filter(|r| r.is_dir());
        programs(&tools::search_path(), root.as_deref(), tools::winget().as_deref())
    })
    .await
}

/// The question, the button that accepts and the one that does not, naming the program and where it comes from.
fn install_question(language: &str, os: &str, what: Installable) -> Result<[&'static str; 3], Error> {
    let question = match (language, os, what) {
        ("it", "windows", Installable::Git) => {
            "Installo o aggiorno Git con winget, il gestore di pacchetti di Windows (pacchetto Git.Git). Si apre una finestra in cui seguire l'installazione e accettare licenze e richieste di Windows. Continuo?"
        }
        ("it", "windows", Installable::Miktex) => {
            "Installo MiKTeX con winget, il gestore di pacchetti di Windows (pacchetto MiKTeX.MiKTeX). Si apre una finestra in cui seguire l'installazione e accettare licenze e richieste di Windows. Continuo?"
        }
        ("it", "macos", Installable::Git) => {
            "Installo Git con gli strumenti da riga di comando di Apple (Command Line Tools). Si apre la finestra di macOS in cui confermare e accettare la licenza. Se la versione installata da Apple è troppo vecchia, la guida spiega come aggiornarla. Continuo?"
        }
        ("en", "windows", Installable::Git) => {
            "Git will be installed or updated with winget, the package manager of Windows (package Git.Git). A window opens where you can follow the installation and accept licences and Windows prompts. Continue?"
        }
        ("en", "windows", Installable::Miktex) => {
            "MiKTeX will be installed with winget, the package manager of Windows (package MiKTeX.MiKTeX). A window opens where you can follow the installation and accept licences and Windows prompts. Continue?"
        }
        ("en", "macos", Installable::Git) => {
            "Git will be installed with Apple's Command Line Tools. A macOS window opens where you confirm and accept the licence. If the version Apple installs is too old, the guide explains how to update it. Continue?"
        }
        _ => return Err(Error::InstallFailed),
    };
    let [yes, no] = if language == "it" { ["Installa", "Annulla"] } else { ["Install", "Cancel"] };
    Ok([question, yes, no])
}

/// Asked here, with words the web side cannot change. False if the user said no. Does not wait for the end.
#[tauri::command(async)]
fn install_program(window: WebviewWindow, program: Installable, language: &str) -> Result<bool, Error> {
    let command = tools::installer(consts::OS, program, tools::winget().as_deref()).ok_or(Error::InstallFailed)?;
    let [question, yes, no] = install_question(language, consts::OS, program)?.map(str::to_owned);
    if !confirm(window, question, yes, no) {
        return Ok(false);
    }
    tools::launch(command)?;
    Ok(true)
}

/// The web side cannot choose the page.
fn setup_guide(language: &str) -> Result<&'static str, Error> {
    match language {
        "it" => Ok("https://backsofangels.github.io/postilla/installa/"),
        "en" => Ok("https://backsofangels.github.io/postilla/installa/en/"),
        _ => Err(Error::Missing),
    }
}

#[tauri::command(async)]
fn open_setup_guide(language: &str) -> Result<(), Error> {
    tools::browse(setup_guide(language)?)
}

/// The web side cannot choose the page.
#[tauri::command(async)]
fn open_download_page() -> Result<(), Error> {
    tools::browse(update::DOWNLOAD_PAGE)
}

#[tauri::command(async)]
fn stop_compile(compiler: State<Compiler>) {
    compiler.stop();
}

/// Git commands wait for their turn: on their own threads, so that saving a file never waits with them.
async fn background<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(&Root, &Versions) -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    tauri::async_runtime::spawn_blocking(move || work(&app.state::<Root>(), &app.state::<Versions>()))
        .await
        .map_err(|_| Error::Io)?
}

/// For what the user starts: from then on Git may also run on its own in this folder.
fn asked<'a>(root: &Root, versions: &'a Versions) -> Result<Repository<'a>, Error> {
    let folder = root.get()?;
    let repository = versions.open(&folder)?;
    root.allow_git(&folder);
    Ok(repository)
}

/// Far more than a real search takes.
const SEARCH_LIMIT: Duration = Duration::from_secs(10);

fn others_in(root: &Root, versions: &Versions, path: Option<&str>) -> Result<Others, Error> {
    let Some(folder) = root.with_git()? else { return Ok(Others::default()) };
    versions.search(&folder, SEARCH_LIMIT, |repository| repository.others(&folder, path))
}

#[tauri::command]
async fn versions_status(app: AppHandle) -> Result<Status, Error> {
    background(app, move |root, versions| asked(root, versions)?.status()).await
}

#[tauri::command]
async fn save_version(app: AppHandle, message: String, author: Option<Author>) -> Result<(), Error> {
    background(app, move |root, versions| versions.open(&root.get()?)?.save(&message, author)).await
}

#[tauri::command]
async fn list_versions(app: AppHandle, skip: usize) -> Result<Vec<Version>, Error> {
    background(app, move |root, versions| asked(root, versions)?.list(skip)).await
}

#[tauri::command]
async fn version_changes(app: AppHandle, id: String, with_now: bool) -> Result<Vec<Change>, Error> {
    background(app, move |root, versions| versions.open(&root.get()?)?.changes(&id, with_now)).await
}

#[tauri::command]
async fn compare_file(app: AppHandle, id: String, with_now: bool, change: Change) -> Result<Comparison, Error> {
    background(app, move |root, versions| versions.open(&root.get()?)?.compare(&id, with_now, &change)).await
}

/// Returns the files that stopped it, if any.
#[tauri::command]
async fn restore_version(
    app: AppHandle,
    id: String,
    message: String,
    before: String,
    author: Option<Author>,
) -> Result<Vec<String>, Error> {
    let handle = app.clone();
    background(app, move |root, versions| {
        let folder = root.get()?;
        let repository = versions.open(&folder)?;
        let stop = || handle.state::<Compiler>().stop();
        root.changing(&folder, stop, || {
            let result = repository.restore(&id, &message, &before, author);
            // Only these two surely left the files as they were.
            let unchanged = matches!(&result, Err(Error::NoChanges)) || matches!(&result, Ok(way) if !way.is_empty());
            (result, !unchanged)
        })
    })
    .await
}

/// The name and address the project brings, not yet confirmed on this computer: to prefill the question.
#[tauri::command]
async fn proposed_author(app: AppHandle) -> Result<Option<Author>, Error> {
    background(app, move |root, versions| asked(root, versions)?.proposed_author()).await
}

#[tauri::command]
async fn sync(
    app: AppHandle,
    message: String,
    joined: String,
    resolution: Option<Resolution>,
    author: Option<Author>,
    interface: String,
    window: WebviewWindow,
) -> Result<Synced, Error> {
    let handle = app.clone();
    background(app, move |root, versions| {
        let folder = root.get()?;
        let [question, yes, no] = dialog_texts(&interface, SYNC)?;
        let ask = |place: &str| confirm(window, question.replace("{place}", place), yes, no);
        let repository = consented(root, versions, ask)?;
        let stop = || handle.state::<Compiler>().stop();
        root.changing(&folder, stop, || {
            let result = repository.sync(&message, &joined, resolution, author);
            (result, repository.touched())
        })
    })
    .await
}

/// The repository to sync, once the user agreed on this computer to contact what its folder names.
fn consented<'a>(
    root: &Root,
    versions: &'a Versions,
    ask: impl FnOnce(&str) -> bool,
) -> Result<Repository<'a>, Error> {
    let repository = asked(root, versions)?;
    let contact = repository.contact()?;
    if versions.agreed(&contact) {
        return Ok(repository);
    }
    let place = repository.place()?;
    if !showable(&place) {
        return Err(Error::UnsafeSettings);
    }
    // Not holding the turn of Git: the question can stay open for long.
    drop(repository);
    if !ask(&place) {
        return Err(Error::Stopped);
    }
    // The folder or its settings may have changed meanwhile.
    let repository = asked(root, versions)?;
    if repository.contact()? != contact {
        return Err(Error::Stopped);
    }
    versions.agree(contact);
    Ok(repository)
}

#[tauri::command]
async fn others_changes(app: AppHandle, path: Option<String>) -> Result<Others, Error> {
    background(app, move |root, versions| others_in(root, versions, path.as_deref())).await
}

#[tauri::command]
async fn others_seen(app: AppHandle) -> Result<(), Error> {
    background(app, move |root, versions| versions.open(&root.get()?)?.others_seen()).await
}

#[tauri::command(async)]
fn stop_sync(versions: State<Versions>) {
    versions.stop();
}

/// The accounts, without asking anyone: `sign_out` and an expired token can change what they are worth.
#[tauri::command(async)]
fn accounts(accounts: State<Arc<Accounts>>) -> Vec<Account> {
    accounts.all()
}

/// The web side alone cannot have the computer contact a server it does not know yet.
/// `quiet`: nobody asked for anything, so no question either.
fn allow_host(
    window: WebviewWindow,
    accounts: &Accounts,
    server: &str,
    language: &str,
    quiet: bool,
) -> Result<(), Error> {
    let Some(server) = accounts.unapproved(server)? else { return Ok(()) };
    if quiet {
        return Err(Error::Stopped);
    }
    let [question, yes, no] = dialog_texts(language, HOST)?;
    let host = server.split_once("://").map_or(&*server, |(_, host)| host);
    if !confirm(window, question.replace("{host}", host), yes, no) {
        return Err(Error::Stopped);
    }
    accounts.approve(server);
    Ok(())
}

#[tauri::command(async)]
fn sign_in_ways(
    window: WebviewWindow,
    accounts: State<Arc<Accounts>>,
    server: &str,
    language: &str,
    quiet: Option<bool>,
) -> Result<Ways, Error> {
    allow_host(window, &accounts, server, language, quiet.unwrap_or(false))?;
    accounts.ways(server)
}

#[tauri::command(async)]
fn start_sign_in(
    window: WebviewWindow,
    accounts: State<Arc<Accounts>>,
    server: &str,
    language: &str,
) -> Result<Code, Error> {
    allow_host(window, &accounts, server, language, false)?;
    accounts.start_sign_in(server)
}

/// The web side cannot choose the page.
#[tauri::command(async)]
fn open_sign_in_page(accounts: State<Arc<Accounts>>) -> Result<(), Error> {
    tools::browse(&accounts.sign_in_page()?)
}

#[tauri::command(async)]
fn finish_sign_in(accounts: State<Arc<Accounts>>) -> Result<Account, Error> {
    accounts.finish_sign_in()
}

#[tauri::command(async)]
fn stop_sign_in(accounts: State<Arc<Accounts>>) {
    accounts.stop_sign_in();
}

#[tauri::command(async)]
fn open_key_page(
    window: WebviewWindow,
    accounts: State<Arc<Accounts>>,
    server: &str,
    language: &str,
) -> Result<(), Error> {
    allow_host(window, &accounts, server, language, false)?;
    tools::browse(&accounts.key_page(server)?)
}

#[tauri::command(async)]
fn sign_in_with_key(
    window: WebviewWindow,
    accounts: State<Arc<Accounts>>,
    server: &str,
    key: &str,
    language: &str,
) -> Result<Account, Error> {
    allow_host(window, &accounts, server, language, false)?;
    accounts.sign_in_with_key(server, key)
}

#[tauri::command(async)]
fn sign_out(accounts: State<Arc<Accounts>>, server: &str) -> Result<(), Error> {
    accounts.sign_out(server)
}

#[tauri::command(async)]
fn list_projects(
    accounts: State<Arc<Accounts>>,
    server: &str,
    query: &str,
    page: usize,
) -> Result<Projects, Error> {
    let (service, login) = accounts.enter(server)?;
    service.projects(&login.token, query, page)
}

/// Whether `text` can be shown in a question without hiding or reordering parts of it.
fn showable(text: &str) -> bool {
    let hidden = |c: char| matches!(c, '\u{ad}' | '\u{61c}' | '\u{2060}'..='\u{2064}' | '\u{feff}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    !text.chars().any(|c| c.is_control() || hidden(c))
}

fn link_question(language: &str, address: &str) -> Result<[String; 3], Error> {
    let keys = if address.starts_with("http://") { LINK_HTTP } else { LINK };
    let [question, yes, no] = dialog_texts(language, keys)?;
    Ok([question.replace("{address}", address), yes, no])
}

fn account_on(accounts: &Accounts, server: &str) -> Result<Account, Error> {
    accounts.all().into_iter().find(|account| account.server == server).ok_or(Error::SignInAgain)
}

/// `stop_sync` stops it. After an error the project is still only on this computer.
/// Asked here first, with exactly what is then used.
#[tauri::command]
async fn share_project(
    window: WebviewWindow,
    app: AppHandle,
    server: String,
    name: String,
    message: String,
    joined: String,
    author: Option<Author>,
    interface: String,
) -> Result<Synced, Error> {
    let accounts = app.state::<Arc<Accounts>>().inner().clone();
    let server = accounts.service(&server)?.server;
    let name = name.trim().to_owned();
    services::Service::check_name(&name)?;
    let user = account_on(&accounts, &server)?.user;
    let [question, yes, no] = dialog_texts(&interface, SHARE)?;
    let question = question.replace("{server}", &server).replace("{user}", &user).replace("{name}", &name);
    let shown = server.clone();
    let ask = move || {
        let same = confirm(window, question, yes, no) && account_on(&accounts, &shown)?.user == user;
        if same { Ok(()) } else { Err(Error::Stopped) }
    };
    let signed = author.clone();
    sending(app, signed, ask, move |repository| repository.share(&server, &name, &message, &joined, author)).await
}

/// Like `share_project`, towards an empty project that already exists.
#[tauri::command]
async fn link_project(
    window: WebviewWindow,
    app: AppHandle,
    address: String,
    message: String,
    joined: String,
    author: Option<Author>,
    interface: String,
) -> Result<Synced, Error> {
    let address = versions::clean(&address).filter(|address| showable(address)).ok_or(Error::BadAddress)?;
    let [question, yes, no] = link_question(&interface, &address)?;
    let ask = move || if confirm(window, question, yes, no) { Ok(()) } else { Err(Error::Stopped) };
    let signed = author.clone();
    sending(app, signed, ask, move |repository| repository.link(&address, &message, &joined, author)).await
}

/// Sharing can receive files too, so like `sync` it takes back the permission if any changed.
async fn sending(
    app: AppHandle,
    author: Option<Author>,
    ask: impl FnOnce() -> Result<(), Error> + Send + 'static,
    work: impl FnOnce(&mut Repository<'_>) -> Result<Synced, Error> + Send + 'static,
) -> Result<Synced, Error> {
    let handle = app.clone();
    background(app, move |root, versions| {
        let folder = root.get()?;
        // Asking who the user is makes the app call again, so it comes first: one question, not two.
        versions.open(&folder)?.author_name(author)?;
        // Outside the turn of Git: the question can stay open for long.
        ask()?;
        let mut repository = versions.open(&folder)?;
        // Another folder may have been opened meanwhile.
        if root.get()? != folder {
            return Err(Error::Stopped);
        }
        root.allow_git(&folder);
        let stop = || handle.state::<Compiler>().stop();
        root.changing(&folder, stop, || {
            let result = work(&mut repository);
            (result, repository.touched())
        })
    })
    .await
}

/// With `quiet` the app asks on its own: Git does not run unless it already may, and only a folder
/// without any `.git` is surely not shared.
fn sharing_in(root: &Root, versions: &Versions, quiet: bool) -> Result<Sharing, Error> {
    if quiet && root.with_git()?.is_none() {
        let has_git = root.get()?.ancestors().any(|folder| folder.join(".git").symlink_metadata().is_ok());
        return Err(if has_git { Error::Stopped } else { Error::NoShared });
    }
    asked(root, versions)?.sharing()
}

#[tauri::command]
async fn sharing(app: AppHandle, quiet: Option<bool>) -> Result<Sharing, Error> {
    background(app, move |root, versions| sharing_in(root, versions, quiet.unwrap_or(false))).await
}

#[tauri::command]
async fn find_person(app: AppHandle, who: String) -> Result<Person, Error> {
    let handle = app.clone();
    background(app, move |root, versions| {
        // The turn of Git is over before the server is asked.
        let sharing = sharing_in(root, versions, false)?;
        let (service, login) = handle.state::<Arc<Accounts>>().enter(sharing.server()?)?;
        service.person(&login.token, &who)
    })
    .await
}

#[tauri::command]
async fn invite(window: WebviewWindow, app: AppHandle, who: String, interface: String) -> Result<Invitation, Error> {
    // It goes in the question: a name or an email has nothing else.
    if who.len() > 254 || !who.chars().all(|c| c.is_ascii_graphic()) {
        return Err(Error::NoPerson);
    }
    let handle = app.clone();
    background(app, move |root, versions| {
        let folder = root.get()?;
        // The turn of Git is over before the question.
        let sharing = sharing_in(root, versions, false)?;
        let accounts = handle.state::<Arc<Accounts>>();
        let server = sharing.server()?;
        let user = account_on(&accounts, server)?.user;
        if !showable(&sharing.path) {
            return Err(Error::UnsafeSettings);
        }
        let [question, yes, no] = dialog_texts(&interface, INVITE)?;
        let question = question.replace("{server}", server).replace("{path}", &sharing.path).replace("{who}", &who);
        if !confirm(window, question, yes, no) || root.get()? != folder {
            return Err(Error::Stopped);
        }
        let (service, login) = accounts.enter(server)?;
        if login.user != user {
            return Err(Error::Stopped);
        }
        service.invite(&login.token, &login.user, &sharing.path, &who)
    })
    .await
}

/// Where the accounts are. A trial app can talk to the services of `versions/server.rs` instead of the real ones:
/// `POSTILLA_FAKE` holds their two addresses.
fn open_accounts(app: &AppHandle) -> tauri::Result<Accounts> {
    #[cfg(debug_assertions)]
    if let Ok(places) = std::env::var("POSTILLA_FAKE") {
        let (github, gitlab) = places.split_once(' ').expect("POSTILLA_FAKE holds two addresses");
        return Ok(Accounts::pretend(github, gitlab));
    }
    // A trial app does not touch the accounts of the real one.
    let (service, list) =
        if cfg!(debug_assertions) { ("Postilla (prova)", "accounts-prova.json") } else { ("Postilla", "accounts.json") };
    Ok(Accounts::new(Some(Box::new(Keychain(service))), app.path().app_config_dir()?.join(list)))
}

/// A plugin starts before the window, which can ask for the accounts at once.
fn accounts_first() -> TauriPlugin<Wry> {
    plugin::Builder::new("accounts")
        .setup(|app, _| {
            let accounts = Arc::new(open_accounts(app)?);
            app.manage(Downloads::new(accounts.clone()));
            app.manage(Versions::new(accounts.clone()));
            app.manage(accounts);
            Ok(())
        })
        .build()
}

pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        // Used from Rust only: the web side has no permission for its commands.
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(accounts_first())
        .manage(Root::default())
        .manage(SharedFolder::default())
        .manage(Compiler::default())
        .manage(LastReplacement::default())
        .manage(update::Pending::default())
        .setup(|app| {
            #[cfg(windows)]
            update::clean_up();
            // Without the folder the author is asked again after closing, no worse.
            if let Ok(folder) = config_folder(app.handle()) {
                app.state::<Versions>().remember_in(&folder);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            open_folder,
            shared_name,
            shared_folder,
            choose_shared_folder,
            open_shared,
            stop_shared,
            create_project,
            save_template,
            list_templates,
            remove_template,
            list_folder,
            read_file,
            save_file,
            save_copy,
            create_item,
            rename_item,
            remove_item,
            list_comments,
            add_comment,
            proposed_author,
            add_files,
            search_project,
            replace_in_project,
            undo_replacement,
            project_symbols,
            confirm,
            trust_project,
            lualatex_allowed,
            set_lualatex,
            main_file,
            compile,
            read_pdf,
            save_pdf,
            find_in_pdf,
            find_in_source,
            stop_compile,
            check_programs,
            open_setup_guide,
            install_program,
            versions_status,
            save_version,
            list_versions,
            version_changes,
            compare_file,
            restore_version,
            sync,
            others_changes,
            others_seen,
            stop_sync,
            accounts,
            sign_in_ways,
            start_sign_in,
            open_sign_in_page,
            finish_sign_in,
            stop_sign_in,
            open_key_page,
            sign_in_with_key,
            sign_out,
            list_projects,
            share_project,
            link_project,
            sharing,
            find_person,
            invite,
            update::check_update,
            update::install_update,
            update::restart_app,
            open_download_page
        ])
        .build(tauri::generate_context!())
        .expect("error while starting Postilla");
    // Here and not in `setup`: Tauri opens the window, and with it the webview, before that.
    #[cfg(windows)]
    spelling::enable(app.handle());
    app.run(|app, event| {
        if let RunEvent::Exit = event {
            app.state::<Compiler>().stop();
            app.state::<Versions>().stop();
            app.state::<Downloads>().stop();
            app.state::<Arc<Accounts>>().stop_sign_in();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_the_programs_and_the_guide_as_the_web_side_expects() {
        let found = programs(&[], None, None).unwrap();
        // Without winget only macOS can install, and only Git.
        let expected = serde_json::json!({
            "git": {"state": "missing", "version": null, "installable": cfg!(target_os = "macos")},
            "miktex": {"state": "missing", "latex": if cfg!(target_os = "macos") { "either" } else { "miktex" }, "installable": false},
        });
        let with = programs(&[], None, Some(Path::new("winget"))).unwrap();
        assert_eq!((with.git.installable, with.miktex.installable), (!cfg!(target_os = "linux"), cfg!(windows)));
        // MacTeX is also looked for outside the search path.
        if !cfg!(target_os = "macos") {
            assert_eq!(serde_json::to_value(found).unwrap(), expected);
        }
        assert!(setup_guide("it").unwrap().ends_with("/installa/"));
        assert!(setup_guide("en").unwrap().ends_with("/installa/en/"));
        assert!(setup_guide("https://example.com").is_err());
    }

    #[test]
    fn asks_before_installing_and_names_what_and_from_where() {
        for language in ["it", "en"] {
            for (what, name) in [(Installable::Git, "Git.Git"), (Installable::Miktex, "MiKTeX.MiKTeX")] {
                let [question, ..] = install_question(language, "windows", what).unwrap();
                assert!(question.contains("winget") && question.contains(name));
            }
            assert!(install_question(language, "macos", Installable::Git).unwrap()[0].contains("Apple"));
        }
        assert!(install_question("fr", "windows", Installable::Git).is_err());
    }

    #[test]
    fn trusts_a_project_only_until_one_is_opened() {
        let (project, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = Root::default();
        assert_eq!(root.current(), Err(Error::Missing));
        root.open(project.path().to_owned()).unwrap();
        let (folder, trusted) = root.current().unwrap();
        assert!(!trusted);
        assert!(!root.trust(&other.path().canonicalize().unwrap()) && !root.current().unwrap().1);
        assert!(root.trust(&folder) && root.current().unwrap().1);
        root.open(project.path().to_owned()).unwrap();
        assert!(!root.current().unwrap().1);
    }

    #[test]
    fn asks_again_after_a_sync_that_changed_files() {
        let project = tempfile::tempdir().unwrap();
        let root = Root::default();
        root.open(project.path().to_owned()).unwrap();
        let folder = root.get().unwrap();
        let sync = |changed| {
            let stop = || assert!(!root.current().unwrap().1);
            root.changing(&folder, stop, || (assert!(!root.current().unwrap().1), changed));
            root.current().unwrap().1
        };
        // Without a permission none appears.
        assert!(!sync(false));
        assert!(root.trust(&folder) && sync(false));
        assert!(!sync(true));

        // A yes given while the files were changing counts for nothing, and ends what it started.
        let stops = std::cell::Cell::new(0);
        root.changing(&folder, || stops.set(stops.get() + 1), || (assert!(root.trust(&folder)), true));
        assert!(stops.get() == 2 && !root.current().unwrap().1);
    }

    #[test]
    fn runs_no_git_until_the_user_asks_for_it() {
        let project = tempfile::tempdir().unwrap();
        // Git would refuse this one, so an answer without error also shows that it did not look.
        std::fs::create_dir(project.path().join(".git")).unwrap();
        let (root, versions) = (Root::default(), Versions::default());
        let opened = || versions.opened.load(std::sync::atomic::Ordering::Relaxed);
        root.open(project.path().to_owned()).unwrap();
        assert_eq!(others_in(&root, &versions, None), Ok(Others::default()));
        assert_eq!(opened(), 0);
        assert_eq!(sharing_in(&root, &versions, true).err(), Some(Error::Stopped));
        assert_eq!(opened(), 0);
        // A project that is refused stays closed to Git.
        assert_eq!(asked(&root, &versions).err(), Some(Error::UnsafeSettings));
        assert_eq!(root.with_git(), Ok(None));

        let folder = root.get().unwrap();
        root.allow_git(project.path().parent().unwrap());
        assert_eq!(root.with_git(), Ok(None));
        assert!(root.trust(&folder));
        assert_eq!(others_in(&root, &versions, None), Err(Error::UnsafeSettings));
        root.open(folder.clone()).unwrap();
        assert_eq!(root.with_git(), Ok(None));
        root.open_with(folder.clone(), true).unwrap();
        assert_eq!(root.with_git(), Ok(Some(folder)));
    }

    #[test]
    fn asks_once_before_the_first_contact_with_a_remote() {
        let project = versions::tests::Project::started();
        let config = tempfile::TempDir::new().unwrap();
        project.git(&["remote", "add", "origin", "https://anna:segreta@one.invalid/a.git"]);
        let (root, versions) = (Root::default(), Versions::default());
        versions.remember_in(config.path());
        root.open(project.root.clone()).unwrap();
        let refused = consented(&root, &versions, |place| {
            assert_eq!(place, "one.invalid/a");
            false
        });
        assert_eq!(refused.err(), Some(Error::Stopped));
        assert!(consented(&root, &versions, |_| true).is_ok());
        assert!(consented(&root, &versions, |_| panic!("asked twice")).is_ok());

        // After closing the app, and then towards another address.
        let versions = Versions::default();
        versions.remember_in(config.path());
        assert!(consented(&root, &versions, |_| panic!("forgotten")).is_ok());
        assert!(!std::fs::read_to_string(config.path().join("remotes")).unwrap().contains("segreta"));
        project.git(&["remote", "set-url", "origin", "http://one.invalid/a.git"]);
        assert_eq!(consented(&root, &versions, |_| false).err(), Some(Error::Stopped));
    }

    #[test]
    fn states_the_address_before_a_download() {
        let ask = |address| download_question("en", address).unwrap()[0].clone();
        let plain = ask("http://anna:segreta@git.example.invalid/a/b");
        assert!(plain.contains("http://git.example.invalid/a/b") && plain.contains("not encrypted"), "{plain}");
        assert!(!plain.contains("segreta"), "{plain}");
        let safe = ask("git.example.invalid/a/b");
        assert!(safe.contains("https://git.example.invalid/a/b") && !safe.contains("not encrypted"), "{safe}");
        assert_eq!(download_question("en", "C:/cartella"), Err(Error::BadAddress));
        for hidden in ['\u{ad}', '\u{61c}', '\u{2060}', '\u{2064}', '\u{202e}', '\u{feff}'] {
            let address = format!("https://git.example.invalid/a{hidden}b");
            assert_eq!(download_question("en", &address), Err(Error::BadAddress), "{hidden:?}");
            assert!(!showable(&address));
        }
    }

    #[test]
    fn states_the_address_before_linking() {
        let ask = |address| link_question("en", address).unwrap()[0].clone();
        let plain = ask("http://git.example.invalid/a/b");
        assert!(plain.contains("http://git.example.invalid/a/b") && plain.contains("not encrypted"), "{plain}");
        assert!(!ask("https://git.example.invalid/a/b").contains("not encrypted"));
    }

    #[test]
    fn states_where_a_new_project_goes() {
        let parent = Path::new("Documenti");
        let [question, ..] = create_question("en", parent, " Tesi ").unwrap();
        assert!(question.contains("\"Tesi\"") && question.contains("Documenti"), "{question}");
        assert_eq!(create_question("en", parent, "a\nb"), Err(Error::BadName));
    }

    #[test]
    fn asks_in_both_languages() {
        for keys in [TRUST, LUALATEX, DOWNLOAD, DOWNLOAD_HTTP, CREATE, HOST, LINK, LINK_HTTP, SHARE, SYNC, INVITE, UPDATE] {
            for language in ["it", "en"] {
                let texts = dialog_texts(language, keys).unwrap();
                assert!(texts.iter().all(|text| !text.is_empty()), "{language}");
            }
            assert_eq!(dialog_texts("xx", keys), dialog_texts("en", keys));
            assert_ne!(dialog_texts("it", keys), dialog_texts("en", keys));
        }
    }
}

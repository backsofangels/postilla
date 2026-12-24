mod comments;
mod compile;
mod files;
mod project;
mod search;
mod symbols;
mod synctex;
mod tools;
mod versions;

use std::path::PathBuf;
use std::sync::Mutex;

use comments::{Comments, Message};
use compile::{Compiler, Outcome};
use project::{Entry, Error};
use search::{Found, LastReplacement, Replaced};
use symbols::Symbols;
use synctex::Place;
use tauri::ipc::Response;
use tauri::{AppHandle, Manager, RunEvent, State, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
use versions::{Author, Change, Comparison, Downloads, Proposal, Resolution, Status, Synced, Version, Versions};

/// The open project folder. Only the folder dialog can change it, or a project just downloaded in a new
/// folder, so the web side cannot reach files the user did not choose.
#[derive(Default)]
struct Root(Mutex<Option<PathBuf>>);

impl Root {
    fn get(&self) -> Result<PathBuf, Error> {
        self.0.lock().unwrap().clone().ok_or(Error::Missing)
    }

    /// Returns the folder name.
    fn open(&self, folder: PathBuf) -> Result<String, Error> {
        let folder = folder.canonicalize()?;
        let name = folder.file_name().unwrap_or(folder.as_os_str()).to_string_lossy().into_owned();
        *self.0.lock().unwrap() = Some(folder);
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

/// Downloads a shared project in a new folder and opens it. Returns the folder name.
#[tauri::command(async)]
fn open_shared(
    app: AppHandle,
    root: State<Root>,
    folder: State<SharedFolder>,
    downloads: State<Downloads>,
    address: &str,
    name: &str,
) -> Result<String, Error> {
    root.open(downloads.download(&folder.get(&app)?, address, name)?)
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

#[tauri::command(async)]
fn add_comment(
    root: State<Root>,
    versions: State<Versions>,
    message: Message,
    author: Option<Author>,
) -> Result<(), Error> {
    let root = root.get()?;
    let name = versions.open(&root)?.author_name(author)?;
    comments::add(&root, message, name)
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
    trusted: bool,
) -> Result<Outcome, Error> {
    let cache = app.path().app_cache_dir().map_err(|_| Error::Io)?.join("build");
    compiler.compile(&root.get()?, path, shown, trusted, &cache)
}

#[tauri::command(async)]
fn read_pdf(compiler: State<Compiler>) -> Result<Response, Error> {
    compiler.read_pdf().map(Response::new)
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
fn stop_compile(compiler: State<Compiler>) {
    compiler.stop();
}

#[tauri::command(async)]
fn versions_status(root: State<Root>, versions: State<Versions>) -> Result<Status, Error> {
    versions.open(&root.get()?)?.status()
}

#[tauri::command(async)]
fn save_version(
    root: State<Root>,
    versions: State<Versions>,
    message: &str,
    author: Option<Author>,
) -> Result<(), Error> {
    versions.open(&root.get()?)?.save(message, author)
}

#[tauri::command(async)]
fn list_versions(root: State<Root>, versions: State<Versions>, skip: usize) -> Result<Vec<Version>, Error> {
    versions.open(&root.get()?)?.list(skip)
}

#[tauri::command(async)]
fn version_changes(
    root: State<Root>,
    versions: State<Versions>,
    id: &str,
    with_now: bool,
) -> Result<Vec<Change>, Error> {
    versions.open(&root.get()?)?.changes(id, with_now)
}

#[tauri::command(async)]
fn compare_file(
    root: State<Root>,
    versions: State<Versions>,
    id: &str,
    with_now: bool,
    change: Change,
) -> Result<Comparison, Error> {
    versions.open(&root.get()?)?.compare(id, with_now, &change)
}

/// Returns the files that stopped it, if any.
#[tauri::command(async)]
fn restore_version(
    root: State<Root>,
    versions: State<Versions>,
    id: &str,
    message: &str,
    before: &str,
    author: Option<Author>,
) -> Result<Vec<String>, Error> {
    versions.open(&root.get()?)?.restore(id, message, before, author)
}

#[tauri::command(async)]
fn sync_place(root: State<Root>, versions: State<Versions>) -> Result<String, Error> {
    versions.open(&root.get()?)?.place()
}

#[tauri::command(async)]
fn sync(
    root: State<Root>,
    versions: State<Versions>,
    message: &str,
    joined: &str,
    resolution: Option<Resolution>,
    author: Option<Author>,
) -> Result<Synced, Error> {
    versions.open(&root.get()?)?.sync(message, joined, resolution, author)
}

#[tauri::command(async)]
fn stop_sync(versions: State<Versions>) {
    versions.stop();
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Root::default())
        .manage(SharedFolder::default())
        .manage(Downloads::default())
        .manage(Compiler::default())
        .manage(Versions::default())
        .manage(LastReplacement::default())
        .invoke_handler(tauri::generate_handler![
            open_folder,
            shared_name,
            shared_folder,
            choose_shared_folder,
            open_shared,
            stop_shared,
            list_folder,
            read_file,
            save_file,
            save_copy,
            create_item,
            rename_item,
            remove_item,
            list_comments,
            add_comment,
            add_files,
            search_project,
            replace_in_project,
            undo_replacement,
            project_symbols,
            confirm,
            main_file,
            compile,
            read_pdf,
            find_in_pdf,
            stop_compile,
            versions_status,
            save_version,
            list_versions,
            version_changes,
            compare_file,
            restore_version,
            sync_place,
            sync,
            stop_sync
        ])
        .build(tauri::generate_context!())
        .expect("error while starting Postilla")
        .run(|app, event| {
            if let RunEvent::Exit = event {
                app.state::<Compiler>().stop();
                app.state::<Versions>().stop();
                app.state::<Downloads>().stop();
            }
        });
}

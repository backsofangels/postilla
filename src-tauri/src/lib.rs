mod compile;
mod project;
mod tools;
mod versions;

use std::path::PathBuf;
use std::sync::Mutex;

use compile::{Compiler, Outcome};
use project::{Entry, Error};
use tauri::ipc::Response;
use tauri::{AppHandle, Manager, RunEvent, State, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
use versions::{Author, Change, Comparison, Status, Version, Versions};

/// The open project folder. Only the folder dialog can change it, so the web
/// side cannot reach files the user did not choose.
#[derive(Default)]
struct Root(Mutex<Option<PathBuf>>);

impl Root {
    fn get(&self) -> Result<PathBuf, Error> {
        self.0.lock().unwrap().clone().ok_or(Error::Missing)
    }
}

/// Returns the folder name, or nothing if the user closes the dialog.
#[tauri::command(async)]
fn open_folder(window: WebviewWindow, root: State<Root>) -> Result<Option<String>, Error> {
    let Some(picked) = window.dialog().file().set_parent(&window).blocking_pick_folder() else {
        return Ok(None);
    };
    let folder = picked.into_path().map_err(|_| Error::Io)?.canonicalize()?;
    let name = folder.file_name().unwrap_or(folder.as_os_str()).to_string_lossy().into_owned();
    *root.0.lock().unwrap() = Some(folder);
    Ok(Some(name))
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
) -> Result<Outcome, Error> {
    let cache = app.path().app_cache_dir().map_err(|_| Error::Io)?.join("build");
    compiler.compile(&root.get()?, path, shown, &cache)
}

#[tauri::command(async)]
fn read_pdf(compiler: State<Compiler>) -> Result<Response, Error> {
    compiler.read_pdf().map(Response::new)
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

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Root::default())
        .manage(Compiler::default())
        .manage(Versions::default())
        .invoke_handler(tauri::generate_handler![
            open_folder,
            list_folder,
            read_file,
            save_file,
            save_copy,
            confirm,
            main_file,
            compile,
            read_pdf,
            stop_compile,
            versions_status,
            save_version,
            list_versions,
            version_changes,
            compare_file,
            restore_version
        ])
        .build(tauri::generate_context!())
        .expect("error while starting Postilla")
        .run(|app, event| {
            if let RunEvent::Exit = event {
                app.state::<Compiler>().stop();
            }
        });
}

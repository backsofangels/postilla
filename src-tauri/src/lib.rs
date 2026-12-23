mod project;

use std::path::PathBuf;
use std::sync::Mutex;

use project::{Entry, Error};
use tauri::{State, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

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

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Root::default())
        .invoke_handler(tauri::generate_handler![
            open_folder,
            list_folder,
            read_file,
            save_file,
            save_copy,
            confirm
        ])
        .run(tauri::generate_context!())
        .expect("error while running Postilla");
}

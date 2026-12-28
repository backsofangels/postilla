//! Looks for a newer Postilla on GitHub and installs it, only when the user says so.
//! The plugin checks the signature, and with it the version the package was signed for.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Deserialize;
use tauri::{AppHandle, State, Url, WebviewWindow};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::project::Error;

const STABLE: &str = "https://github.com/backsofangels/postilla/releases/latest/download/latest.json";
/// A release with a fixed tag, rewritten by the release workflow when a prerelease is published.
const BETA: &str = "https://github.com/backsofangels/postilla/releases/download/beta-channel/latest.json";
pub const DOWNLOAD_PAGE: &str = "https://github.com/backsofangels/postilla/releases";

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    Stable,
    Beta,
}

impl Channel {
    /// Beta also looks at the stable file: a stable release can be newer than the last beta.
    fn endpoints(self) -> &'static [&'static str] {
        match self {
            Channel::Stable => &[STABLE],
            Channel::Beta => &[STABLE, BETA],
        }
    }
}

#[derive(Default)]
pub struct Pending {
    /// What the last check found: the only thing that can be installed.
    found: Mutex<Option<Update>>,
    installing: AtomicBool,
    /// The new version is in place and starts at the next opening.
    installed: AtomicBool,
}

impl Pending {
    fn lock(&self) -> MutexGuard<'_, Option<Update>> {
        self.found.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Nothing while another installation is going on.
    fn start(&self) -> Option<Installing<'_>> {
        (!self.installing.swap(true, Ordering::SeqCst)).then(|| Installing(&self.installing))
    }
}

struct Installing<'a>(&'a AtomicBool);

impl Drop for Installing<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// False until the public key of the releases is in `tauri.conf.json`.
fn configured(pubkey: &str) -> bool {
    !pubkey.is_empty() && !pubkey.starts_with("SOSTITUIRE")
}

/// The highest version among the answers. Without one, every address must have answered: otherwise
/// nobody knows that this is the latest.
fn newest<T, E>(answers: Vec<Result<Option<T>, E>>, version: impl Fn(&T) -> &str) -> Result<Option<T>, Error> {
    let failed = answers.iter().any(Result::is_err);
    let found = answers.into_iter().filter_map(|answer| answer.ok().flatten());
    match found.max_by_key(|update| semver::Version::parse(version(update)).ok()) {
        None if failed => Err(Error::CheckFailed),
        newest => Ok(newest),
    }
}

/// Returns the new version, if there is one. Contacts GitHub.
#[tauri::command]
pub async fn check_update(
    app: AppHandle,
    pending: State<'_, Pending>,
    channel: Channel,
) -> Result<Option<String>, Error> {
    let key = app.config().plugins.0.get("updater").and_then(|updater| updater.get("pubkey"));
    if !key.and_then(|key| key.as_str()).is_some_and(configured) {
        return Err(Error::UpdatesOff);
    }
    let mut answers = Vec::new();
    for address in channel.endpoints() {
        answers.push(ask(&app, address).await);
    }
    let found = newest(answers, |update: &Update| &update.version)?;
    let version = found.as_ref().map(|update| update.version.clone());
    *pending.lock() = found;
    Ok(version)
}

async fn ask(app: &AppHandle, address: &str) -> Result<Option<Update>, tauri_plugin_updater::Error> {
    let updater = app
        .updater_builder()
        .endpoints(vec![Url::parse(address)?])?
        .timeout(Duration::from_secs(20))
        .build()?;
    updater.check().await
}

/// Asked here, with words the web side cannot change. False if the user said no; true if the new version is
/// in place. It does not restart: the web side saves again and then calls `restart_app`.
#[tauri::command]
pub async fn install_update(
    window: WebviewWindow,
    pending: State<'_, Pending>,
    language: String,
) -> Result<bool, Error> {
    let _installing = pending.start().ok_or(Error::UpdateFailed)?;
    if pending.installed.load(Ordering::SeqCst) {
        return Ok(true);
    }
    let mut update = pending.lock().clone().ok_or(Error::UpdateFailed)?;
    let [question, yes, no] = crate::dialog_texts(&language, crate::UPDATE)?;
    let question = question.replace("{version}", &update.version);
    let agreed = tauri::async_runtime::spawn_blocking(move || crate::confirm(window, question, yes, no))
        .await
        .map_err(|_| Error::UpdateFailed)?;
    if !agreed {
        return Ok(false);
    }
    // A build from the sources is not a package: there is nothing to replace it with.
    if cfg!(debug_assertions) || (cfg!(target_os = "linux") && tauri::utils::platform::bundle_type().is_none()) {
        return Err(Error::UpdateFailed);
    }
    // Before downloading what could not be put there.
    #[cfg(windows)]
    portable::check_folder(&program()?)?;
    // The plugin leaves downloads without a limit.
    update.timeout = Some(Duration::from_secs(600));
    let package = update.download(|_, _| {}, || {}).await.map_err(|error| failed(&error))?;
    tauri::async_runtime::spawn_blocking(move || install(&update, &package))
        .await
        .map_err(|_| Error::UpdateFailed)??;
    pending.installed.store(true, Ordering::SeqCst);
    Ok(true)
}

/// Only after an installation: the web side alone cannot restart the app.
#[tauri::command]
pub fn restart_app(app: AppHandle, pending: State<'_, Pending>) {
    if pending.installed.load(Ordering::SeqCst) {
        app.request_restart();
    }
}

#[cfg(windows)]
fn program() -> Result<std::path::PathBuf, Error> {
    tauri::utils::platform::current_exe().map_err(|error| failed(&error))
}

fn failed(error: &dyn std::fmt::Display) -> Error {
    eprintln!("update: {error}");
    Error::UpdateFailed
}

/// Windows has no installer: the program in the zip takes the place of the running one.
#[cfg(windows)]
fn install(_: &Update, package: &[u8]) -> Result<(), Error> {
    portable::apply(package, &program()?, |from, to| std::fs::rename(from, to))
}

#[cfg(not(windows))]
fn install(update: &Update, package: &[u8]) -> Result<(), Error> {
    update.install(package).map_err(|error| failed(&error))
}

/// Removes what the last update left: the program of before, which could not be removed while it was running,
/// and the copies of one that was interrupted.
#[cfg(windows)]
pub fn clean_up() {
    if let Ok(exe) = program() {
        portable::clean_up(&exe);
    }
}

// Built for tests everywhere, so that Linux checks it too.
#[cfg(any(windows, test))]
mod portable {
    use std::io::{self, Cursor, Read, Write};
    use std::path::{Path, PathBuf};

    use super::failed;
    use crate::project::Error;

    /// How the new program is called until it takes the place of the old one.
    pub const STAGED: &str = ".postilla-update-";
    const PROGRAM: &str = "postilla.exe";
    /// Replaced only if they are next to the program already.
    const DOCUMENTS: [&str; 3] = ["LICENSE", "THIRD-PARTY-LICENSES.txt", "LEGGIMI.txt"];

    pub fn old(exe: &Path) -> PathBuf {
        exe.with_extension("exe.old")
    }

    type Files = Vec<(&'static str, Vec<u8>)>;

    /// Takes the files with these names, at the top of the zip or in its one folder. The paths in the zip
    /// are never used to write.
    fn read(zip: &[u8]) -> io::Result<Files> {
        let mut archive = zip::ZipArchive::new(Cursor::new(zip))?;
        let mut files = Files::new();
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index)?;
            let name = entry.name().map_err(io::Error::other)?;
            let name = name.split_once('/').map_or(&*name, |(_, rest)| rest);
            let Some(known) = [PROGRAM].into_iter().chain(DOCUMENTS).find(|known| *known == name) else {
                continue;
            };
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes)?;
            files.push((known, bytes));
        }
        Ok(files)
    }

    fn staging(folder: &Path) -> io::Result<tempfile::NamedTempFile> {
        tempfile::Builder::new().prefix(STAGED).suffix(".tmp").tempfile_in(folder)
    }

    /// Whether a new program can be written next to `exe`.
    pub fn check_folder(exe: &Path) -> Result<(), Error> {
        let folder = exe.parent().ok_or(Error::UpdateFolder)?;
        staging(folder).map(drop).map_err(|error| {
            eprintln!("update: {error}");
            Error::UpdateFolder
        })
    }

    pub fn clean_up(exe: &Path) {
        // Not there, most of the times.
        let _ = std::fs::remove_file(old(exe));
        let Some(entries) = exe.parent().and_then(|folder| std::fs::read_dir(folder).ok()) else { return };
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with(STAGED) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// Puts the program of `zip` in the place of `exe`. After an error the old one is still there, unless
    /// the error is `UpdateBroken`.
    pub fn apply(zip: &[u8], exe: &Path, rename: impl Fn(&Path, &Path) -> io::Result<()>) -> Result<(), Error> {
        let folder = exe.parent().ok_or(Error::UpdateFailed)?;
        // Left broken by a try before: the old program must not be touched.
        if !exe.exists() {
            return Err(Error::UpdateBroken);
        }
        let files = read(zip).map_err(|error| failed(&error))?;
        let (_, program) = files.iter().find(|(name, _)| *name == PROGRAM).ok_or(Error::UpdateFailed)?;
        // Written whole next to the program first.
        let staged = write(folder, program).map_err(|error| failed(&error))?;
        swap(&staged, exe, rename)?;
        for (name, bytes) in files.iter().filter(|(name, _)| *name != PROGRAM) {
            let path = folder.join(name);
            // The program is already the new one: a text that stays old is no reason to fail.
            if path.is_file()
                && let Err(error) = crate::project::replace_or_create(&path, bytes)
            {
                eprintln!("update: {name}: {error:?}");
            }
        }
        Ok(())
    }

    fn write(folder: &Path, program: &[u8]) -> io::Result<PathBuf> {
        let mut staged = staging(folder)?;
        staged.write_all(program)?;
        staged.as_file().sync_all()?;
        // `keep` also removes the "temporary" mark of Windows, which would stay on the program.
        let (_, path) = staged.keep().map_err(|error| error.error)?;
        Ok(path)
    }

    /// A running program cannot be overwritten on Windows, but it can be renamed.
    fn swap(new: &Path, exe: &Path, rename: impl Fn(&Path, &Path) -> io::Result<()>) -> Result<(), Error> {
        let old = old(exe);
        let _ = std::fs::remove_file(&old);
        let error = match rename(exe, &old) {
            Ok(()) => match rename(new, exe) {
                Ok(()) => return Ok(()),
                Err(error) => {
                    if let Err(back) = rename(&old, exe) {
                        // No program under its name: the new copy stays too.
                        eprintln!("update: {error}; {back}");
                        return Err(Error::UpdateBroken);
                    }
                    error
                }
            },
            Err(error) => error,
        };
        let _ = std::fs::remove_file(new);
        Err(failed(&error))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::{Cursor, Write};
    use std::path::Path;

    use super::*;

    #[test]
    fn beta_looks_at_both_channels_and_the_highest_version_wins() {
        assert_eq!(Channel::Stable.endpoints(), [STABLE]);
        assert_eq!(Channel::Beta.endpoints(), [STABLE, BETA]);
        let best = |answers: Vec<Result<Option<&'static str>, ()>>| newest(answers, |version| version);
        assert_eq!(best(vec![Ok(Some("0.10.0")), Ok(Some("0.10.0-beta.2"))]), Ok(Some("0.10.0")));
        assert_eq!(best(vec![Ok(Some("0.9.9")), Ok(Some("0.10.0-beta.10"))]), Ok(Some("0.10.0-beta.10")));
        assert_eq!(best(vec![Ok(None), Ok(Some("0.10.0-beta.1"))]), Ok(Some("0.10.0-beta.1")));
        assert_eq!(best(vec![Ok(None), Ok(None)]), Ok(None));
        // A new version is offered, but without one a silent address does not mean "latest".
        assert_eq!(best(vec![Ok(Some("0.10.0")), Err(())]), Ok(Some("0.10.0")));
        assert_eq!(best(vec![Ok(None), Err(())]), Err(Error::CheckFailed));
        assert_eq!(best(vec![Err(()), Err(())]), Err(Error::CheckFailed));
    }

    #[test]
    fn installs_once_at_a_time() {
        let pending = Pending::default();
        let first = pending.start();
        assert!(first.is_some() && pending.start().is_none());
        drop(first);
        assert!(pending.start().is_some());
    }

    #[test]
    fn keeps_the_new_copy_when_the_old_one_cannot_come_back() {
        let folder = tempfile::tempdir().unwrap();
        let exe = folder.path().join("postilla.exe");
        fs::write(&exe, "old").unwrap();
        let zip = zip_of(&[("p/postilla.exe", "new")]);
        // Only the first rename works.
        let only_away = |from: &Path, to: &Path| {
            if from != exe {
                return Err(std::io::ErrorKind::PermissionDenied.into());
            }
            fs::rename(from, to)
        };
        assert_eq!(portable::apply(&zip, &exe, only_away), Err(Error::UpdateBroken));
        let copies = || {
            fs::read_dir(folder.path())
                .unwrap()
                .filter(|entry| entry.as_ref().unwrap().file_name().to_string_lossy().starts_with(portable::STAGED))
                .count()
        };
        assert_eq!(copies(), 1);
        // Another try does not touch what is left.
        assert_eq!(portable::apply(&zip, &exe, rename), Err(Error::UpdateBroken));
        assert_eq!(fs::read_to_string(portable::old(&exe)).unwrap(), "old");
        // Renamed back by hand, the next start cleans up.
        fs::rename(portable::old(&exe), &exe).unwrap();
        portable::clean_up(&exe);
        assert_eq!(copies(), 0);
        assert_eq!(fs::read_to_string(&exe).unwrap(), "old");
    }

    #[test]
    fn tries_the_folder_before_downloading() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(portable::check_folder(&folder.path().join("postilla.exe")), Ok(()));
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
        let nowhere = folder.path().join("missing").join("postilla.exe");
        assert_eq!(portable::check_folder(&nowhere), Err(Error::UpdateFolder));
    }

    #[test]
    fn does_nothing_without_a_key_and_wants_the_signed_version() {
        assert!(!configured("") && !configured("SOSTITUIRE_CON_LA_CHIAVE_PUBBLICA"));
        let config: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(config["plugins"]["updater"]["requireSignedVersion"], true);
    }

    fn zip_of(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, text) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
        fs::rename(from, to)
    }

    #[test]
    fn takes_only_the_known_names_from_the_zip() {
        let outer = tempfile::tempdir().unwrap();
        let folder = outer.path().join("app");
        fs::create_dir(&folder).unwrap();
        let exe = folder.join("postilla.exe");
        fs::write(&exe, "old").unwrap();
        fs::write(folder.join("LICENSE"), "old").unwrap();
        let zip = zip_of(&[
            ("postilla-v1/postilla.exe", "new"),
            ("postilla-v1/LICENSE", "new licence"),
            // Not there before, so not added.
            ("postilla-v1/LEGGIMI.txt", "read me"),
            ("postilla-v1/other.dll", "no"),
            ("../escaped.txt", "no"),
            ("a/b/postilla.exe", "no"),
        ]);
        portable::apply(&zip, &exe, rename).unwrap();
        assert_eq!(fs::read_to_string(&exe).unwrap(), "new");
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            // FILE_ATTRIBUTE_TEMPORARY
            assert_eq!(fs::metadata(&exe).unwrap().file_attributes() & 0x100, 0);
        }
        assert_eq!(fs::read_to_string(folder.join("LICENSE")).unwrap(), "new licence");
        assert_eq!(fs::read_to_string(portable::old(&exe)).unwrap(), "old");
        let mut names: Vec<_> = fs::read_dir(&folder).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, ["LICENSE", "postilla.exe", "postilla.exe.old"]);
        assert_eq!(fs::read_dir(outer.path()).unwrap().count(), 1);
    }

    #[test]
    fn keeps_the_old_program_when_the_replacement_fails() {
        let folder = tempfile::tempdir().unwrap();
        let exe = folder.path().join("postilla.exe");
        fs::write(&exe, "old").unwrap();
        fs::write(folder.path().join("LICENSE"), "old").unwrap();
        let unchanged = || {
            assert_eq!(fs::read_to_string(&exe).unwrap(), "old");
            assert_eq!(fs::read_to_string(folder.path().join("LICENSE")).unwrap(), "old");
            assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
        };
        assert!(portable::apply(b"not a zip", &exe, rename).is_err());
        unchanged();
        assert!(portable::apply(&zip_of(&[("p/LICENSE", "new")]), &exe, rename).is_err());
        unchanged();
        // The old one is already moved away when the new one does not get in.
        let zip = zip_of(&[("p/postilla.exe", "new"), ("p/LICENSE", "new")]);
        let new_stays_out = |from: &Path, to: &Path| {
            if to == exe && from != portable::old(&exe) {
                return Err(std::io::ErrorKind::PermissionDenied.into());
            }
            fs::rename(from, to)
        };
        assert!(portable::apply(&zip, &exe, new_stays_out).is_err());
        unchanged();
        // Nor when the old one cannot be moved at all.
        assert!(portable::apply(&zip, &exe, |_, _| Err(std::io::ErrorKind::PermissionDenied.into())).is_err());
        unchanged();
    }
}

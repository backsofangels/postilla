//! Reads and writes the files of the open project, without ever losing text.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use serde::Serialize;
use tempfile::NamedTempFile;

pub const MAX_BYTES: u64 = 10 * 1024 * 1024;

/// Codes only: the sentences are in the translation files.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Error {
    Outside,
    Missing,
    NotText,
    TooBig,
    Changed,
    ReadOnly,
    NoMain,
    NoEngine,
    Stopped,
    BadName,
    BadAddress,
    Exists,
    InUse,
    NoTrash,
    NoGit,
    GitBusy,
    GitOwner,
    GitRefused,
    GitLocked,
    NoAuthor,
    NoChanges,
    NoShared,
    NoCounterpart,
    NoAccess,
    Offline,
    Untrusted,
    NotSent,
    PushRefused,
    /// Git settings of the folder that cannot be neutralised.
    UnsafeSettings,
    /// The shared project is not on a server: a folder, a network drive or an old protocol.
    OnlyServers,
    Unrelated,
    OldGit,
    /// Git is there but does not answer.
    BrokenGit,
    SignInAgain,
    Denied,
    Expired,
    Insecure,
    BadKey,
    NameTaken,
    NotEmpty,
    AlreadyShared,
    /// Shared with more than one place, and none of them is the usual one.
    Unclear,
    InsideAnother,
    /// The file that GitHub would refuse, now and in every later version.
    TooHeavy(String),
    NoPerson,
    NeedUsername,
    NotOwner,
    TooMany,
    /// An answer nobody expected.
    Service,
    /// The installer of the system could not be started.
    InstallFailed,
    /// This build has no key to check updates with.
    UpdatesOff,
    /// The check or the installation of an update did not work: the app is as before.
    UpdateFailed,
    /// Nobody could say whether there is a new version.
    CheckFailed,
    /// The folder of the program cannot be written, so it cannot be updated.
    #[cfg_attr(not(windows), allow(dead_code))]
    UpdateFolder,
    /// The program is no longer under its name: the user has to rename it back.
    #[cfg_attr(not(windows), allow(dead_code))]
    UpdateBroken,
    Io,
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::NotFound => Error::Missing,
            io::ErrorKind::AlreadyExists => Error::Exists,
            // Windows says "sharing violation" or "lock violation" for a file open elsewhere.
            _ if cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33)) => Error::InUse,
            _ => Error::Io,
        }
    }
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Entry {
    name: String,
    /// Relative to the project, always with `/`.
    path: String,
    folder: bool,
}

/// `root` must be canonical. Refuses links, what is outside, and the history of Git.
pub fn resolve(root: &Path, path: &str) -> Result<PathBuf, Error> {
    // One name at a time and before following anything: Windows contacts the server of a network
    // path, or of a link to one, just to look at it.
    let mut full = root.to_owned();
    for part in Path::new(path).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir if full != root => {
                full.pop();
            }
            Component::Normal(name) => {
                full.push(name);
                if fs::symlink_metadata(&full)?.is_symlink() {
                    return Err(Error::Outside);
                }
            }
            _ => return Err(Error::Outside),
        }
    }
    let full = full.canonicalize()?;
    let inside = full.strip_prefix(root).map_err(|_| Error::Outside)?;
    // After `canonicalize`, so that short names are seen for what they are.
    if inside.components().any(|part| part.as_os_str().eq_ignore_ascii_case(".git")) {
        return Err(Error::Outside);
    }
    Ok(full)
}

/// Relative to the project, always with `/`.
pub fn relative(root: &Path, file: &Path) -> Result<String, Error> {
    let path = file.strip_prefix(root).map_err(|_| Error::Outside)?;
    Ok(path.to_string_lossy().replace('\\', "/"))
}

/// Every file below `folder`, except in hidden folders.
pub fn walk(folder: &Path, visit: &mut impl FnMut(&Path)) {
    for item in fs::read_dir(folder).into_iter().flatten().flatten() {
        let Ok(kind) = item.file_type() else { continue };
        if kind.is_file() {
            visit(&item.path());
        } else if kind.is_dir() && !item.file_name().to_string_lossy().starts_with('.') {
            walk(&item.path(), visit);
        }
    }
}

/// One level only, folders first. Hidden entries such as `.git` are left out.
pub fn list(root: &Path, path: &str) -> Result<Vec<Entry>, Error> {
    let mut entries = Vec::new();
    for item in fs::read_dir(resolve(root, path)?)? {
        let item = item?;
        let Ok(name) = item.file_name().into_string() else { continue };
        if name.starts_with('.') {
            continue;
        }
        entries.push(Entry {
            path: if path.is_empty() { name.clone() } else { format!("{path}/{name}") },
            // Does not follow links: one is listed as a file, and cannot be opened.
            folder: item.file_type()?.is_dir(),
            name,
        });
    }
    entries.sort_by_key(|e| (!e.folder, e.name.to_lowercase()));
    Ok(entries)
}

pub fn read(root: &Path, path: &str) -> Result<String, Error> {
    read_full(&resolve(root, path)?)
}

/// Only a regular file, not a link nor a device, and never more than `max` bytes.
pub fn read_bounded(file: &Path, max: u64) -> Result<Vec<u8>, Error> {
    // Before opening: opening a pipe can block.
    if !fs::symlink_metadata(file)?.is_file() {
        return Err(Error::NotText);
    }
    let mut bytes = Vec::new();
    File::open(file)?.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max { Err(Error::TooBig) } else { Ok(bytes) }
}

fn read_full(file: &Path) -> Result<String, Error> {
    // Strict on purpose: a lossy read would damage the file at the next save.
    String::from_utf8(read_bounded(file, MAX_BYTES)?).map_err(|_| Error::NotText)
}

/// Writes only if the file still contains `expected`, the text last seen by the editor.
pub fn save(root: &Path, path: &str, text: &str, expected: &str) -> Result<(), Error> {
    let file = resolve(root, path)?;
    let permissions = fs::metadata(&file)?.permissions();
    if permissions.readonly() {
        return Err(Error::ReadOnly);
    }
    match read_full(&file) {
        Ok(current) if current == expected => {}
        Ok(_) | Err(Error::NotText | Error::TooBig) => return Err(Error::Changed),
        Err(e) => return Err(e),
    }
    replace(&file, text.as_bytes(), Some(permissions))
}

/// For a file the user picked in a dialog, which may not exist yet.
pub fn replace_or_create(file: &Path, bytes: &[u8]) -> Result<(), Error> {
    let permissions = match fs::metadata(file) {
        Ok(metadata) => Some(metadata.permissions()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    if permissions.as_ref().is_some_and(Permissions::readonly) {
        return Err(Error::ReadOnly);
    }
    replace(file, bytes, permissions)
}

/// Write aside, then replace: a crash leaves the old file or the new one, never half.
/// shortcut: on Unix a new file is readable by its owner only; set a mode if Postilla ships there.
fn replace(file: &Path, bytes: &[u8], permissions: Option<Permissions>) -> Result<(), Error> {
    let mut temp = NamedTempFile::with_prefix_in(".postilla-", file.parent().ok_or(Error::Io)?)?;
    temp.write_all(bytes)?;
    if let Some(permissions) = permissions {
        temp.as_file().set_permissions(permissions)?;
    }
    temp.as_file().sync_all()?;
    temp.persist(file).map_err(|e| Error::from(e.error))?;
    Ok(())
}

/// Saves next to the original with the first free name (`main-2.tex`) and returns its path.
pub fn save_copy(root: &Path, path: &str, text: &str) -> Result<String, Error> {
    // Not a split on `/`: on Windows `\` and drive letters also lead to other folders.
    let folder = Path::new(path).parent().and_then(Path::to_str).ok_or(Error::Outside)?;
    let name = Path::new(path).file_name().and_then(OsStr::to_str).ok_or(Error::Outside)?;
    let parent = resolve(root, folder)?;
    let (stem, extension) = name.rsplit_once('.').map_or((name, String::new()), |(s, e)| (s, format!(".{e}")));
    let (copy, mut file) = create_free(&parent, stem, &extension, 2)?;
    if let Err(e) = file.write_all(text.as_bytes()).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(parent.join(&copy));
        return Err(e.into());
    }
    Ok(if folder.is_empty() { copy } else { format!("{folder}/{copy}") })
}

/// Creates the first free one of `name`, `name-2`, `name-3`, counting from `first`.
pub fn create_free(folder: &Path, stem: &str, extension: &str, first: usize) -> Result<(String, File), Error> {
    for n in first..1000 {
        let name = if n == 1 { format!("{stem}{extension}") } else { format!("{stem}-{n}{extension}") };
        match OpenOptions::new().write(true).create_new(true).open(folder.join(&name)) {
            Ok(file) => return Ok((name, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
    }
    Err(Error::Io)
}

/// A folder link that needs no privilege: a junction on Windows.
#[cfg(test)]
pub fn link_folder(target: &Path, link: &Path) {
    #[cfg(windows)]
    {
        let command = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(link).arg(target).output();
        assert!(command.unwrap().status.success());
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// A project in a folder with spaces and accents, next to a file outside it.
    fn project() -> (TempDir, PathBuf) {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("Articolo perché no");
        fs::create_dir_all(root.join("capitoli")).unwrap();
        fs::create_dir(root.join(".git")).unwrap();
        fs::write(root.join("main.tex"), "Perché\r\nsì\r\n").unwrap();
        fs::write(root.join("capitoli/metodo.tex"), "Metodo\n").unwrap();
        fs::write(temp.path().join("fuori.tex"), "fuori").unwrap();
        let root = root.canonicalize().unwrap();
        (temp, root)
    }

    #[test]
    fn lists_folders_first_and_hides_git() {
        let (_temp, root) = project();
        let paths = |p| list(&root, p).unwrap().into_iter().map(|e| e.path).collect::<Vec<_>>();
        assert_eq!(paths(""), ["capitoli", "main.tex"]);
        assert_eq!(paths("capitoli"), ["capitoli/metodo.tex"]);
    }

    #[test]
    fn saves_exact_bytes_and_leaves_no_other_file() {
        let (_temp, root) = project();
        let before = read(&root, "main.tex").unwrap();
        save(&root, "main.tex", "Perché\r\nno\r\n", &before).unwrap();
        assert_eq!(fs::read(root.join("main.tex")).unwrap(), "Perché\r\nno\r\n".as_bytes());
        save(&root, "capitoli/metodo.tex", "", "Metodo\n").unwrap();
        assert_eq!(fs::read(root.join("capitoli/metodo.tex")).unwrap(), b"");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 3);
    }

    #[test]
    fn a_picked_file_is_created_or_replaced_whole() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("a.pdf");
        for bytes in [&b"primo, lungo"[..], b"due"] {
            replace_or_create(&file, bytes).unwrap();
            assert_eq!(fs::read(&file).unwrap(), bytes);
        }
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    }

    #[test]
    fn refuses_paths_outside_the_project() {
        let (temp, root) = project();
        let absolute = temp.path().join("fuori.tex");
        for path in ["../fuori.tex", "capitoli/../../fuori.tex", absolute.to_str().unwrap()] {
            assert_eq!(read(&root, path), Err(Error::Outside), "{path}");
            assert_eq!(save(&root, path, "x", "fuori"), Err(Error::Outside), "{path}");
            assert_eq!(save_copy(&root, path, "x"), Err(Error::Outside), "{path}");
        }
        #[cfg(windows)]
        assert_eq!(save_copy(&root, "..\\fuori.tex", "x"), Err(Error::Outside));
        assert_eq!(list(&root, ".."), Err(Error::Outside));
        assert_eq!(fs::read(absolute).unwrap(), b"fuori");
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 2);
    }

    #[test]
    fn keeps_out_of_the_git_folder_and_off_the_network() {
        let (_temp, root) = project();
        fs::write(root.join(".git/config"), "x").unwrap();
        fs::write(root.join(".gitignore"), "x").unwrap();
        for path in [".git/config", ".GIT/config", "capitoli/../.git/config"] {
            // Where names are case sensitive, the second one is simply not there.
            let expected = if root.join(path).exists() { Error::Outside } else { Error::Missing };
            assert_eq!(read(&root, path).err(), Some(expected), "{path}");
        }
        assert_eq!(save(&root, ".git/config", "y", "x"), Err(Error::Outside));
        assert_eq!(save_copy(&root, ".git/config", "y"), Err(Error::Outside));
        assert_eq!(read(&root, "//example.invalid/x"), Err(Error::Outside));
        assert_eq!(read(&root, ".gitignore").unwrap(), "x");
        assert_eq!(read(&root, "capitoli/../main.tex").unwrap(), "Perché\r\nsì\r\n");
    }

    #[test]
    fn follows_no_link() {
        let (temp, root) = project();
        let outside = temp.path().join("altrove");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("a.tex"), "fuori").unwrap();
        // `temp.path()` as it is: a junction takes no `\\?\` target.
        link_folder(&outside, &temp.path().join("Articolo perché no").join("link"));
        assert_eq!(read(&root, "link/a.tex"), Err(Error::Outside));
        assert_eq!(list(&root, "link"), Err(Error::Outside));
        assert_eq!(save_copy(&root, "link/a.tex", "x"), Err(Error::Outside));
        assert!(list(&root, "").unwrap().iter().any(|e| e.name == "link" && !e.folder));
    }

    #[test]
    fn reads_only_small_regular_files() {
        let (_temp, root) = project();
        assert_eq!(read_bounded(&root.join("capitoli/metodo.tex"), 7).unwrap(), b"Metodo\n");
        assert_eq!(read_bounded(&root.join("capitoli/metodo.tex"), 6), Err(Error::TooBig));
        assert_eq!(read_bounded(&root.join("capitoli"), 6), Err(Error::NotText));
    }

    #[test]
    fn refuses_text_that_is_not_utf8() {
        let (_temp, root) = project();
        fs::write(root.join("vecchio.tex"), b"perch\xe9").unwrap();
        assert_eq!(read(&root, "vecchio.tex"), Err(Error::NotText));
    }

    #[test]
    fn never_overwrites_a_file_changed_by_others() {
        let (_temp, root) = project();
        let before = read(&root, "main.tex").unwrap();
        for changed in [&b"di Marco"[..], b"perch\xe9"] {
            fs::write(root.join("main.tex"), changed).unwrap();
            assert_eq!(save(&root, "main.tex", "mio", &before), Err(Error::Changed));
            assert_eq!(fs::read(root.join("main.tex")).unwrap(), changed);
        }
        fs::remove_file(root.join("main.tex")).unwrap();
        assert_eq!(save(&root, "main.tex", "mio", &before), Err(Error::Missing));
    }

    /// pdfLaTeX opens its input like this: others may read and write, not replace.
    #[cfg(windows)]
    #[test]
    fn a_file_held_open_is_in_use_and_stays_whole() {
        use std::os::windows::fs::OpenOptionsExt;
        let (_temp, root) = project();
        let held = OpenOptions::new().read(true).share_mode(1 | 2).open(root.join("main.tex")).unwrap();
        assert_eq!(save(&root, "main.tex", "nuovo", "Perché\r\nsì\r\n"), Err(Error::InUse));
        assert_eq!(read(&root, "main.tex").unwrap(), "Perché\r\nsì\r\n");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 3, "no temporary file left");
        drop(held);
        save(&root, "main.tex", "nuovo", "Perché\r\nsì\r\n").unwrap();
        assert_eq!(read(&root, "main.tex").unwrap(), "nuovo");
    }

    #[test]
    fn refuses_a_read_only_file() {
        let (_temp, root) = project();
        let file = root.join("main.tex");
        let writable = fs::metadata(&file).unwrap().permissions();
        let mut locked = writable.clone();
        locked.set_readonly(true);
        fs::set_permissions(&file, locked).unwrap();
        let before = read(&root, "main.tex").unwrap();
        assert_eq!(save(&root, "main.tex", "mio", &before), Err(Error::ReadOnly));
        fs::set_permissions(&file, writable).unwrap();
    }

    #[test]
    fn copies_take_the_first_free_name() {
        let (_temp, root) = project();
        assert_eq!(save_copy(&root, "main.tex", "a").unwrap(), "main-2.tex");
        assert_eq!(save_copy(&root, "main.tex", "b").unwrap(), "main-3.tex");
        assert_eq!(save_copy(&root, "capitoli/metodo.tex", "c").unwrap(), "capitoli/metodo-2.tex");
        assert_eq!(fs::read(root.join("main-2.tex")).unwrap(), b"a");
    }
}

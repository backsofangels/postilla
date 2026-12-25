//! Creates, renames, deletes and adds files. Nothing here overwrites a file or deletes one for good.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::project::{Error, create_free, resolve};

const RESERVED: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];

/// Refused by Windows, or with a meaning of their own in LaTeX.
const FORBIDDEN: &str = r#"<>:"/\|?*%#{}~$&"#;

/// Names that work on every system, because the project is shared.
pub fn check_name(name: &str) -> Result<(), Error> {
    let stem = name.split('.').next().unwrap_or("").trim_end().to_uppercase();
    let port = stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.ends_with(|c: char| c.is_ascii_digit());
    let bad = name.trim().is_empty()
        || name.len() > 200
        || name.starts_with(['.', '-', ' '])
        || name.ends_with(['.', ' '])
        || name.chars().any(|c| c.is_control() || FORBIDDEN.contains(c))
        || port
        || RESERVED.contains(&stem.as_str());
    if bad { Err(Error::BadName) } else { Ok(()) }
}

/// The name without the signs that `check_name` refuses.
pub fn allowed(name: &str) -> String {
    name.replace(|c: char| c.is_control() || FORBIDDEN.contains(c), "-")
}

/// The item itself, even if it is a link: never what the link leads to, nor the project folder.
fn item(root: &Path, path: &str) -> Result<PathBuf, Error> {
    let relative = Path::new(path);
    let plain = |part: Component| matches!(part, Component::Normal(name) if !name.to_string_lossy().starts_with('.'));
    let (Some(parent), Some(name)) = (relative.parent(), relative.file_name()) else { return Err(Error::Outside) };
    if !relative.components().all(plain) {
        return Err(Error::Outside);
    }
    let full = resolve(root, parent.to_str().ok_or(Error::Outside)?)?.join(name);
    full.symlink_metadata()?;
    Ok(full)
}

fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() { name.to_owned() } else { format!("{folder}/{name}") }
}

pub fn free(target: &Path) -> Result<(), Error> {
    if target.symlink_metadata().is_ok() { Err(Error::Exists) } else { Ok(()) }
}

/// Returns the path of the new file or folder.
pub fn create(root: &Path, folder: &str, name: &str, is_folder: bool) -> Result<String, Error> {
    let mut name = name.trim().to_owned();
    if !is_folder && !name.contains('.') {
        name.push_str(".tex");
    }
    check_name(&name)?;
    let target = resolve(root, folder)?.join(&name);
    free(&target)?;
    if is_folder {
        fs::create_dir(target)?;
    } else {
        OpenOptions::new().write(true).create_new(true).open(target)?;
    }
    Ok(join(folder, &name))
}

/// Same folder, another name. Returns the new path.
pub fn rename(root: &Path, path: &str, name: &str) -> Result<String, Error> {
    let from = item(root, path)?;
    let mut name = name.trim().to_owned();
    if let Some(extension) = Path::new(path).extension().filter(|_| !name.contains('.') && !from.symlink_metadata().is_ok_and(|data| data.is_dir() || data.is_symlink() && from.extension().is_none())) {
        name = format!("{name}.{}", extension.to_string_lossy());
    }
    check_name(&name)?;
    let to = from.with_file_name(&name);
    // On Windows and macOS another case is the same file: there it is not in the way.
    // A link is never followed, not even to compare.
    let real = |path: &Path| path.symlink_metadata().is_ok_and(|data| !data.is_symlink());
    let same = real(&to) && real(&from) && to != from && to.canonicalize().ok() == from.canonicalize().ok();
    if !same {
        free(&to)?;
    }
    fs::rename(&from, &to)?;
    Ok(join(path.rsplit_once('/').map_or("", |(folder, _)| folder), &name))
}

/// Moves to the trash of the computer. If there is no trash, the item stays where it is.
// shortcut: `trash` is no longer maintained, replace it when a system update breaks it.
pub fn remove(root: &Path, path: &str) -> Result<(), Error> {
    trash::delete(item(root, path)?).map_err(|error| {
        eprintln!("trash: {error}");
        Error::NoTrash
    })
}

/// Copies files from the rest of the computer. Returns their paths.
pub fn add(root: &Path, folder: &str, sources: &[PathBuf]) -> Result<Vec<String>, Error> {
    let target = resolve(root, folder)?;
    sources
        .iter()
        .map(|source| {
            let name = allowed(&source.file_name().ok_or(Error::Missing)?.to_string_lossy());
            check_name(&name)?;
            let (stem, extension) = name.rsplit_once('.').map_or((&*name, String::new()), |(s, e)| (s, format!(".{e}")));
            let (copy, mut file) = create_free(&target, stem, &extension, 1)?;
            if let Err(error) = File::open(source).and_then(|mut from| io::copy(&mut from, &mut file)) {
                drop(file);
                let _ = fs::remove_file(target.join(&copy));
                return Err(error.into());
            }
            Ok(join(folder, &copy))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn project() -> (TempDir, PathBuf) {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("Tesi perché no");
        fs::create_dir_all(root.join("capitoli")).unwrap();
        fs::create_dir(root.join(".git")).unwrap();
        fs::write(root.join("main.tex"), "main").unwrap();
        fs::write(root.join("capitoli/metodo.tex"), "metodo").unwrap();
        fs::write(temp.path().join("fuori.png"), "fuori").unwrap();
        let root = root.canonicalize().unwrap();
        (temp, root)
    }

    #[test]
    fn creates_without_overwriting() {
        let (_temp, root) = project();
        assert_eq!(create(&root, "capitoli", " risultati ", false).unwrap(), "capitoli/risultati.tex");
        assert_eq!(create(&root, "", "note.md", false).unwrap(), "note.md");
        assert_eq!(create(&root, "", "figure", true).unwrap(), "figure");
        assert_eq!(create(&root, "", "main.tex", false), Err(Error::Exists));
        assert_eq!(create(&root, "..", "x", false), Err(Error::Outside));
        assert_eq!(fs::read(root.join("main.tex")).unwrap(), b"main");
    }

    #[test]
    fn refuses_names_that_do_not_work_everywhere() {
        for name in ["", " ", ".git", "-x.tex", "a/b", "a\\b", "..", "aux.tex", "Con", "com1.tex", "x.", "50%.tex", "a:b", "a\nb"] {
            assert_eq!(check_name(name), Err(Error::BadName), "{name:?}");
        }
        for name in ["Articolo (1) perché.tex", "auxiliary.tex", "a_b.c.tex", "comma.tex"] {
            assert_eq!(check_name(name), Ok(()), "{name}");
        }
    }

    #[test]
    fn renames_only_to_a_free_name() {
        let (_temp, root) = project();
        assert_eq!(rename(&root, "capitoli/metodo.tex", "Metodo").unwrap(), "capitoli/Metodo.tex");
        assert_eq!(fs::read_dir(root.join("capitoli")).unwrap().next().unwrap().unwrap().file_name(), "Metodo.tex");
        create(&root, "capitoli", "altro", false).unwrap();
        assert_eq!(rename(&root, "capitoli/altro.tex", "Metodo.tex"), Err(Error::Exists));
        assert_eq!(fs::read(root.join("capitoli/Metodo.tex")).unwrap(), b"metodo");
        assert_eq!(rename(&root, "capitoli", "main.tex"), Err(Error::Exists));
        assert_eq!(rename(&root, "capitoli", "parti").unwrap(), "parti");
        assert!(root.join("parti/Metodo.tex").is_file());
    }

    #[test]
    fn never_touches_the_project_folder_or_hidden_ones() {
        let (temp, root) = project();
        for path in ["", ".", "..", ".git", "capitoli/..", "capitoli/../.git", "../fuori.png", temp.path().to_str().unwrap()] {
            assert_eq!(rename(&root, path, "x"), Err(Error::Outside), "{path}");
            assert_eq!(remove(&root, path), Err(Error::Outside), "{path}");
        }
        assert!(root.join(".git").is_dir() && temp.path().join("fuori.png").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn renames_a_link_and_not_what_it_leads_to() {
        let (temp, root) = project();
        std::os::unix::fs::symlink(temp.path().join("fuori.png"), root.join("link.png")).unwrap();
        assert_eq!(rename(&root, "link.png", "altro.png").unwrap(), "altro.png");
        assert!(temp.path().join("fuori.png").is_file() && root.join("altro.png").is_symlink());
    }

    #[test]
    fn adds_a_copy_with_a_free_name() {
        let (temp, root) = project();
        let source = [temp.path().join("fuori.png")];
        assert_eq!(add(&root, "capitoli", &source).unwrap(), ["capitoli/fuori.png"]);
        fs::write(&source[0], "seconda").unwrap();
        assert_eq!(add(&root, "capitoli", &source).unwrap(), ["capitoli/fuori-2.png"]);
        assert_eq!(fs::read(root.join("capitoli/fuori.png")).unwrap(), b"fuori");
        assert_eq!(add(&root, "", &[temp.path().join("manca.png")]), Err(Error::Missing));
        assert!(!root.join("manca.png").exists());
    }

    /// Uses the real trash, and takes its own file out of it at the end.
    #[cfg(windows)]
    #[test]
    fn deleted_files_go_to_the_trash() {
        let (_temp, root) = project();
        remove(&root, "capitoli/metodo.tex").unwrap();
        assert!(!root.join("capitoli/metodo.tex").exists());
        let folder = crate::tools::plain(&root.join("capitoli"));
        let mine: Vec<_> = trash::os_limited::list().unwrap().into_iter().filter(|i| i.original_parent == folder).collect();
        assert_eq!(mine.len(), 1);
        trash::os_limited::purge_all(mine).unwrap();
    }
}

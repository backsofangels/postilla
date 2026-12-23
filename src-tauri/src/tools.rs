//! Finds and starts the programs Postilla relies on.

use std::env::{self, consts::EXE_SUFFIX};
use std::path::{Path, PathBuf};
use std::process::Command;

/// macOS does not give apps the search path of the terminal.
#[cfg(target_os = "macos")]
const EXTRA_FOLDERS: &[&str] = &["/Library/TeX/texbin", "/opt/homebrew/bin", "/usr/local/bin"];
#[cfg(not(target_os = "macos"))]
const EXTRA_FOLDERS: &[&str] = &[];

/// Absolute folders only: a relative one could run a program found inside the project.
pub fn search_path() -> Vec<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&path)
        .chain(EXTRA_FOLDERS.iter().map(PathBuf::from))
        .filter(|folder| folder.is_absolute())
        .collect()
}

pub fn program(folder: &Path, name: &str) -> PathBuf {
    folder.join(format!("{name}{EXE_SUFFIX}"))
}

/// Windows tools do not understand the `\\?\` form that `canonicalize` returns.
pub fn plain(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}").into(),
        None => text.strip_prefix(r"\\?\").unwrap_or(&text).into(),
    }
}

/// Safe search path, and no terminal window on Windows.
pub fn quiet(command: &mut Command) -> &mut Command {
    command.env("PATH", env::join_paths(search_path()).unwrap_or_default());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // Otherwise Windows prefers a program with the right name inside the project.
        command.env("NoDefaultCurrentDirectoryInExePath", "1");
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

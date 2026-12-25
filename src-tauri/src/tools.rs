//! Finds and starts the programs Postilla relies on.

use std::env::{self, consts::EXE_SUFFIX};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Mutex;

use crate::project::Error;

/// macOS does not give apps the search path of the terminal.
#[cfg(target_os = "macos")]
const EXTRA_FOLDERS: &[&str] = &["/opt/homebrew/bin", "/usr/local/bin"];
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

/// Safe search path unless the caller chose one, and no terminal window on Windows.
pub fn quiet(command: &mut Command) -> &mut Command {
    if !command.get_envs().any(|(name, _)| name == "PATH") {
        command.env("PATH", env::join_paths(search_path()).unwrap_or_default());
    }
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

/// Opens a page in the user's browser. `page` must come from `services`: nothing else is checked here.
pub fn browse(page: &str) -> Result<(), Error> {
    let command = if cfg!(windows) {
        &["rundll32", "url.dll,FileProtocolHandler"][..]
    } else if cfg!(target_os = "macos") {
        &["open"]
    } else {
        &["xdg-open"]
    };
    let mut child = quiet(Command::new(command[0]).args(&command[1..]).arg(page)).spawn()?;
    // Some of these stay until the browser closes.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Runs one program at a time and can stop it, with the programs it started.
#[derive(Default)]
pub struct Runner(Mutex<Process>);

#[derive(Default)]
struct Process {
    id: Option<u32>,
    stopped: bool,
}

impl Runner {
    /// Forgets an earlier `stop`.
    pub fn start(&self) {
        self.0.lock().unwrap().stopped = false;
    }

    pub fn stop(&self) {
        let mut process = self.0.lock().unwrap();
        process.stopped = true;
        if let Some(id) = process.id {
            kill_tree(id);
        }
    }

    /// After a `stop`, nothing runs until the next `start`.
    pub fn run(&self, command: &mut Command) -> Result<Output, Error> {
        let child = {
            let mut process = self.0.lock().unwrap();
            if process.stopped {
                return Err(Error::Stopped);
            }
            #[cfg(unix)]
            std::os::unix::process::CommandExt::process_group(command, 0);
            let child = quiet(command).spawn()?;
            process.id = Some(child.id());
            child
        };
        let output = child.wait_with_output();
        let mut process = self.0.lock().unwrap();
        process.id = None;
        if process.stopped { Err(Error::Stopped) } else { Ok(output?) }
    }
}

fn kill_tree(id: u32) {
    #[cfg(windows)]
    {
        // By its full path: a `taskkill` earlier on PATH is not the one of Windows.
        let windows = PathBuf::from(env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()));
        let taskkill = windows.join(r"System32\taskkill.exe");
        let _ = quiet(Command::new(taskkill).args(["/T", "/F", "/PID", &id.to_string()])).output();
    }
    #[cfg(unix)]
    let _ = Command::new("kill").args(["-KILL", "--", &format!("-{id}")]).output();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// MiKTeX gets its own folder first only while this holds.
    #[test]
    fn keeps_the_search_path_of_the_caller() {
        let mut command = Command::new("x");
        quiet(command.env("PATH", "a"));
        let path = command.get_envs().find(|(name, _)| *name == "PATH").and_then(|(_, value)| value);
        assert_eq!(path, Some("a".as_ref()));
    }
}

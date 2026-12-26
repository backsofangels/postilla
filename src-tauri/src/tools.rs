//! Finds and starts the programs Postilla relies on.

use std::env::{self, consts::EXE_SUFFIX};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Mutex;

use crate::project::Error;

/// Where the installers put Git and MiKTeX: an app already running does not see the new PATH.
/// macOS does not give apps the search path of the terminal at all.
fn extra_folders() -> Vec<PathBuf> {
    let under = |variable: &str, folder: &str| env::var_os(variable).map(|base| PathBuf::from(base).join(folder));
    if cfg!(windows) {
        [
            under("ProgramFiles", r"Git\cmd"),
            under("LOCALAPPDATA", r"Programs\Git\cmd"),
            under("LOCALAPPDATA", r"Programs\MiKTeX\miktex\bin\x64"),
            under("ProgramFiles", r"MiKTeX\miktex\bin\x64"),
        ]
        .into_iter()
        .flatten()
        .collect()
    } else if cfg!(target_os = "macos") {
        let fixed = ["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from);
        fixed.into_iter().chain(under("HOME", "bin")).collect()
    } else {
        Vec::new()
    }
}

/// Absolute folders only: a relative one could run a program found inside the project.
pub fn search_path() -> Vec<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&path)
        .chain(extra_folders())
        .filter(|folder| folder.is_absolute())
        .collect()
}

pub fn program(folder: &Path, name: &str) -> PathBuf {
    folder.join(format!("{name}{EXE_SUFFIX}"))
}

/// Also true through a link or junction, and when in doubt. `root` is canonical.
pub fn inside(path: &Path, root: &Path) -> bool {
    path.canonicalize().map_or(true, |path| path.starts_with(root))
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

/// Opens a page in the user's browser. `page` must be a constant or come from
/// `services`: nothing else is checked here.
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

/// What `install` can put on the computer.
#[derive(Clone, Copy, Debug, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Installable {
    Git,
    Miktex,
}

/// The winget of Windows, only from its own place: never one found on PATH or in a project.
pub fn winget() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let file = PathBuf::from(env::var_os("LOCALAPPDATA")?).join(r"Microsoft\WindowsApps\winget.exe");
    // An app execution alias: following it can fail although it starts.
    (file.is_absolute() && file.symlink_metadata().is_ok()).then_some(file)
}

/// The command that installs, or none where the app cannot. `os` is `env::consts::OS`.
pub fn installer(os: &str, what: Installable, winget: Option<&Path>) -> Option<Command> {
    match (os, what) {
        ("windows", _) => {
            let id = match what {
                Installable::Git => "Git.Git",
                Installable::Miktex => "MiKTeX.MiKTeX",
            };
            let windows = PathBuf::from(env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()));
            // Through `cmd /K`, so that the window stays open when winget finishes.
            let line = format!(r#"""{}" install --id {id} --exact --source winget""#, winget?.display());
            let mut command = Command::new(windows.join("System32").join("cmd.exe"));
            command.current_dir(&windows).args(["/D", "/S", "/K"]);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
                // As it is: `cmd` does not read the quoting that `arg` adds.
                command.raw_arg(line).creation_flags(CREATE_NEW_CONSOLE);
            }
            #[cfg(not(windows))]
            command.arg(line);
            Some(command)
        }
        ("macos", Installable::Git) => {
            let mut command = Command::new("/usr/bin/xcode-select");
            command.arg("--install").current_dir("/");
            Some(command)
        }
        _ => None,
    }
}

/// Starts the installer and does not wait for it.
pub fn launch(mut command: Command) -> Result<(), Error> {
    let mut child = command.spawn().map_err(|_| Error::InstallFailed)?;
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

    /// Only looks at the command: nothing is ever started.
    #[test]
    fn builds_only_the_fixed_install_commands() {
        let winget = Path::new(r"C:\Users\A B\winget.exe");
        for (what, id) in [(Installable::Git, "Git.Git"), (Installable::Miktex, "MiKTeX.MiKTeX")] {
            let command = installer("windows", what, Some(winget)).unwrap();
            assert!(Path::new(command.get_program()).ends_with("System32/cmd.exe"));
            assert!(command.get_current_dir().is_some());
            let line = format!(r#"""C:\Users\A B\winget.exe" install --id {id} --exact --source winget""#);
            assert_eq!(command.get_args().collect::<Vec<_>>(), ["/D", "/S", "/K", &line]);
            assert!(installer("windows", what, None).is_none());
            assert!(installer("linux", what, Some(winget)).is_none());
        }
        let command = installer("macos", Installable::Git, None).unwrap();
        assert_eq!(command.get_program(), "/usr/bin/xcode-select");
        assert_eq!(command.get_args().collect::<Vec<_>>(), ["--install"]);
        assert!(installer("macos", Installable::Miktex, None).is_none());
    }
}

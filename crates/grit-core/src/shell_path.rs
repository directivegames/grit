//! The PATH the user's own terminal has, for the programs grit runs.
//!
//! On macOS an app opened from the Finder or the Dock gets only
//! `/usr/bin:/bin:/usr/sbin:/sbin`. Git then cannot find what Homebrew put
//! elsewhere, such as git-lfs, gh or a credential helper, and `git status`
//! fails in a repo that uses LFS. So grit asks the login shell for its PATH
//! once and gives it to every git and gh it starts.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::sync::OnceLock;

/// The PATH to give programs grit starts, or `None` to keep grit's own.
/// The first call may take a moment on macOS while the shell starts, so call
/// it off the UI thread.
pub fn path() -> Option<&'static OsStr> {
    static PATH: OnceLock<Option<OsString>> = OnceLock::new();
    PATH.get_or_init(find).as_deref()
}

/// Sets the PATH of a command that runs one of the user's programs.
pub fn apply(command: &mut std::process::Command) {
    if let Some(path) = path() {
        command.env("PATH", path);
    }
}

#[cfg(target_os = "macos")]
fn find() -> Option<OsString> {
    /// Where Homebrew, MacPorts and installers put programs, in case the
    /// shell does not answer.
    const KNOWN: [&str; 3] = ["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"];
    let own = std::env::var_os("PATH").unwrap_or_default();
    let shell = from_shell().unwrap_or_default();
    let known = KNOWN.iter().map(PathBuf::from).filter(|dir| dir.is_dir());
    let merged = merge(
        std::env::split_paths(&shell)
            .chain(std::env::split_paths(&own))
            .chain(known),
    );
    let merged = std::env::join_paths(merged).ok()?;
    (merged != own).then_some(merged)
}

#[cfg(not(target_os = "macos"))]
fn find() -> Option<OsString> {
    None
}

/// The PATH an interactive login shell sets up, or `None` when the shell
/// fails or takes too long.
#[cfg(target_os = "macos")]
fn from_shell() -> Option<OsString> {
    use std::io::{BufRead as _, BufReader};
    use std::process::{Command, Stdio};
    use std::time::Duration;

    const MARK: &str = "__GRIT_PATH__";
    let shell = std::env::var_os("SHELL")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/zsh".into());
    // Interactive too, as a terminal is: many people set PATH in .zshrc.
    // The marks pick the answer out of whatever the startup files print.
    let script = format!("echo {MARK}; /usr/bin/printenv PATH; echo {MARK}");
    let mut child = Command::new(shell)
        .args(["-l", "-i", "-c", &script])
        .env("GRIT_RESOLVING_ENVIRONMENT", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    // Read on another thread so a shell that hangs, or a program it leaves
    // running with our pipe, cannot stop grit.
    std::thread::spawn(move || {
        let mut lines = BufReader::new(stdout).lines().map_while(Result::ok);
        let answer = lines
            .by_ref()
            .find(|line| line.trim() == MARK)
            .and_then(|_| lines.next())
            .filter(|line| line.trim() != MARK);
        let _ = tx.send(answer);
    });
    let answer = rx.recv_timeout(Duration::from_secs(5)).ok().flatten();
    let _ = child.kill();
    let _ = child.wait();
    answer
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .map(OsString::from)
}

/// The folders in order, each once, without empty entries.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn merge(dirs: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for dir in dirs {
        if !dir.as_os_str().is_empty() && !out.contains(&dir) {
            out.push(dir);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_keeps_the_first_of_each_folder_and_drops_empty_ones() {
        let dirs = ["/opt/homebrew/bin", "/usr/bin", "", "/bin", "/usr/bin"]
            .into_iter()
            .map(PathBuf::from);
        assert_eq!(
            merge(dirs),
            ["/opt/homebrew/bin", "/usr/bin", "/bin"].map(PathBuf::from)
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_login_shell_gives_a_path_with_the_system_folders() {
        let path = from_shell().expect("the login shell gives its PATH");
        assert!(std::env::split_paths(&path).any(|dir| dir == std::path::Path::new("/usr/bin")));
    }
}

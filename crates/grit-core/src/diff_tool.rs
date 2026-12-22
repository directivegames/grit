//! Opening a change in the user's own diff tool, the one `git difftool`
//! runs, so it sees the tool and settings the user gave git.

use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::preview::{self, Version, Versions};
use crate::status::{command, git};

/// Tools git knows that run in a terminal, which grit has none of.
const TERMINAL_TOOLS: [&str; 6] = [
    "vimdiff", "vimdiff1", "vimdiff2", "vimdiff3", "nvimdiff", "emerge",
];

/// The diff tool to use in `repo`: the one set in git (`diff.guitool`,
/// `diff.tool`, then `merge.tool`), a `difftool.<name>.cmd` the user wrote,
/// or else the first windowed tool git finds on this computer, such as
/// FileMerge on macOS. `None` when there is none.
pub fn diff_tool(repo: &Path) -> Option<String> {
    for key in ["diff.guitool", "diff.tool", "merge.tool"] {
        if let Some(name) = config(repo, &["--get", key]) {
            return Some(name);
        }
    }
    if let Some(cmds) = config(repo, &["--name-only", "--get-regexp", r"^difftool\..*\.cmd$"])
        // The repo's own comes last, after the user's and the system's.
        && let Some(name) = cmds
            .lines()
            .filter_map(|key| {
                key.strip_prefix("difftool.")
                    .and_then(|rest| rest.strip_suffix(".cmd"))
            })
            .next_back()
    {
        return Some(name.to_string());
    }
    let help = git(repo, &["difftool", "--tool-help"], None).ok()?;
    available_tools(&String::from_utf8_lossy(&help))
        .into_iter()
        .find(|tool| !TERMINAL_TOOLS.contains(&tool.as_str()))
}

fn config(repo: &Path, args: &[&str]) -> Option<String> {
    let mut full = vec!["config"];
    full.extend_from_slice(args);
    let out = git(repo, &full, None).ok()?;
    let text = String::from_utf8_lossy(&out).trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// The tools `git difftool --tool-help` lists as ready to use: the lines
/// indented twice under its first heading, before anything else.
fn available_tools(help: &str) -> Vec<String> {
    help.lines()
        .skip(1)
        .take_while(|line| line.starts_with("\t\t"))
        .filter_map(|line| line.split_whitespace().next())
        .map(str::to_string)
        .collect()
}

/// Shows the change from `versions.before` to `versions.after` in the diff
/// tool, and waits for it to close. A side that is missing, as for a new or
/// deleted file, shows as an empty file. A version in the work folder opens
/// as the file itself, so edits made in the tool are kept.
pub fn open(repo: &Path, versions: &Versions) -> Result<()> {
    let Some(tool) = diff_tool(repo) else {
        bail!("No diff tool is set. Set one with: git config --global diff.tool <name>");
    };
    let path = versions
        .after
        .as_ref()
        .or(versions.before.as_ref())
        .map(Version::path)
        .context("there is nothing to compare")?;
    let side = |version: &Option<Version>| match version {
        Some(version) => preview::on_disk(repo, version),
        None => preview::write_temp(path, b""),
    };
    let before = side(&versions.before)?;
    let after = side(&versions.after)?;
    let (before, after) = (before.to_string_lossy(), after.to_string_lossy());
    let tool_arg = format!("--tool={tool}");
    let args = [
        "difftool",
        "--no-index",
        "--no-prompt",
        &tool_arg,
        "--",
        &before,
        &after,
    ];
    // No slot of the limit on git processes: git waits for the user to
    // close the tool.
    let out = command(repo, &args)
        .output()
        .context("cannot run git; is it installed and on PATH?")?;
    // Like `git diff --no-index`, it says 1 when the files differ.
    if !matches!(out.status.code(), Some(0 | 1)) {
        let err = String::from_utf8_lossy(&out.stderr);
        // Git warns about line endings in the temp files and says the tool
        // died at a temp path; neither says why.
        let why: Vec<&str> = err
            .lines()
            .filter(|line| {
                !line.starts_with("warning:")
                    && !line.starts_with("fatal: external diff died")
                    && !line.trim().is_empty()
            })
            .collect();
        bail!(
            "the diff tool {tool} did not open {path}: {}",
            why.join(" ")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn run(repo: &Path, args: &[&str]) {
        git(repo, args, None).unwrap();
    }

    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        run(repo, &["init", "-q"]);
        run(repo, &["config", "user.name", "Test"]);
        run(repo, &["config", "user.email", "test@example.com"]);
        run(repo, &["config", "commit.gpgsign", "false"]);
        fs::write(repo.join("a.txt"), "one\n").unwrap();
        run(repo, &["add", "a.txt"]);
        run(repo, &["commit", "-q", "-m", "first"]);
        dir
    }

    #[test]
    fn available_tools_are_the_lines_under_the_first_heading() {
        let help = "'git difftool --tool=<tool>' may be set to one of the following:\n\
            \t\tp4merge          Use HelixCore P4Merge (requires a graphical session)\n\
            \t\tvimdiff          Use Vim\n\
            \n\
            \tuser-defined:\n\
            \t\tmine.cmd x \"$LOCAL\" \"$REMOTE\"\n\
            \n\
            The following tools are valid, but not currently available:\n\
            \t\tmeld             Use Meld (requires a graphical session)\n";
        assert_eq!(available_tools(help), ["p4merge", "vimdiff"]);
    }

    #[test]
    fn the_tool_set_in_git_comes_first_then_a_users_own_command() {
        let dir = repo();
        let repo = dir.path();
        run(repo, &["config", "difftool.mine.cmd", "true"]);
        assert_eq!(diff_tool(repo).as_deref(), Some("mine"));
        run(repo, &["config", "merge.tool", "kdiff3"]);
        assert_eq!(diff_tool(repo).as_deref(), Some("kdiff3"));
        run(repo, &["config", "diff.tool", "meld"]);
        assert_eq!(diff_tool(repo).as_deref(), Some("meld"));
    }

    #[test]
    fn open_gives_the_tool_the_committed_and_the_work_folder_file() {
        let dir = repo();
        let repo = dir.path();
        fs::write(repo.join("a.txt"), "two\n").unwrap();
        // The tool writes both files it is given, before then after.
        run(repo, &["config", "diff.tool", "record"]);
        run(
            repo,
            &[
                "config",
                "difftool.record.cmd",
                r#"cat "$LOCAL" "$REMOTE" > recorded.txt"#,
            ],
        );
        let versions = Versions {
            before: Some(Version::Head("a.txt".into())),
            after: Some(Version::WorkFolder("a.txt".into())),
        };
        open(repo, &versions).unwrap();
        let recorded = fs::read_to_string(repo.join("recorded.txt")).unwrap();
        assert_eq!(recorded.replace("\r\n", "\n"), "one\ntwo\n");
    }

    #[test]
    fn a_tool_that_does_not_exist_says_why() {
        let dir = repo();
        let repo = dir.path();
        fs::write(
            repo.join("a.txt"),
            "two
",
        )
        .unwrap();
        run(repo, &["config", "diff.tool", "nosuchtool"]);
        let versions = Versions {
            before: Some(Version::Head("a.txt".into())),
            after: Some(Version::WorkFolder("a.txt".into())),
        };
        let err = format!("{:#}", open(repo, &versions).unwrap_err());
        assert!(err.contains("nosuchtool"), "{err}");
        assert!(!err.contains("warning:"), "{err}");
    }

    #[test]
    fn a_new_file_is_compared_with_an_empty_one() {
        let dir = repo();
        let repo = dir.path();
        fs::write(repo.join("new.txt"), "fresh\n").unwrap();
        run(repo, &["config", "diff.tool", "record"]);
        run(
            repo,
            &[
                "config",
                "difftool.record.cmd",
                r#"cat "$LOCAL" "$REMOTE" > recorded.txt"#,
            ],
        );
        let versions = Versions {
            before: None,
            after: Some(Version::WorkFolder("new.txt".into())),
        };
        open(repo, &versions).unwrap();
        let recorded = fs::read_to_string(repo.join("recorded.txt")).unwrap();
        assert_eq!(recorded.replace("\r\n", "\n"), "fresh\n");
    }
}

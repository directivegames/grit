//! Local changes: what is staged and what is not, and the writes that move
//! files between the two and commit them.
//!
//! These go through the `git` command line rather than gix. Git then applies
//! the repo's own filters (line endings, Git LFS), hooks (pre-commit,
//! commit-msg) and config, exactly as it does in a terminal.

use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

use crate::diff::{DiffLine, FileDiff, LineKind, diff_bytes};
use crate::limit;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileState {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
    /// A file became a symlink or the other way round.
    TypeChanged,
    Untracked,
    /// A merge conflict. Listed with the unstaged files.
    Conflicted,
}

impl FileState {
    /// One letter, as `git status --short` shows it. Untracked is `?`, a conflict `!`.
    pub fn letter(self) -> &'static str {
        match self {
            FileState::Added => "A",
            FileState::Modified => "M",
            FileState::Deleted => "D",
            FileState::Renamed => "R",
            FileState::Copied => "C",
            FileState::TypeChanged => "T",
            FileState::Untracked => "?",
            FileState::Conflicted => "!",
        }
    }

    fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            b'A' => FileState::Added,
            b'M' => FileState::Modified,
            b'D' => FileState::Deleted,
            b'R' => FileState::Renamed,
            b'C' => FileState::Copied,
            b'T' => FileState::TypeChanged,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusEntry {
    /// Path from the top of the work folder, with `/` separators.
    pub path: String,
    /// The path before a rename or copy.
    pub old_path: Option<String>,
    pub state: FileState,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    /// The checked-out branch. `None` when HEAD is detached.
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    /// Changes in the index, ready to commit.
    pub staged: Vec<StatusEntry>,
    /// Changes only in the work folder, untracked files and conflicts.
    pub unstaged: Vec<StatusEntry>,
    /// Submodules with changes: a new commit checked out in them, or changes
    /// inside them. Paths as in `staged` and `unstaged`.
    pub submodules: Vec<String>,
}

impl Status {
    pub fn is_clean(&self) -> bool {
        self.staged.is_empty() && self.unstaged.is_empty()
    }
}

/// Runs `git status` in `repo`.
pub fn status(repo: &Path) -> Result<Status> {
    let out = git(
        repo,
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--untracked-files=all",
        ],
        None,
    )?;
    Ok(parse_status(&out))
}

/// What the repo list shows after a work folder's name.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mark {
    /// Anything to commit: staged or unstaged changes, conflicts or
    /// untracked files.
    pub changes: bool,
    /// Commits to push and to pull on the checked-out branch.
    pub ahead: u32,
    pub behind: u32,
}

/// The repo list's mark for the work folder at `repo`. Cheaper than
/// [`status`]: untracked folders are not listed file by file.
pub fn mark(repo: &Path) -> Result<Mark> {
    let out = git(
        repo,
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--untracked-files=normal",
        ],
        None,
    )?;
    Ok(parse_mark(&out))
}

/// Parses the `git status --porcelain=v2 -z --branch` that [`mark`] runs.
fn parse_mark(out: &[u8]) -> Mark {
    let mut mark = Mark::default();
    for record in out.split(|&b| b == 0).filter(|r| !r.is_empty()) {
        let Some(header) = record.strip_prefix(b"# ") else {
            mark.changes = true;
            continue;
        };
        let Some(ab) = header.strip_prefix(b"branch.ab ") else {
            continue;
        };
        for n in String::from_utf8_lossy(ab).split(' ') {
            if let Some(a) = n.strip_prefix('+') {
                mark.ahead = a.parse().unwrap_or(0);
            } else if let Some(b) = n.strip_prefix('-') {
                mark.behind = b.parse().unwrap_or(0);
            }
        }
    }
    mark
}

/// The mark of every repo in `repos`, read a few at a time. Repos that
/// cannot be read are left out.
pub fn marks(repos: &[std::path::PathBuf]) -> Vec<(std::path::PathBuf, Mark)> {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let next = AtomicUsize::new(0);
    let found = Mutex::new(Vec::new());
    let workers = repos.len().clamp(1, limit::BACKGROUND);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                while let Some(repo) = repos.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if let Ok(mark) = limit::background(|| mark(repo)) {
                        found.lock().unwrap().push((repo.clone(), mark));
                    }
                }
            });
        }
    });
    found.into_inner().unwrap()
}

/// Parses `git status --porcelain=v2 -z --branch`.
pub fn parse_status(out: &[u8]) -> Status {
    let mut status = Status::default();
    let mut records = out.split(|&b| b == 0).filter(|r| !r.is_empty());
    while let Some(record) = records.next() {
        let text = String::from_utf8_lossy(record);
        match record[0] {
            b'#' => {
                let mut parts = text.splitn(3, ' ').skip(1);
                match (parts.next(), parts.next()) {
                    (Some("branch.head"), Some(head)) if head != "(detached)" => {
                        status.branch = Some(head.into())
                    }
                    (Some("branch.upstream"), Some(up)) => status.upstream = Some(up.into()),
                    (Some("branch.ab"), Some(ab)) => {
                        for n in ab.split(' ') {
                            if let Some(a) = n.strip_prefix('+') {
                                status.ahead = a.parse().unwrap_or(0);
                            } else if let Some(b) = n.strip_prefix('-') {
                                status.behind = b.parse().unwrap_or(0);
                            }
                        }
                    }
                    _ => {}
                }
            }
            // 1 XY sub mH mI mW hH hI path
            b'1' => {
                let fields: Vec<&str> = text.splitn(9, ' ').collect();
                if let [_, xy, sub, .., path] = fields.as_slice() {
                    push_xy(&mut status, xy.as_bytes(), sub, path, None);
                }
            }
            // 2 XY sub mH mI mW hH hI Xscore path, then the old path as the next record
            b'2' => {
                let fields: Vec<&str> = text.splitn(10, ' ').collect();
                let old = records
                    .next()
                    .map(|r| String::from_utf8_lossy(r).into_owned());
                if let [_, xy, sub, .., path] = fields.as_slice() {
                    push_xy(&mut status, xy.as_bytes(), sub, path, old);
                }
            }
            // u XY sub m1 m2 m3 mW h1 h2 h3 path
            b'u' => {
                if let Some(path) = text.splitn(11, ' ').nth(10) {
                    status.unstaged.push(StatusEntry {
                        path: path.into(),
                        old_path: None,
                        state: FileState::Conflicted,
                    });
                }
            }
            b'?' => {
                if let Some(path) = text.get(2..) {
                    status.unstaged.push(StatusEntry {
                        path: path.into(),
                        old_path: None,
                        state: FileState::Untracked,
                    });
                }
            }
            _ => {}
        }
    }
    status.staged.sort_by(|a, b| a.path.cmp(&b.path));
    status.unstaged.sort_by(|a, b| a.path.cmp(&b.path));
    status
}

/// `X` is the index side, `Y` the work folder side; `.` means unchanged.
/// `sub` starts with `S` for a submodule.
fn push_xy(status: &mut Status, xy: &[u8], sub: &str, path: &str, old_path: Option<String>) {
    if sub.starts_with('S') && !status.submodules.iter().any(|p| p == path) {
        status.submodules.push(path.into());
    }
    if let Some(state) = xy.first().copied().and_then(FileState::from_code) {
        status.staged.push(StatusEntry {
            path: path.into(),
            old_path: old_path.clone(),
            state,
        });
    }
    if let Some(state) = xy.get(1).copied().and_then(FileState::from_code) {
        status.unstaged.push(StatusEntry {
            path: path.into(),
            old_path: None,
            state,
        });
    }
}

/// Stages files, including deletions: `git add -A -- <paths>`.
pub fn stage(repo: &Path, paths: &[String]) -> Result<()> {
    with_paths(repo, &["add", "-A"], paths)
}

/// Stages everything: `git add -A`.
pub fn stage_all(repo: &Path) -> Result<()> {
    git(repo, &["add", "-A"], None).map(drop)
}

/// Unstages files, keeping the work folder as it is.
pub fn unstage(repo: &Path, paths: &[String]) -> Result<()> {
    if has_head(repo) {
        with_paths(repo, &["restore", "--staged"], paths)
    } else {
        // Before the first commit there is no HEAD to restore from.
        with_paths(repo, &["rm", "--cached", "-r", "-q"], paths)
    }
}

/// Unstages everything.
pub fn unstage_all(repo: &Path) -> Result<()> {
    if has_head(repo) {
        git(repo, &["reset", "-q"], None).map(drop)
    } else {
        git(repo, &["rm", "--cached", "-r", "-q", "."], None).map(drop)
    }
}

/// Throws away the work-folder changes of unstaged `entries`: tracked files
/// go back to what is staged, untracked files are deleted. Staged changes
/// stay. This cannot be undone.
pub fn discard_unstaged(repo: &Path, entries: &[StatusEntry]) -> Result<()> {
    let (untracked, tracked): (Vec<&StatusEntry>, Vec<&StatusEntry>) = entries
        .iter()
        .partition(|e| e.state == FileState::Untracked);
    let paths: Vec<String> = tracked.iter().map(|e| e.path.clone()).collect();
    with_paths(repo, &["restore", "--worktree"], &paths)?;
    // `git clean` takes no path list from a file, so delete them here. Status
    // lists untracked files one by one; a folder is a nested repo, left alone.
    for entry in untracked {
        if entry.path.ends_with('/') {
            bail!("{} is a repo of its own: delete it yourself", entry.path);
        }
        let file = repo.join(&entry.path);
        std::fs::remove_file(&file).with_context(|| format!("cannot delete {}", file.display()))?;
    }
    Ok(())
}

/// Throws away staged `entries` and any unstaged changes to the same files:
/// they go back to HEAD, and files new in the index are deleted. This
/// cannot be undone.
pub fn discard_staged(repo: &Path, entries: &[StatusEntry]) -> Result<()> {
    // A rename restores both sides: the new path goes, the old one comes back.
    let paths: Vec<String> = entries
        .iter()
        .flat_map(|e| std::iter::once(e.path.clone()).chain(e.old_path.clone()))
        .collect();
    if has_head(repo) {
        with_paths(
            repo,
            &["restore", "--source=HEAD", "--staged", "--worktree"],
            &paths,
        )
    } else {
        // Before the first commit every staged file is new.
        with_paths(repo, &["rm", "--force", "-r", "-q"], &paths)
    }
}

/// Commits what is staged with `message`, running the repo's hooks. Returns git's output.
pub fn commit(repo: &Path, message: &str, amend: bool) -> Result<String> {
    if message.trim().is_empty() {
        bail!("the commit message is empty");
    }
    let mut args = vec!["commit", "--file=-"];
    if amend {
        args.push("--amend");
    }
    let out = git(repo, &args, Some(message.as_bytes()))?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

/// The full message of HEAD, to start an amend from.
pub fn head_message(repo: &Path) -> Result<String> {
    let out = git(repo, &["log", "-1", "--format=%B"], None)?;
    Ok(String::from_utf8_lossy(&out).trim_end().to_string())
}

/// The diff of one local change: index against HEAD when `staged`, else work folder against index.
pub fn local_diff(repo: &Path, entry: &StatusEntry, staged: bool) -> Result<FileDiff> {
    if entry.state == FileState::Untracked {
        let file = repo.join(&entry.path);
        if file.is_dir() {
            return Ok(FileDiff::Submodule);
        }
        // Read nothing that is too big to show.
        let size = std::fs::metadata(&file).map_or(0, |m| m.len());
        if size > crate::diff::MAX_BYTES {
            return Ok(FileDiff::TooLarge(crate::diff::size_text(size)));
        }
        let data =
            std::fs::read(&file).with_context(|| format!("cannot read {}", file.display()))?;
        return Ok(diff_bytes(b"", &data));
    }
    // A big file in the work folder: skip asking git for a diff as big.
    let size = std::fs::metadata(repo.join(&entry.path)).map_or(0, |m| m.len());
    if size > crate::diff::MAX_BYTES {
        return Ok(FileDiff::TooLarge(crate::diff::size_text(size)));
    }
    let mut args = vec!["diff", "--no-color", "--no-ext-diff", "--unified=3", "-M"];
    if staged {
        args.push("--cached");
    } else if entry.state == FileState::Conflicted && has_head(repo) {
        // A conflict has no single staged side to compare with, and git's
        // combined diff is hard to read: show the file, markers and all,
        // against the last commit.
        args.push("HEAD");
    }
    args.push("--");
    if let Some(old) = &entry.old_path {
        args.push(old);
    }
    args.push(&entry.path);
    let out = git(repo, &args, None)?;
    Ok(parse_unified(&String::from_utf8_lossy(&out)))
}

/// Turns `git diff` output for one file into diff lines.
pub fn parse_unified(text: &str) -> FileDiff {
    let mut lines = Vec::new();
    let (mut added, mut removed) = (0, 0);
    let (mut old_no, mut new_no) = (0u32, 0u32);
    let mut in_hunk = false;
    for raw in text.lines() {
        let line = raw.trim_end_matches('\r');
        if line.starts_with("Binary files ") || line.starts_with("GIT binary patch") {
            return FileDiff::Binary;
        }
        if let Some(rest) = line.strip_prefix("@@ ") {
            // @@ -a,b +c,d @@ optional context
            let mut nums = rest.split(' ');
            old_no = start_of(nums.next());
            new_no = start_of(nums.next());
            in_hunk = true;
            lines.push(DiffLine {
                kind: LineKind::Hunk,
                old_no: None,
                new_no: None,
                text: line.to_string(),
            });
            continue;
        }
        if !in_hunk {
            continue; // diff --git, index, ---, +++ headers
        }
        let (kind, text) = match line.as_bytes().first() {
            Some(b'+') => (LineKind::Added, &line[1..]),
            Some(b'-') => (LineKind::Removed, &line[1..]),
            Some(b' ') => (LineKind::Context, &line[1..]),
            None => (LineKind::Context, ""),
            _ => continue, // "\ No newline at end of file"
        };
        let (o, n) = match kind {
            LineKind::Added => {
                added += 1;
                new_no += 1;
                (None, Some(new_no - 1))
            }
            LineKind::Removed => {
                removed += 1;
                old_no += 1;
                (Some(old_no - 1), None)
            }
            _ => {
                old_no += 1;
                new_no += 1;
                (Some(old_no - 1), Some(new_no - 1))
            }
        };
        lines.push(DiffLine {
            kind,
            old_no: o,
            new_no: n,
            text: crate::diff::shown_line(text),
        });
    }
    FileDiff::Text {
        lines,
        added,
        removed,
    }
}

/// `-12,5` or `+3` → 12 or 3.
fn start_of(range: Option<&str>) -> u32 {
    range
        .and_then(|r| r.get(1..))
        .and_then(|r| r.split(',').next())
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

pub(crate) fn has_head(repo: &Path) -> bool {
    git(repo, &["rev-parse", "--verify", "--quiet", "HEAD"], None).is_ok()
}

fn with_paths(repo: &Path, args: &[&str], paths: &[String]) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    // Long path lists go through a file so the command line never gets too long.
    let list = paths.join("\0");
    let mut full: Vec<&str> = args.to_vec();
    full.extend(["--pathspec-from-file=-", "--pathspec-file-nul"]);
    git(repo, &full, Some(list.as_bytes())).map(drop)
}

/// Runs `git -C <repo> <args>`, feeding `stdin` when given. Fails with git's
/// error text when git exits with an error.
pub fn git(repo: &Path, args: &[&str], stdin: Option<&[u8]>) -> Result<Vec<u8>> {
    git_with_env(repo, args, stdin, &[])
}

/// Like [`git`], with extra environment variables.
pub fn git_with_env(
    repo: &Path,
    args: &[&str],
    stdin: Option<&[u8]>,
    env: &[(&str, &str)],
) -> Result<Vec<u8>> {
    let _slot = limit::slot();
    git_unlimited(repo, args, stdin, env)
}

/// [`git_with_env`] outside the limit on git processes, for git that waits
/// for the user to close a program: it would keep its slot all that time.
pub(crate) fn git_unlimited(
    repo: &Path,
    args: &[&str],
    stdin: Option<&[u8]>,
    env: &[(&str, &str)],
) -> Result<Vec<u8>> {
    let mut command = command(repo, args);
    command.envs(env.iter().copied()).stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    let mut child = command
        .spawn()
        .context("cannot run git; is it installed and on PATH?")?;
    if let Some(input) = stdin {
        let mut pipe = child.stdin.take().context("no stdin for git")?;
        pipe.write_all(input)?;
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let msg = if err.trim().is_empty() {
            String::from_utf8_lossy(&out.stdout)
        } else {
            err
        };
        bail!("git {} failed: {}", args.first().unwrap_or(&""), msg.trim());
    }
    Ok(out.stdout)
}

/// `git -C <repo> <args>` with grit's environment, its output piped, for a
/// caller that reads the output as it comes or stops git part way. The caller
/// takes a [`limit::slot`] for as long as git runs.
pub(crate) fn command(repo: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(repo)
        .args(args)
        // Read-only commands must not take index.lock and block the user's own git.
        .env("GIT_OPTIONAL_LOCKS", "0")
        // Never wait for a password on a terminal there isn't; a credential
        // helper (Git Credential Manager, the macOS keychain) still asks in its own window.
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Git runs filters and helpers such as git-lfs, which a macOS app
    // started from the Finder would not find on its own PATH.
    crate::shell_path::apply(&mut command);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW); // no console flashing up from a GUI app
    }
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn parses_every_kind_of_status_record() {
        let out = b"# branch.oid abc\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -1\0\
1 M. N... 100644 100644 100644 a b staged.txt\0\
1 .M N... 100644 100644 100644 a b changed.txt\0\
1 MM N... 100644 100644 100644 a b both.txt\0\
1 A. N... 000000 100644 100644 a b new file.txt\0\
2 R. N... 100644 100644 100644 a b R100 dir/new.txt\0dir/old.txt\0\
u UU N... 100644 100644 100644 100644 a b c conflict.txt\0\
1 .M S.M. 160000 160000 160000 a a libs/sub\0\
? untracked.txt\0";
        let s = parse_status(out);
        assert_eq!(s.submodules, ["libs/sub"]);
        assert_eq!(s.branch.as_deref(), Some("main"));
        assert_eq!(s.upstream.as_deref(), Some("origin/main"));
        assert_eq!((s.ahead, s.behind), (2, 1));
        let names = |v: &[StatusEntry]| {
            v.iter()
                .map(|e| format!("{}{}", e.state.letter(), e.path))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(&s.staged),
            ["Mboth.txt", "Rdir/new.txt", "Anew file.txt", "Mstaged.txt"]
        );
        assert_eq!(
            names(&s.unstaged),
            [
                "Mboth.txt",
                "Mchanged.txt",
                "!conflict.txt",
                "Mlibs/sub",
                "?untracked.txt"
            ]
        );
        let renamed = s.staged.iter().find(|e| e.path == "dir/new.txt").unwrap();
        assert_eq!(renamed.old_path.as_deref(), Some("dir/old.txt"));
    }

    #[test]
    fn parses_git_diff_output() {
        let text = "diff --git a/f b/f\nindex 1..2 100644\n--- a/f\n+++ b/f\n@@ -2,3 +2,3 @@ fn x\r\n a\r\n-b\r\n+c\r\n d\r\n\\ No newline at end of file\n";
        let FileDiff::Text {
            lines,
            added,
            removed,
        } = parse_unified(text)
        else {
            panic!()
        };
        assert_eq!((added, removed), (1, 1));
        let rows: Vec<_> = lines
            .iter()
            .map(|l| (l.kind, l.old_no, l.new_no, l.text.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                (LineKind::Hunk, None, None, "@@ -2,3 +2,3 @@ fn x"),
                (LineKind::Context, Some(2), Some(2), "a"),
                (LineKind::Removed, Some(3), None, "b"),
                (LineKind::Added, None, Some(3), "c"),
                (LineKind::Context, Some(4), Some(4), "d"),
            ]
        );
        assert_eq!(
            parse_unified("Binary files a/x and b/x differ\n"),
            FileDiff::Binary
        );
    }

    /// A real repo in a temp folder, driven through the same git commands the app uses.
    #[test]
    fn stage_unstage_and_commit_in_a_real_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        git(repo, &["init", "-q", "-b", "main"], None).unwrap();
        git(repo, &["config", "user.name", "Grit Test"], None).unwrap();
        git(repo, &["config", "user.email", "grit@example.com"], None).unwrap();
        git(repo, &["config", "commit.gpgsign", "false"], None).unwrap();
        git(repo, &["config", "core.autocrlf", "false"], None).unwrap();

        fs::write(repo.join("a.txt"), "one\ntwo\n").unwrap();
        fs::write(repo.join("b.txt"), "bee\n").unwrap();
        let s = status(repo).unwrap();
        assert_eq!(s.branch.as_deref(), Some("main"));
        assert_eq!(s.unstaged.len(), 2);
        assert!(s.unstaged.iter().all(|e| e.state == FileState::Untracked));

        // Before the first commit: stage, then unstage one file again.
        stage_all(repo).unwrap();
        unstage(repo, &["b.txt".into()]).unwrap();
        let s = status(repo).unwrap();
        assert_eq!(
            s.staged.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(),
            ["a.txt"]
        );
        assert_eq!(
            s.unstaged
                .iter()
                .map(|e| e.path.as_str())
                .collect::<Vec<_>>(),
            ["b.txt"]
        );

        assert!(commit(repo, "  ", false).is_err());
        commit(repo, "first\n\nbody line", false).unwrap();
        assert_eq!(head_message(repo).unwrap(), "first\n\nbody line");

        // A change in the work folder, then staged.
        fs::write(repo.join("a.txt"), "one\nTWO\n").unwrap();
        let s = status(repo).unwrap();
        let changed = s.unstaged.iter().find(|e| e.path == "a.txt").unwrap();
        assert_eq!(changed.state, FileState::Modified);
        let FileDiff::Text { added, removed, .. } = local_diff(repo, changed, false).unwrap()
        else {
            panic!()
        };
        assert_eq!((added, removed), (1, 1));

        stage(repo, &["a.txt".into()]).unwrap();
        let s = status(repo).unwrap();
        let staged = s.staged.iter().find(|e| e.path == "a.txt").unwrap();
        assert!(matches!(
            local_diff(repo, staged, true).unwrap(),
            FileDiff::Text { added: 1, .. }
        ));
        assert!(
            local_diff(repo, staged, false).unwrap()
                == FileDiff::Text {
                    lines: vec![],
                    added: 0,
                    removed: 0
                }
        );

        // An untracked file diffs as all added.
        let untracked = s.unstaged.iter().find(|e| e.path == "b.txt").unwrap();
        assert!(matches!(
            local_diff(repo, untracked, false).unwrap(),
            FileDiff::Text { added: 1, .. }
        ));

        unstage_all(repo).unwrap();
        assert!(status(repo).unwrap().staged.is_empty());

        // Amend keeps one commit.
        stage_all(repo).unwrap();
        commit(repo, "first, amended", true).unwrap();
        let count = git(repo, &["rev-list", "--count", "HEAD"], None).unwrap();
        assert_eq!(String::from_utf8_lossy(&count).trim(), "1");
        assert!(status(repo).unwrap().is_clean());
    }

    #[test]
    fn discard_unstaged_and_staged_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        git(repo, &["init", "-q", "-b", "main"], None).unwrap();
        git(repo, &["config", "user.name", "Grit Test"], None).unwrap();
        git(repo, &["config", "user.email", "grit@example.com"], None).unwrap();
        git(repo, &["config", "commit.gpgsign", "false"], None).unwrap();
        git(repo, &["config", "core.autocrlf", "false"], None).unwrap();
        fs::write(repo.join("a.txt"), "a\n").unwrap();
        fs::write(repo.join("b.txt"), "b\n").unwrap();
        stage_all(repo).unwrap();
        commit(repo, "first", false).unwrap();

        // Unstaged: an edit, a deletion and a new file all go.
        fs::write(repo.join("a.txt"), "changed\n").unwrap();
        fs::remove_file(repo.join("b.txt")).unwrap();
        fs::create_dir_all(repo.join("dir")).unwrap();
        fs::write(repo.join("dir/new.txt"), "new\n").unwrap();
        let s = status(repo).unwrap();
        assert_eq!(s.unstaged.len(), 3);
        discard_unstaged(repo, &s.unstaged).unwrap();
        assert!(status(repo).unwrap().is_clean());
        assert_eq!(fs::read_to_string(repo.join("a.txt")).unwrap(), "a\n");
        assert!(repo.join("b.txt").exists());
        assert!(!repo.join("dir/new.txt").exists());

        // Staged: an edit with more on top, and a new file.
        fs::write(repo.join("a.txt"), "staged\n").unwrap();
        fs::write(repo.join("c.txt"), "c\n").unwrap();
        stage_all(repo).unwrap();
        fs::write(repo.join("a.txt"), "staged and more\n").unwrap();
        let s = status(repo).unwrap();
        assert_eq!(s.staged.len(), 2);
        discard_staged(repo, &s.staged).unwrap();
        assert!(status(repo).unwrap().is_clean());
        assert_eq!(fs::read_to_string(repo.join("a.txt")).unwrap(), "a\n");
        assert!(!repo.join("c.txt").exists());

        // A staged rename puts the old file back.
        git(repo, &["mv", "a.txt", "renamed.txt"], None).unwrap();
        let s = status(repo).unwrap();
        discard_staged(repo, &s.staged).unwrap();
        assert!(status(repo).unwrap().is_clean());
        assert!(repo.join("a.txt").exists());
    }

    #[test]
    fn mark_sees_new_edited_and_staged_files() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        git(repo, &["init", "-q", "-b", "main"], None).unwrap();
        git(repo, &["config", "user.name", "Grit Test"], None).unwrap();
        git(repo, &["config", "user.email", "grit@example.com"], None).unwrap();
        git(repo, &["config", "commit.gpgsign", "false"], None).unwrap();
        let changes = |repo: &Path| mark(repo).unwrap().changes;
        assert!(!changes(repo));
        fs::write(
            repo.join("a.txt"),
            "a
",
        )
        .unwrap();
        assert!(changes(repo));
        stage_all(repo).unwrap();
        assert!(changes(repo));
        commit(repo, "first", false).unwrap();
        assert!(!changes(repo));
        fs::write(
            repo.join("a.txt"),
            "b
",
        )
        .unwrap();
        let other = tmp.path().join("missing");
        let found = marks(&[repo.to_path_buf(), other]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, repo);
        assert!(found[0].1.changes);
    }

    #[test]
    fn mark_counts_commits_to_push_and_pull() {
        let out = b"# branch.oid abc\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -3\0";
        assert_eq!(
            parse_mark(out),
            Mark {
                changes: false,
                ahead: 2,
                behind: 3
            }
        );
        let out = b"# branch.head main\0? new.txt\0";
        assert!(parse_mark(out).changes);
    }

    #[test]
    fn git_errors_carry_git_s_message() {
        let tmp = tempfile::tempdir().unwrap();
        let err = status(tmp.path()).unwrap_err().to_string();
        assert!(err.contains("not a git repository"), "{err}");
    }
}

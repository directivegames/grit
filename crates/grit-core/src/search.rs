//! Commit search for the commit list: by message, author and hash, or by
//! the text a commit adds or removes (`git log -S`).

use std::io::{BufRead as _, BufReader, Read as _};
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use gix::ObjectId;
use gix::revision::walk::Sorting;

use crate::repo::Scope;
use crate::status;

/// How many commits the walk reads between calls to `on_chunk`, so a caller
/// can stop it soon even while nothing matches.
const STEP: usize = 1000;
/// A query this long, of hex digits only, also matches commit hashes, as git
/// takes no shorter abbreviation.
const MIN_HASH: usize = 4;

/// What the user typed in the search box, ready to match commits with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    /// Lower case, trimmed.
    text: String,
    /// The query is also a hash prefix.
    hash: bool,
}

impl Query {
    /// `None` when there is nothing to search for.
    pub fn new(text: &str) -> Option<Self> {
        let text = text.trim().to_lowercase();
        if text.is_empty() {
            return None;
        }
        let hash = text.len() >= MIN_HASH && text.bytes().all(|b| b.is_ascii_hexdigit());
        Some(Self { text, hash })
    }

    /// Whether a commit matches: its hash starts with the query, or its
    /// message, author name or author email has it, ignoring case.
    pub fn matches(&self, id: &ObjectId, message: &[u8], name: &[u8], email: &[u8]) -> bool {
        if self.hash && id.to_string().starts_with(&self.text) {
            return true;
        }
        [name, email, message]
            .iter()
            .any(|field| contains_ignoring_case(field, &self.text))
    }
}

/// Whether `hay` has `needle`, which is already lower case.
fn contains_ignoring_case(hay: &[u8], needle: &str) -> bool {
    if needle.is_ascii() {
        let needle = needle.as_bytes();
        hay.len() >= needle.len()
            && hay
                .windows(needle.len())
                .any(|window| window.eq_ignore_ascii_case(needle))
    } else {
        String::from_utf8_lossy(hay).to_lowercase().contains(needle)
    }
}

/// Walks the same commits as the commit list (`repo::history`) for `scope`,
/// in the same order, and hands the ones `query` matches to `on_chunk`. It
/// is called at least every few thousand commits, with an empty list if
/// nothing matched, so returning false from it stops the walk soon. Stops
/// after `limit` commits.
pub fn search(
    path: &Path,
    scope: &Scope,
    query: &Query,
    limit: usize,
    mut on_chunk: impl FnMut(Vec<ObjectId>) -> bool,
) -> Result<()> {
    let repo = gix::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let (all, _) = crate::repo::ref_labels(&repo)?;
    let tips = crate::repo::start_points(&repo, scope, all.clone()).unwrap_or(all);
    if tips.is_empty() {
        return Ok(());
    }
    let walk = repo.rev_walk(tips).sorting(Sorting::DateOrder).all()?;
    let mut found = Vec::new();
    for (count, info) in walk.enumerate() {
        if count == limit {
            break;
        }
        let info = info?;
        let commit = info.object()?;
        let decoded = commit.decode()?;
        let author = decoded.author()?;
        if query.matches(&info.id, decoded.message, author.name, author.email) {
            found.push(info.id);
        }
        if count % STEP == STEP - 1 && !on_chunk(std::mem::take(&mut found)) {
            return Ok(());
        }
    }
    on_chunk(found);
    Ok(())
}

/// The commits on HEAD and every branch that add or remove `text`, as
/// `git log -S` finds them, handed to `on_chunk` as git prints them. Git
/// reads every change, so this is slow on a big repo: `on_chunk` is called
/// at least every tenth of a second, with an empty list if nothing came, and
/// returning false from it stops git.
pub fn pickaxe(
    path: &Path,
    text: &str,
    mut on_chunk: impl FnMut(Vec<ObjectId>) -> bool,
) -> Result<()> {
    if text.is_empty() {
        return Ok(());
    }
    let repo = gix::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    if repo.head_id().is_err() {
        return Ok(()); // No commits yet.
    }
    let pick = format!("-S{text}");
    let _slot = crate::limit::slot();
    let mut child = status::command(
        path,
        &[
            "log",
            &pick,
            "--format=%H",
            "--no-ext-diff",
            "--no-textconv",
            "HEAD",
            "--branches",
            "--remotes",
            "--",
        ],
    )
    .spawn()
    .context("cannot run git; is it installed and on PATH?")?;
    let stdout = child.stdout.take().context("no output from git")?;
    let mut stderr = child.stderr.take().context("no errors from git")?;
    // Read git's output on its own thread, so this one can stop git while
    // it is busy and prints nothing.
    let (tx, rx) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if let Ok(id) = ObjectId::from_hex(line.trim().as_bytes())
                && tx.send(id).is_err()
            {
                break;
            }
        }
    });
    let errors = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    });
    loop {
        let mut found = Vec::new();
        let open = match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(id) => {
                found.push(id);
                found.extend(rx.try_iter());
                true
            }
            Err(mpsc::RecvTimeoutError::Timeout) => true,
            Err(mpsc::RecvTimeoutError::Disconnected) => false,
        };
        if !on_chunk(found) {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(());
        }
        if !open {
            break;
        }
    }
    let _ = reader.join();
    let status = child.wait()?;
    let errors = errors.join().unwrap_or_default();
    if !status.success() {
        bail!("git log -S failed: {}", errors.trim());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// A repo with three commits by two authors, and the hash of each,
    /// newest first.
    fn repo() -> (tempfile::TempDir, Vec<ObjectId>) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        git(repo, &["init", "-q", "-b", "main"]);
        git(repo, &["config", "user.name", "Test"]);
        git(repo, &["config", "user.email", "test@example.com"]);
        git(repo, &["config", "commit.gpgsign", "false"]);
        let commit = |file: &str, text: &str, msg: &str, author: &str| {
            std::fs::write(repo.join(file), text).unwrap();
            git(repo, &["add", "-A"]);
            git(repo, &["commit", "-q", "-m", msg, "--author", author]);
            git(repo, &["rev-parse", "HEAD"])
        };
        let a = commit(
            "a.txt",
            "fn start() {}\n",
            "Add the start\n\nThe body says Zebra.",
            "Ann <ann@one.org>",
        );
        let b = commit("b.txt", "notes\n", "Write notes", "Bob <bob@two.org>");
        let c = commit(
            "a.txt",
            "fn begin() {}\n",
            "Rename start",
            "Ann <ann@one.org>",
        );
        let ids = [c, b, a]
            .iter()
            .map(|hex| ObjectId::from_hex(hex.as_bytes()).unwrap())
            .collect();
        (dir, ids)
    }

    fn found(path: &Path, text: &str) -> Vec<ObjectId> {
        let query = Query::new(text).unwrap();
        let mut all = Vec::new();
        search(path, &Scope::All, &query, usize::MAX, |chunk| {
            all.extend(chunk);
            true
        })
        .unwrap();
        all
    }

    #[test]
    fn a_blank_query_searches_nothing_and_text_is_trimmed_and_lower_cased() {
        assert_eq!(Query::new("   "), None);
        let query = Query::new("  NoTes ").unwrap();
        let id = ObjectId::null(gix::hash::Kind::Sha1);
        assert!(query.matches(&id, b"Write NOTES", b"", b""));
        assert!(!query.matches(&id, b"Write note", b"", b""));
    }

    #[test]
    fn non_ascii_text_matches_ignoring_case() {
        let query = Query::new("ÄPFEL").unwrap();
        let id = ObjectId::null(gix::hash::Kind::Sha1);
        assert!(query.matches(&id, "Mehr äpfel".as_bytes(), b"", b""));
    }

    #[test]
    fn search_finds_commits_by_message_body_author_and_email_in_list_order() {
        let (dir, ids) = repo();
        let (c, b, a) = (ids[0], ids[1], ids[2]);
        assert_eq!(found(dir.path(), "start"), [c, a]);
        assert_eq!(found(dir.path(), "zebra"), [a]);
        assert_eq!(found(dir.path(), "bob"), [b]);
        assert_eq!(found(dir.path(), "@ONE.org"), [c, a]);
        assert!(found(dir.path(), "nothing like this").is_empty());
    }

    #[test]
    fn search_finds_a_commit_by_a_hash_prefix_of_four_or_more_digits() {
        let (dir, ids) = repo();
        let hex = ids[1].to_string();
        assert!(found(dir.path(), &hex[..7].to_uppercase()).contains(&ids[1]));
        assert_eq!(found(dir.path(), &hex), [ids[1]]);
        // Three digits are too few to be a hash.
        let three = Query::new(&hex[..3]).unwrap();
        assert!(!three.matches(&ids[1], b"", b"", b""));
    }

    #[test]
    fn pickaxe_finds_the_commits_that_add_or_remove_text() {
        let (dir, ids) = repo();
        let (c, _, a) = (ids[0], ids[1], ids[2]);
        let pick = |text: &str| {
            let mut all = Vec::new();
            pickaxe(dir.path(), text, |chunk| {
                all.extend(chunk);
                true
            })
            .unwrap();
            all
        };
        // Added in a, removed in c.
        assert_eq!(pick("start()"), [c, a]);
        assert_eq!(pick("begin"), [c]);
        // Messages do not count.
        assert!(pick("Rename").is_empty());
    }

    #[test]
    fn pickaxe_on_a_repo_without_commits_finds_nothing() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]);
        let mut all = Vec::new();
        pickaxe(dir.path(), "x", |chunk| {
            all.extend(chunk);
            true
        })
        .unwrap();
        assert!(all.is_empty());
    }
}

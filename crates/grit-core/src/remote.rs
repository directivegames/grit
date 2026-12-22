//! Talking to remotes: fetch, pull, push, and the remote's web page. All of
//! it calls the `git` CLI, so the user's credential helper, hooks and
//! `pull.rebase` setting apply.

use std::path::Path;
use std::time::{Duration, SystemTime};

use anyhow::{Context as _, Result, bail};

use crate::limit;
use crate::status::{git, git_with_env};

/// `git fetch --all`: every remote's branches and tags.
pub fn fetch(repo: &Path) -> Result<()> {
    git(repo, &["fetch", "--all"], None).map(drop)
}

/// The fetch grit runs by itself on a timer: like [`fetch`], but it never
/// asks for a password, since nobody asked for it. A remote that needs one
/// fails quietly until the user fetches it themselves.
pub fn fetch_in_background(repo: &Path) -> Result<()> {
    limit::background(|| {
        git_with_env(
            repo,
            &["-c", "credential.interactive=false", "fetch", "--all"],
            None,
            &[
                // Git Credential Manager: no sign-in window.
                ("GCM_INTERACTIVE", "never"),
                // OpenSSH: no passphrase window.
                ("SSH_ASKPASS_REQUIRE", "never"),
            ],
        )
    })
    .map(drop)
}

/// Whether the repo at `repo` should be fetched in the background now: it
/// has a remote, and neither its last fetch (from anywhere, as git records
/// it in `FETCH_HEAD`) nor grit's last try is within `every`.
pub fn fetch_is_due(repo: &Path, last_try: Option<SystemTime>, every: Duration) -> bool {
    let Ok(git_repo) = gix::open(repo) else {
        return false;
    };
    if git_repo.remote_names().is_empty() {
        return false;
    }
    let fetched = std::fs::metadata(git_repo.git_dir().join("FETCH_HEAD"))
        .and_then(|m| m.modified())
        .ok();
    due(fetched, last_try, SystemTime::now(), every)
}

/// Whether `every` has passed since the later of `fetched` and `tried`.
fn due(
    fetched: Option<SystemTime>,
    tried: Option<SystemTime>,
    now: SystemTime,
    every: Duration,
) -> bool {
    match fetched.into_iter().chain(tried).max() {
        Some(last) => now.duration_since(last).is_ok_and(|age| age >= every),
        None => true,
    }
}

/// `git pull` into the checked-out branch, as the user's git config says
/// (merge, rebase or fast-forward only).
pub fn pull(repo: &Path) -> Result<()> {
    git(repo, &["pull"], None).map(drop)
}

/// `git pull --rebase --autostash`: replays local commits on the upstream,
/// setting uncommitted changes aside for the rebase and back after it.
pub fn pull_rebase(repo: &Path) -> Result<()> {
    git(repo, &["pull", "--rebase", "--autostash"], None).map(drop)
}

/// `git push`. A branch with no upstream yet is pushed to the repo's remote
/// under its own name and starts tracking it there.
pub fn push(repo: &Path) -> Result<()> {
    if has_upstream(repo) {
        return git(repo, &["push"], None).map(drop);
    }
    let Some(branch) = current_branch(repo) else {
        bail!("HEAD is detached: check out a branch to push");
    };
    let Some(remote) = default_remote(repo) else {
        bail!("this repo has no remote to push to");
    };
    git(repo, &["push", "--set-upstream", &remote, &branch], None).map(drop)
}

/// The web page of the repo's remote, such as `https://github.com/owner/repo`,
/// or `None` when it has no remote or the remote is not a web host.
pub fn web_url(repo: &Path) -> Option<String> {
    let remote = default_remote(repo)?;
    let out = git(repo, &["remote", "get-url", &remote], None).ok()?;
    web_url_of(String::from_utf8_lossy(&out).trim())
}

/// Turns a clone URL into the host's web page:
/// `git@github.com:owner/repo.git`, `ssh://git@host:22/owner/repo` and
/// `https://user@host/owner/repo.git` all become `https://host/owner/repo`.
/// Local paths and `file://` URLs have no web page.
pub fn web_url_of(url: &str) -> Option<String> {
    let url = url.trim();
    let (host, path) = if let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .or_else(|| url.strip_prefix("ssh://"))
        .or_else(|| url.strip_prefix("git://"))
    {
        let (authority, path) = rest.split_once('/')?;
        let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        // Drop an ssh port; a web page is on the default port. Keep an
        // http(s) one: a self-hosted server may serve the web on it.
        let host = if url.starts_with("ssh://") || url.starts_with("git://") {
            host.split_once(':').map_or(host, |(h, _)| h)
        } else {
            host
        };
        (host, path)
    } else if url.contains("://") {
        return None; // file:// and other schemes have no web page
    } else if let Some((user_host, path)) = url.split_once(':') {
        // scp-like `user@host:path`. A single letter is a Windows drive.
        if user_host.len() <= 1 || user_host.contains('/') || user_host.contains('\\') {
            return None;
        }
        let host = user_host.rsplit_once('@').map_or(user_host, |(_, h)| h);
        (host, path)
    } else {
        return None;
    };
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    if host.is_empty() || path.is_empty() {
        return None;
    }
    Some(format!("https://{host}/{path}"))
}

fn has_upstream(repo: &Path) -> bool {
    git(
        repo,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ],
        None,
    )
    .is_ok()
}

fn current_branch(repo: &Path) -> Option<String> {
    let out = git(repo, &["symbolic-ref", "--quiet", "--short", "HEAD"], None).ok()?;
    let name = String::from_utf8_lossy(&out).trim().to_string();
    (!name.is_empty()).then_some(name)
}

/// The remote of the checked-out branch, else `origin`, else the only remote.
pub fn default_remote(repo: &Path) -> Option<String> {
    if let Some(branch) = current_branch(repo)
        && let Ok(out) = git(repo, &["config", &format!("branch.{branch}.remote")], None)
    {
        let name = String::from_utf8_lossy(&out).trim().to_string();
        if !name.is_empty() && name != "." {
            return Some(name);
        }
    }
    let out = git(repo, &["remote"], None).ok()?;
    let text = String::from_utf8_lossy(&out);
    let remotes: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if remotes.contains(&"origin") {
        return Some("origin".into());
    }
    match remotes.as_slice() {
        [only] => Some((*only).to_string()),
        _ => None,
    }
}

/// Refuses a remote name or URL that git would read as an option.
fn check_arg(what: &str, value: &str) -> Result<()> {
    if value.is_empty() {
        bail!("the remote needs a {what}");
    }
    if value.starts_with('-') {
        bail!("a remote {what} cannot start with -: {value}");
    }
    Ok(())
}

/// `git fetch <name>`: one remote's branches and tags.
pub fn fetch_remote(repo: &Path, name: &str) -> Result<()> {
    check_arg("name", name)?;
    git(repo, &["fetch", name], None).map(drop)
}

/// `git remote add`, then fetches the new remote so its branches show.
pub fn add_remote(repo: &Path, name: &str, url: &str) -> Result<()> {
    check_arg("name", name)?;
    check_arg("URL", url)?;
    git(repo, &["remote", "add", name, url], None)?;
    fetch_remote(repo, name).with_context(|| format!("added {name}, but fetching it failed"))
}

/// Renames remote `old` to `new` and points it at `url`; either may be
/// unchanged. Git moves the remote's branches and upstream settings along.
pub fn edit_remote(repo: &Path, old: &str, new: &str, url: &str) -> Result<()> {
    check_arg("name", new)?;
    check_arg("URL", url)?;
    if new != old {
        git(repo, &["remote", "rename", old, new], None)?;
    }
    let current = git(repo, &["remote", "get-url", new], None)?;
    if String::from_utf8_lossy(&current).trim() != url {
        git(repo, &["remote", "set-url", new, url], None)?;
    }
    Ok(())
}

/// `git remote remove`: forgets the remote, its remote branches and the
/// upstream settings that pointed at it. Nothing on the server changes.
pub fn remove_remote(repo: &Path, name: &str) -> Result<()> {
    check_arg("name", name)?;
    git(repo, &["remote", "remove", name], None).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn url_of(repo: &Path, name: &str) -> Option<String> {
        git(repo, &["remote", "get-url", name], None)
            .ok()
            .map(|out| String::from_utf8_lossy(&out).trim().to_string())
    }

    #[test]
    fn add_edit_and_remove_a_remote() {
        let root = temp("manage");
        let server = root.join("server.git");
        let other = root.join("other.git");
        let a = root.join("a");
        sh(&root, &["init", "-q", "--bare", server.to_str().unwrap()]);
        sh(&root, &["init", "-q", "--bare", other.to_str().unwrap()]);
        sh(&root, &["init", "-q", a.to_str().unwrap()]);
        let (server, other) = (server.to_str().unwrap(), other.to_str().unwrap());

        add_remote(&a, "origin", server).unwrap();
        assert_eq!(url_of(&a, "origin").as_deref(), Some(server));
        assert!(
            add_remote(&a, "origin", server).is_err(),
            "names are unique"
        );
        assert!(add_remote(&a, "-x", server).is_err());
        assert!(add_remote(&a, "up", "--upload-pack=evil").is_err());

        edit_remote(&a, "origin", "origin", other).unwrap();
        assert_eq!(url_of(&a, "origin").as_deref(), Some(other));
        edit_remote(&a, "origin", "upstream", other).unwrap();
        assert_eq!(url_of(&a, "origin"), None);
        assert_eq!(url_of(&a, "upstream").as_deref(), Some(other));
        fetch_remote(&a, "upstream").unwrap();

        remove_remote(&a, "upstream").unwrap();
        assert_eq!(url_of(&a, "upstream"), None);
        assert!(Path::new(other).is_dir(), "the server repo is not touched");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_fetch_is_due_once_the_last_fetch_or_try_is_old_enough() {
        let now = SystemTime::now();
        let ago = |mins: u64| Some(now - Duration::from_secs(mins * 60));
        let every = Duration::from_secs(5 * 60);
        assert!(due(None, None, now, every), "never fetched");
        assert!(due(ago(6), None, now, every));
        assert!(!due(ago(4), None, now, every));
        assert!(!due(ago(60), ago(1), now, every), "a failed try waits too");
        assert!(due(ago(60), ago(5), now, every));
    }

    #[test]
    fn background_fetch_skips_repos_without_a_remote_and_counts_from_fetch_head() {
        let root = temp("due");
        let lone = root.join("lone");
        let a = root.join("a");
        sh(&root, &["init", "-q", lone.to_str().unwrap()]);
        fs::write(lone.join("f.txt"), "1\n").unwrap();
        sh(&lone, &["add", "."]);
        sh(&lone, &["commit", "-qm", "one"]);
        sh(
            &root,
            &["clone", "-q", lone.to_str().unwrap(), a.to_str().unwrap()],
        );
        let every = Duration::from_secs(60);
        assert!(!fetch_is_due(&lone, None, every), "nothing to fetch from");
        assert!(fetch_is_due(&a, None, every), "never fetched");
        fetch_in_background(&a).unwrap();
        assert!(!fetch_is_due(&a, None, every), "just fetched");
        assert!(fetch_is_due(&a, None, Duration::ZERO));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn web_urls_from_clone_urls() {
        let cases = [
            (
                "git@github.com:owner/repo.git",
                Some("https://github.com/owner/repo"),
            ),
            (
                "https://github.com/owner/repo.git",
                Some("https://github.com/owner/repo"),
            ),
            (
                "https://github.com/owner/repo",
                Some("https://github.com/owner/repo"),
            ),
            (
                "https://user:token@gitlab.com/group/sub/repo.git",
                Some("https://gitlab.com/group/sub/repo"),
            ),
            (
                "ssh://git@git.example.com:2222/team/repo.git",
                Some("https://git.example.com/team/repo"),
            ),
            (
                "https://git.example.com:8443/team/repo",
                Some("https://git.example.com:8443/team/repo"),
            ),
            (
                "git@bitbucket.org:team/repo.git/",
                Some("https://bitbucket.org/team/repo"),
            ),
            ("C:\\repos\\origin.git", None),
            ("C:/repos/origin.git", None),
            ("/srv/git/repo.git", None),
            ("file:///srv/git/repo.git", None),
            ("", None),
        ];
        for (url, want) in cases {
            assert_eq!(web_url_of(url).as_deref(), want, "{url}");
        }
    }

    fn sh(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=T", "-c", "user.email=t@x"])
            .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn head(dir: &Path) -> String {
        String::from_utf8(git(dir, &["rev-parse", "HEAD"], None).unwrap()).unwrap()
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("grit-remote-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn push_sets_upstream_then_fetch_and_pull_bring_it_back() {
        let root = temp("sync");
        let origin = root.join("origin.git");
        let a = root.join("a");
        let b = root.join("b");
        sh(
            &root,
            &[
                "init",
                "-q",
                "--bare",
                "-b",
                "main",
                origin.to_str().unwrap(),
            ],
        );
        sh(
            &root,
            &["clone", "-q", origin.to_str().unwrap(), a.to_str().unwrap()],
        );
        fs::write(a.join("f.txt"), "1\n").unwrap();
        sh(&a, &["add", "."]);
        sh(&a, &["commit", "-qm", "one"]);

        // No upstream yet: push sets it.
        assert!(!has_upstream(&a));
        push(&a).unwrap();
        assert!(has_upstream(&a));

        sh(
            &root,
            &["clone", "-q", origin.to_str().unwrap(), b.to_str().unwrap()],
        );
        // A rebase rewrites commits as the committer, and a CI runner has no
        // identity of its own.
        sh(&b, &["config", "user.name", "T"]);
        sh(&b, &["config", "user.email", "t@x"]);
        sh(&b, &["config", "commit.gpgsign", "false"]);
        fs::write(a.join("f.txt"), "2\n").unwrap();
        sh(&a, &["commit", "-qam", "two"]);
        push(&a).unwrap();

        fetch(&b).unwrap();
        let remote_head =
            String::from_utf8(git(&b, &["rev-parse", "origin/main"], None).unwrap()).unwrap();
        assert_eq!(remote_head, head(&a));
        pull(&b).unwrap();
        assert_eq!(head(&b), head(&a));

        // Rebase with an uncommitted change: the local commit lands on top of
        // the remote's, and the change survives.
        fs::write(a.join("f.txt"), "3\n").unwrap();
        sh(&a, &["commit", "-qam", "three"]);
        push(&a).unwrap();
        fs::write(b.join("g.txt"), "local\n").unwrap();
        sh(&b, &["add", "g.txt"]);
        sh(&b, &["commit", "-qm", "local"]);
        fs::write(b.join("g.txt"), "dirty\n").unwrap();
        pull_rebase(&b).unwrap();
        let parent = String::from_utf8(git(&b, &["rev-parse", "HEAD~1"], None).unwrap()).unwrap();
        assert_eq!(parent, head(&a));
        // trim: core.autocrlf may bring the line end back as CRLF.
        assert_eq!(
            fs::read_to_string(b.join("g.txt")).unwrap().trim_end(),
            "dirty"
        );

        // A local path remote has no web page.
        assert_eq!(web_url(&b), None);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn push_without_a_remote_says_so() {
        let dir = temp("noremote");
        sh(&dir, &["init", "-q", "-b", "main"]);
        fs::write(dir.join("f.txt"), "1\n").unwrap();
        sh(&dir, &["add", "."]);
        sh(&dir, &["commit", "-qm", "one"]);
        let err = push(&dir).unwrap_err().to_string();
        assert!(err.contains("no remote"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }
}

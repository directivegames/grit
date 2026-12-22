//! CI status: whether the checks on a branch's pushed commit passed, failed
//! or are still running, as GitHub reports them.
//!
//! The commit is the tip of the checked-out branch's upstream, as this
//! machine last fetched it: that is the commit CI ran on. One GraphQL
//! request asks about every repo on a host at once, so checking fifty repos
//! costs about as much as checking one.
//!
//! grit has no GitHub sign-in of its own. It uses the token `gh` or the
//! user's git credential helper already has, and never asks for one.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use serde_json::{Value, json};

use crate::remote::web_url_of;
use crate::status::git_with_env;

/// How a commit's checks went, overall or one by one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    Passed,
    Failed,
    /// Running, queued or waiting.
    Running,
}

/// One check on a commit: a job of a workflow, or a status another CI
/// service reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    /// The workflow the job belongs to, such as `CI`.
    pub workflow: Option<String>,
    pub state: State,
    /// More than the state says: `queued`, `skipped`, `cancelled`.
    pub note: Option<String>,
    /// The check's page, with its log.
    pub url: Option<String>,
    /// When it started and finished, in seconds since 1970 (UTC). A status
    /// from another CI service has neither.
    pub started: Option<i64>,
    pub finished: Option<i64>,
}

/// The checks on one commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub state: State,
    pub checks: Vec<Check>,
    /// How many checks there are, which may be more than `checks` holds.
    pub total: usize,
}

impl Check {
    /// How long it ran, or has run so far at `now` (seconds since 1970).
    pub fn duration(&self, now: i64) -> Option<i64> {
        let started = self.started?;
        let end = match (self.finished, self.state) {
            (Some(finished), _) => finished,
            (None, State::Running) => now,
            (None, _) => return None,
        };
        Some((end - started).max(0))
    }

    /// The check did not run to the end: skipped, as when its `if:` was
    /// false, or cancelled, as when a newer push replaced its run. It counts
    /// as neither passed nor failed.
    pub fn skipped(&self) -> bool {
        matches!(self.note.as_deref(), Some("skipped" | "cancelled"))
    }
}

impl Status {
    /// How many checks are in `state`. Skipped checks are not counted as
    /// passed.
    pub fn count(&self, state: State) -> usize {
        self.checks
            .iter()
            .filter(|c| c.state == state && !c.skipped())
            .count()
    }

    /// Every row of the list under the CI button, in order, with the
    /// workflows in `open` and, if `skipped_open`, the skipped checks shown.
    pub fn rows(&self, open: &HashSet<String>, skipped_open: bool) -> Vec<Row> {
        let groups = self.groups();
        let mut rows: Vec<Row> = groups
            .failed
            .iter()
            .chain(&groups.running)
            .map(|&index| Row::Check {
                index,
                indent: false,
                workflow: true,
            })
            .collect();
        if !groups.passed.is_empty() || !groups.passed_alone.is_empty() {
            rows.push(Row::Passed);
        }
        for (name, jobs) in groups.passed {
            let is_open = open.contains(&name);
            if is_open {
                rows.push(Row::Workflow {
                    name,
                    open: true,
                    jobs: jobs.clone(),
                });
                rows.extend(jobs.into_iter().map(|index| Row::Check {
                    index,
                    indent: true,
                    workflow: false,
                }));
            } else {
                rows.push(Row::Workflow {
                    name,
                    open: false,
                    jobs,
                });
            }
        }
        rows.extend(groups.passed_alone.iter().map(|&index| Row::Check {
            index,
            indent: true,
            workflow: false,
        }));
        if !groups.skipped.is_empty() {
            rows.push(Row::Skipped {
                open: skipped_open,
                count: groups.skipped.len(),
            });
            if skipped_open {
                rows.extend(groups.skipped.iter().map(|&index| Row::Check {
                    index,
                    indent: true,
                    workflow: true,
                }));
            }
        }
        rows
    }

    /// Whether a row does something when clicked or picked with the keys:
    /// a check that ran and has a page, a workflow, or the skipped row.
    pub fn can_pick(&self, row: &Row) -> bool {
        match row {
            Row::Check { index, .. } => self
                .checks
                .get(*index)
                .is_some_and(|c| c.url.is_some() && !c.skipped()),
            Row::Passed => false,
            Row::Workflow { .. } | Row::Skipped { .. } => true,
        }
    }

    /// The checks sorted for the list under the CI button, as indexes
    /// into `checks`: failed then running ones first, then the passed
    /// ones by workflow, then the skipped ones.
    pub fn groups(&self) -> Groups {
        let mut groups = Groups::default();
        for (i, check) in self.checks.iter().enumerate() {
            if check.skipped() {
                groups.skipped.push(i);
                continue;
            }
            match check.state {
                State::Failed => groups.failed.push(i),
                State::Running => groups.running.push(i),
                State::Passed => match &check.workflow {
                    Some(name) => match groups.passed.iter_mut().find(|(n, _)| n == name) {
                        Some((_, list)) => list.push(i),
                        None => groups.passed.push((name.clone(), vec![i])),
                    },
                    // A status from another CI service has no workflow.
                    None => groups.passed_alone.push(i),
                },
            }
        }
        groups
    }
}

/// How long the checks at `indexes` took together: from the first start
/// to the last finish, or to `now` while one still runs.
pub fn span(checks: &[Check], indexes: &[usize], now: i64) -> Option<i64> {
    let picked = indexes.iter().filter_map(|&i| checks.get(i));
    let start = picked.clone().filter_map(|c| c.started).min()?;
    let end = picked
        .map(|c| match (c.finished, c.state) {
            (Some(finished), _) => Some(finished),
            (None, State::Running) => Some(now),
            (None, _) => None,
        })
        .max()??;
    Some((end - start).max(0))
}

/// A duration as GitHub writes it: `41s`, `6m 12s`, `1h 4m`.
pub fn format_duration(secs: i64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    match (h, m) {
        (0, 0) => format!("{s}s"),
        (0, _) => format!("{m}m {s}s"),
        _ => format!("{h}h {m}m"),
    }
}

/// Seconds since 1970 for a UTC time as GitHub writes it,
/// `2026-12-05T10:38:31Z`.
fn parse_utc(text: &str) -> Option<i64> {
    let text = text.strip_suffix('Z')?;
    let (date, time) = text.split_once('T')?;
    let num = |s: &str| s.parse::<i64>().ok();
    let mut d = date.splitn(3, '-').map(num);
    let (y, mo, day) = (d.next()??, d.next()??, d.next()??);
    let mut t = time.splitn(3, ':').map(num);
    let (h, mi, sec) = (t.next()??, t.next()??, t.next()??);
    // Days from 1970-01-01 to the date (Howard Hinnant's days_from_civil).
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (mo + if mo > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + h * 3600 + mi * 60 + sec)
}

/// One row of the list of checks; see [`Status::rows`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// A check, as an index into `checks`. `indent` lines it up under a
    /// workflow; `workflow` shows its workflow's name beside it.
    Check {
        index: usize,
        indent: bool,
        workflow: bool,
    },
    /// The "Passed" heading.
    Passed,
    /// A workflow whose jobs all passed, open or folded.
    Workflow {
        name: String,
        open: bool,
        jobs: Vec<usize>,
    },
    /// The skipped checks, open or folded.
    Skipped { open: bool, count: usize },
}

/// See [`Status::groups`].
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Groups {
    pub failed: Vec<usize>,
    pub running: Vec<usize>,
    /// Workflow names, in the order GitHub lists their first job.
    pub passed: Vec<(String, Vec<usize>)>,
    /// Passed checks with no workflow, such as another CI service's status.
    pub passed_alone: Vec<usize>,
    pub skipped: Vec<usize>,
}

/// What to ask GitHub about for one work folder.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Target {
    /// The web host, such as `github.com`.
    pub host: String,
    pub owner: String,
    pub name: String,
    /// The upstream's tip, as a full hex id.
    pub commit: String,
    /// The upstream, such as `origin/main`.
    pub upstream: String,
}

/// The upstream of the branch checked out in `repo` and where it lives on
/// GitHub. `None` when HEAD is detached, the branch has no upstream, or its
/// remote is not on a GitHub host.
pub fn target(repo: &Path) -> Option<Target> {
    let git_repo = gix::open(repo).ok()?;
    let head = git_repo.head_name().ok()??;
    let tracking = git_repo
        .branch_remote_tracking_ref_name(head.as_ref(), gix::remote::Direction::Fetch)?
        .ok()?;
    let commit = git_repo
        .find_reference(tracking.as_ref())
        .ok()?
        .peel_to_id()
        .ok()?
        .detach()
        .to_string();
    let remote_name = git_repo
        .branch_remote_name(head.shorten(), gix::remote::Direction::Fetch)?
        .as_bstr()
        .to_string();
    let remote = git_repo.find_remote(remote_name.as_str()).ok()?;
    let url = remote.url(gix::remote::Direction::Fetch)?.to_bstring();
    let (host, owner, name) = github_repo_of(&url.to_string())?;
    Some(Target {
        host,
        owner,
        name,
        commit,
        upstream: tracking.shorten().to_string(),
    })
}

/// The host, owner and name of a clone URL on a GitHub host: `github.com`
/// itself, or a GitHub Enterprise server named `github.<company>`.
fn github_repo_of(url: &str) -> Option<(String, String, String)> {
    let web = web_url_of(url)?;
    let rest = web.strip_prefix("https://")?;
    let mut parts = rest.split('/');
    let (host, owner, name) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let host_lower = host.to_ascii_lowercase();
    if host_lower != "github.com" && !host_lower.starts_with("github.") {
        return None;
    }
    // These go into a query; GitHub names never have other characters.
    let plain = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    (plain(owner) && plain(name)).then(|| (host_lower, owner.to_string(), name.to_string()))
}

/// A token for `host` that the user already has, without asking for one:
/// `GH_TOKEN` or `GITHUB_TOKEN` (for github.com), then `gh auth token`, then
/// the git credential helper (Git Credential Manager, the macOS keychain).
/// `repo` is any repo, for git to run in.
pub fn token(host: &str, repo: &Path) -> Option<String> {
    if host == "github.com" {
        for name in ["GH_TOKEN", "GITHUB_TOKEN"] {
            if let Ok(value) = std::env::var(name)
                && !value.trim().is_empty()
            {
                return Some(value.trim().to_string());
            }
        }
    }
    gh_token(host).or_else(|| credential_token(host, repo))
}

fn gh_token(host: &str) -> Option<String> {
    let mut command = Command::new("gh");
    command
        .args(["auth", "token", "--hostname", host])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    crate::shell_path::apply(&mut command);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let out = command.output().ok()?;
    let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !token.is_empty()).then_some(token)
}

fn credential_token(host: &str, repo: &Path) -> Option<String> {
    let input = format!("protocol=https\nhost={host}\n\n");
    let out = crate::limit::background(|| {
        git_with_env(
            repo,
            &["-c", "credential.interactive=false", "credential", "fill"],
            Some(input.as_bytes()),
            &[
                ("GCM_INTERACTIVE", "never"),
                ("SSH_ASKPASS_REQUIRE", "never"),
            ],
        )
    })
    .ok()?;
    password_of(&String::from_utf8_lossy(&out))
}

/// The `password=` line of `git credential fill`'s answer.
fn password_of(answer: &str) -> Option<String> {
    answer
        .lines()
        .find_map(|line| line.strip_prefix("password="))
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string)
}

/// The GraphQL endpoint of a GitHub host.
fn endpoint(host: &str) -> String {
    if host == "github.com" {
        "https://api.github.com/graphql".into()
    } else {
        format!("https://{host}/api/graphql")
    }
}

/// How many repos one request asks about.
const BATCH: usize = 50;

/// Asks `host` for the checks on every target, which must all be on that
/// host. A target with no checks, or that GitHub would not show, is left
/// out of the answer.
pub fn statuses(host: &str, token: &str, targets: &[Target]) -> Result<HashMap<Target, Status>> {
    let agent = agent();
    let mut found = HashMap::new();
    for batch in targets.chunks(BATCH) {
        let body = json!({ "query": query(batch) });
        let reply = agent
            .post(endpoint(host))
            .header("Authorization", &format!("bearer {token}"))
            .header("Content-Type", "application/json")
            .send(body.to_string())
            .map_err(|err| match err {
                ureq::Error::StatusCode(401) => anyhow::anyhow!("{host} did not accept the token"),
                err => anyhow::anyhow!(err),
            })
            .with_context(|| format!("cannot read CI status from {host}"))?
            .body_mut()
            .read_to_string()
            .with_context(|| format!("cannot read CI status from {host}"))?;
        for (target, status) in batch.iter().zip(parse(&reply, batch.len())?) {
            if let Some(status) = status {
                found.insert(target.clone(), status);
            }
        }
    }
    Ok(found)
}

fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(Duration::from_secs(60)))
        .user_agent(concat!("grit/", env!("CARGO_PKG_VERSION")))
        .build()
        .new_agent()
}

/// One GraphQL query for every target, each under its own alias `r0`, `r1`…
fn query(targets: &[Target]) -> String {
    let mut q = String::from("query {");
    for (i, t) in targets.iter().enumerate() {
        q.push_str(&format!(
            " r{i}: repository(owner: \"{}\", name: \"{}\") {{ object(oid: \"{}\") {{ ...checks }} }}",
            t.owner, t.name, t.commit
        ));
    }
    q.push_str(
        " }
fragment checks on GitObject { ... on Commit { statusCheckRollup { state contexts(first: 100) {
  totalCount
  nodes {
    __typename
    ... on CheckRun { name status conclusion detailsUrl startedAt completedAt checkSuite { workflowRun { workflow { name } } } }
    ... on StatusContext { context state targetUrl }
  }
} } } }",
    );
    q
}

/// Reads the reply to [`query`] for `count` targets, in order. GitHub
/// answers what it can and lists the rest as errors, such as a repo the
/// token cannot see; those are `None`, like a commit with no checks.
fn parse(reply: &str, count: usize) -> Result<Vec<Option<Status>>> {
    let v: Value = serde_json::from_str(reply).context("unexpected reply from GitHub")?;
    if v["data"].is_null() {
        let message = v["errors"][0]["message"]
            .as_str()
            .or(v["message"].as_str())
            .unwrap_or("no data");
        bail!("GitHub says: {message}");
    }
    Ok((0..count)
        .map(|i| status_of(&v["data"][format!("r{i}")]["object"]["statusCheckRollup"]))
        .collect())
}

fn status_of(rollup: &Value) -> Option<Status> {
    let state = match rollup["state"].as_str()? {
        "SUCCESS" => State::Passed,
        "FAILURE" | "ERROR" => State::Failed,
        _ => State::Running,
    };
    let contexts = &rollup["contexts"];
    let checks: Vec<Check> = contexts["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(check_of)
        .collect();
    let total = contexts["totalCount"]
        .as_u64()
        .map_or(checks.len(), |n| n as usize);
    // GitHub counts a cancelled check as failed. With every check at hand,
    // only a real failure fails the commit.
    let state = if state == State::Failed
        && checks.len() >= total
        && !checks.iter().any(|c| c.state == State::Failed)
    {
        if checks.iter().all(Check::skipped) {
            // Nothing ran to the end: nothing to say.
            return None;
        }
        if checks.iter().any(|c| c.state == State::Running) {
            State::Running
        } else {
            State::Passed
        }
    } else {
        state
    };
    Some(Status {
        state,
        checks,
        total,
    })
}

fn check_of(node: &Value) -> Option<Check> {
    let text = |key: &str| node[key].as_str().map(str::to_string);
    match node["__typename"].as_str()? {
        "CheckRun" => {
            let (state, note) = match (node["status"].as_str()?, node["conclusion"].as_str()) {
                ("COMPLETED", Some(conclusion)) => match conclusion {
                    "SUCCESS" => (State::Passed, None),
                    "NEUTRAL" => (State::Passed, Some("neutral")),
                    "SKIPPED" => (State::Passed, Some("skipped")),
                    // Not a failure: set aside with the skipped ones.
                    "CANCELLED" => (State::Passed, Some("cancelled")),
                    "TIMED_OUT" => (State::Failed, Some("timed out")),
                    "ACTION_REQUIRED" => (State::Failed, Some("action required")),
                    _ => (State::Failed, None),
                },
                ("IN_PROGRESS", _) => (State::Running, None),
                _ => (State::Running, Some("queued")),
            };
            Some(Check {
                name: text("name")?,
                workflow: node["checkSuite"]["workflowRun"]["workflow"]["name"]
                    .as_str()
                    .map(str::to_string),
                state,
                note: note.map(str::to_string),
                url: text("detailsUrl"),
                started: node["startedAt"].as_str().and_then(parse_utc),
                finished: node["completedAt"].as_str().and_then(parse_utc),
            })
        }
        "StatusContext" => {
            let state = match node["state"].as_str()? {
                "SUCCESS" => State::Passed,
                "FAILURE" | "ERROR" => State::Failed,
                _ => State::Running,
            };
            Some(Check {
                name: text("context")?,
                workflow: None,
                state,
                note: None,
                url: text("targetUrl"),
                started: None,
                finished: None,
            })
        }
        _ => None,
    }
}

/// The CI status of every work folder in `folders` that has one, asking
/// each GitHub host once. `tokens` remembers each host's token between
/// calls; a host with no token is tried again next time, in case the user
/// signed in since. A host that fails is skipped; its error is returned
/// with the statuses found elsewhere.
pub fn check_all(
    folders: &[PathBuf],
    tokens: &mut HashMap<String, String>,
) -> (HashMap<PathBuf, (Target, Status)>, Vec<String>) {
    let targets: Vec<(PathBuf, Target)> = folders
        .iter()
        .filter_map(|f| Some((f.clone(), target(f)?)))
        .collect();
    let mut by_host: HashMap<&str, Vec<Target>> = HashMap::new();
    let mut repo_on: HashMap<&str, &Path> = HashMap::new();
    for (folder, t) in &targets {
        let list = by_host.entry(t.host.as_str()).or_default();
        // Worktrees of one repo on the same commit need asking only once.
        if !list.contains(t) {
            list.push(t.clone());
        }
        repo_on.entry(t.host.as_str()).or_insert(folder.as_path());
    }
    let mut found = HashMap::new();
    let mut errors = Vec::new();
    for (host, list) in by_host {
        if !tokens.contains_key(host)
            && let Some(token) = token(host, repo_on[host])
        {
            tokens.insert(host.to_string(), token);
        }
        let Some(token) = tokens.get(host) else {
            continue;
        };
        match statuses(host, token, &list) {
            Ok(statuses) => found.extend(statuses),
            Err(err) => {
                // A token that stopped working is looked for again next time.
                tokens.remove(host);
                errors.push(format!("{err:#}"));
            }
        }
    }
    let statuses = targets
        .into_iter()
        .filter_map(|(folder, t)| {
            let status = found.get(&t)?.clone();
            Some((folder, (t, status)))
        })
        .collect();
    (statuses, errors)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn github_repos_are_found_from_any_clone_url() {
        let expect = Some(("github.com".into(), "owner".into(), "repo".into()));
        assert_eq!(github_repo_of("git@github.com:owner/repo.git"), expect);
        assert_eq!(github_repo_of("https://github.com/owner/repo"), expect);
        assert_eq!(
            github_repo_of("ssh://git@github.com/owner/repo.git"),
            expect
        );
        assert_eq!(
            github_repo_of("https://github.acme.com/team/tool.git"),
            Some(("github.acme.com".into(), "team".into(), "tool".into()))
        );
        assert_eq!(github_repo_of("https://gitlab.com/owner/repo"), None);
        assert_eq!(github_repo_of("https://github.com/a/b/c"), None);
        assert_eq!(github_repo_of("https://github.com/owner/re\"po"), None);
        assert_eq!(github_repo_of("D:/code/repo"), None);
    }

    #[test]
    fn the_target_is_the_upstream_tip_of_the_checked_out_branch() {
        let dir = tempfile::tempdir().unwrap();
        let (origin, clone) = (dir.path().join("origin"), dir.path().join("clone"));
        std::fs::create_dir(&origin).unwrap();
        git(&origin, &["init", "-q", "-b", "main"]);
        git(&origin, &["config", "user.name", "Test"]);
        git(&origin, &["config", "user.email", "test@example.com"]);
        git(&origin, &["config", "commit.gpgsign", "false"]);
        git(&origin, &["commit", "-q", "--allow-empty", "-m", "one"]);
        git(
            dir.path(),
            &["clone", "-q", origin.to_str().unwrap(), "clone"],
        );
        // A local path is not on GitHub.
        assert_eq!(target(&clone), None);

        git(
            &clone,
            &[
                "remote",
                "set-url",
                "origin",
                "git@github.com:owner/repo.git",
            ],
        );
        git(&clone, &["config", "user.name", "Test"]);
        git(&clone, &["config", "user.email", "test@example.com"]);
        git(&clone, &["config", "commit.gpgsign", "false"]);
        let pushed = String::from_utf8(
            Command::new("git")
                .arg("-C")
                .arg(&clone)
                .args(["rev-parse", "origin/main"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        // A commit not pushed yet does not move the target.
        git(&clone, &["commit", "-q", "--allow-empty", "-m", "two"]);
        let t = target(&clone).unwrap();
        assert_eq!(t.commit, pushed.trim());
        assert_eq!(t.upstream, "origin/main");
        assert_eq!((t.owner.as_str(), t.name.as_str()), ("owner", "repo"));

        // A branch with no upstream has nothing to show.
        git(&clone, &["switch", "-q", "-c", "local"]);
        assert_eq!(target(&clone), None);
        // Nor does a detached HEAD.
        git(&clone, &["switch", "-q", "--detach", "main"]);
        assert_eq!(target(&clone), None);
    }

    #[test]
    fn one_query_asks_about_every_repo_under_its_own_name() {
        let t = |name: &str| Target {
            host: "github.com".into(),
            owner: "o".into(),
            name: name.into(),
            commit: "abc".into(),
            upstream: "origin/main".into(),
        };
        let q = query(&[t("one"), t("two")]);
        assert!(q.contains("r0: repository(owner: \"o\", name: \"one\") { object(oid: \"abc\")"));
        assert!(q.contains("r1: repository(owner: \"o\", name: \"two\")"));
        assert!(q.contains("fragment checks on GitObject"));
    }

    #[test]
    fn reply_states_become_passed_failed_or_running() {
        let reply = r#"{"data":{
          "r0":{"object":{"statusCheckRollup":{"state":"FAILURE","contexts":{"totalCount":5,"nodes":[
            {"__typename":"CheckRun","name":"Format","status":"COMPLETED","conclusion":"SUCCESS","detailsUrl":"https://x/1","startedAt":"2026-12-05T10:00:00Z","completedAt":"2026-12-05T10:00:41Z","checkSuite":{"workflowRun":{"workflow":{"name":"CI"}}}},
            {"__typename":"CheckRun","name":"Tests","status":"COMPLETED","conclusion":"FAILURE","detailsUrl":"https://x/2","checkSuite":{"workflowRun":{"workflow":{"name":"CI"}}}},
            {"__typename":"CheckRun","name":"Docs","status":"COMPLETED","conclusion":"SKIPPED","detailsUrl":null,"checkSuite":{"workflowRun":null}},
            {"__typename":"CheckRun","name":"Deploy","status":"QUEUED","conclusion":null,"detailsUrl":null,"checkSuite":null},
            {"__typename":"StatusContext","context":"ci/jenkins","state":"PENDING","targetUrl":"https://j/3"}
          ]}}}},
          "r1":{"object":{"statusCheckRollup":null}},
          "r2":{"object":{"statusCheckRollup":{"state":"PENDING","contexts":{"totalCount":1,"nodes":[
            {"__typename":"CheckRun","name":"Build","status":"IN_PROGRESS","conclusion":null,"detailsUrl":"https://x/4","startedAt":"2026-12-05T10:00:00Z","checkSuite":null}
          ]}}}},
          "r3":null
        },"errors":[{"message":"Could not resolve to a Repository"}]}"#;
        let found = parse(reply, 4).unwrap();
        let first = found[0].as_ref().unwrap();
        assert_eq!(first.state, State::Failed);
        assert_eq!(first.total, 5);
        let states: Vec<_> = first
            .checks
            .iter()
            .map(|c| (c.name.as_str(), c.state, c.note.as_deref()))
            .collect();
        assert_eq!(
            states,
            [
                ("Format", State::Passed, None),
                ("Tests", State::Failed, None),
                ("Docs", State::Passed, Some("skipped")),
                ("Deploy", State::Running, Some("queued")),
                ("ci/jenkins", State::Running, None),
            ]
        );
        assert_eq!(first.checks[0].workflow.as_deref(), Some("CI"));
        assert_eq!(first.checks[4].url.as_deref(), Some("https://j/3"));
        assert_eq!(first.count(State::Running), 2);
        // The skipped one is not counted as passed.
        assert_eq!(first.count(State::Passed), 1);
        // No checks on the commit, and a repo the token cannot see.
        assert_eq!(found[1], None);
        assert_eq!(found[3], None);
        assert_eq!(found[2].as_ref().unwrap().state, State::Running);
        // Times: a finished job, a running one, and one with no times.
        let ten = parse_utc("2026-12-05T10:00:00Z").unwrap();
        assert_eq!(first.checks[0].duration(ten + 999), Some(41));
        let build = &found[2].as_ref().unwrap().checks[0];
        assert_eq!(build.duration(ten + 90), Some(90));
        assert_eq!(first.checks[3].duration(ten), None);
    }

    #[test]
    fn a_cancelled_check_is_set_aside_not_failed() {
        let run = |name: &str, status: &str, conclusion: &str| {
            format!(
                r#"{{"__typename":"CheckRun","name":"{name}","status":"{status}","conclusion":{conclusion},"detailsUrl":null,"checkSuite":null}}"#
            )
        };
        let rollup = |checks: &[String], total: usize| {
            format!(
                r#"{{"object":{{"statusCheckRollup":{{"state":"FAILURE","contexts":{{"totalCount":{total},"nodes":[{}]}}}}}}}}"#,
                checks.join(",")
            )
        };
        let cancelled = run("Old", "COMPLETED", r#""CANCELLED""#);
        let passed = run("Format", "COMPLETED", r#""SUCCESS""#);
        let running = run("Tests", "IN_PROGRESS", "null");
        let failed = run("Lint", "COMPLETED", r#""FAILURE""#);
        let reply = format!(
            r#"{{"data":{{"r0":{},"r1":{},"r2":{},"r3":{},"r4":{}}}}}"#,
            rollup(&[cancelled.clone(), passed.clone()], 2),
            rollup(&[cancelled.clone(), running], 2),
            rollup(&[cancelled.clone(), failed], 2),
            rollup(std::slice::from_ref(&cancelled), 1),
            // Not every check came back: GitHub's word stands.
            rollup(&[cancelled, passed], 3),
        );
        let found = parse(&reply, 5).unwrap();
        let state = |i: usize| found[i].as_ref().map(|s| s.state);
        assert_eq!(state(0), Some(State::Passed));
        assert_eq!(state(1), Some(State::Running));
        assert_eq!(state(2), Some(State::Failed));
        assert_eq!(state(3), None);
        assert_eq!(state(4), Some(State::Failed));
        let first = found[0].as_ref().unwrap();
        assert!(first.checks[0].skipped());
        assert_eq!(first.count(State::Failed), 0);
        assert_eq!(first.count(State::Passed), 1);
        assert_eq!(first.groups().skipped, [0]);
    }

    #[test]
    fn a_reply_with_no_data_is_an_error_with_githubs_message() {
        let err = parse(r#"{"message":"Bad credentials"}"#, 1).unwrap_err();
        assert_eq!(format!("{err:#}"), "GitHub says: Bad credentials");
    }

    #[test]
    fn the_credential_helpers_answer_gives_the_password() {
        let answer = "protocol=https\nhost=github.com\nusername=me\npassword=gho_abc\n";
        assert_eq!(password_of(answer).as_deref(), Some("gho_abc"));
        assert_eq!(password_of("protocol=https\n"), None);
    }

    #[test]
    fn checks_are_grouped_failed_and_running_first_then_passed_by_workflow_then_skipped() {
        let check = |name: &str, workflow: Option<&str>, state, note: Option<&str>| Check {
            name: name.into(),
            workflow: workflow.map(Into::into),
            state,
            note: note.map(Into::into),
            url: None,
            started: None,
            finished: None,
        };
        let status = Status {
            state: State::Failed,
            checks: vec![
                check("compile", Some("CI"), State::Passed, None),
                check("pin", Some("Publish"), State::Passed, None),
                check("notify", Some("Sim"), State::Passed, Some("skipped")),
                check("test", Some("CI"), State::Failed, None),
                check("lint", Some("CI"), State::Passed, None),
                check("bump", Some("Publish"), State::Running, None),
                check("ci/jenkins", None, State::Passed, None),
            ],
            total: 7,
        };
        assert_eq!(
            status.groups(),
            Groups {
                failed: vec![3],
                running: vec![5],
                passed: vec![("CI".into(), vec![0, 4]), ("Publish".into(), vec![1]),],
                passed_alone: vec![6],
                skipped: vec![2],
            }
        );
    }

    #[test]
    fn github_times_and_durations_read_as_github_shows_them() {
        assert_eq!(parse_utc("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_utc("2026-12-05T10:38:31Z"), Some(1_796_467_111));
        assert_eq!(parse_utc("2024-02-29T00:00:01Z"), Some(1_709_164_801));
        assert_eq!(parse_utc("2026-12-05 10:38:31"), None);
        assert_eq!(format_duration(41), "41s");
        assert_eq!(format_duration(372), "6m 12s");
        assert_eq!(format_duration(3840), "1h 4m");
    }

    #[test]
    fn a_workflows_time_runs_from_its_first_start_to_its_last_finish() {
        let job = |started, finished, state| Check {
            name: "job".into(),
            workflow: Some("CI".into()),
            state,
            note: None,
            url: None,
            started,
            finished,
        };
        let checks = vec![
            job(Some(100), Some(160), State::Passed),
            job(Some(120), Some(400), State::Passed),
            job(Some(130), None, State::Running),
            job(None, None, State::Running),
        ];
        assert_eq!(span(&checks, &[0, 1], 1000), Some(300));
        // One still running: until now.
        assert_eq!(span(&checks, &[0, 2], 1000), Some(900));
        // Queued, not started.
        assert_eq!(span(&checks, &[3], 1000), None);
    }

    #[test]
    fn the_list_of_checks_opens_workflows_and_the_skipped_ones_on_request() {
        let check = |workflow: Option<&str>, state, note: Option<&str>| Check {
            name: "job".into(),
            workflow: workflow.map(Into::into),
            state,
            note: note.map(Into::into),
            url: Some("https://x".into()),
            started: None,
            finished: None,
        };
        let status = Status {
            state: State::Failed,
            checks: vec![
                check(Some("CI"), State::Passed, None),
                check(Some("CI"), State::Failed, None),
                check(None, State::Passed, None),
                check(Some("CI"), State::Passed, Some("skipped")),
                check(Some("CI"), State::Passed, None),
            ],
            total: 5,
        };
        let top = |index| Row::Check {
            index,
            indent: false,
            workflow: true,
        };
        let under = |index, workflow| Row::Check {
            index,
            indent: true,
            workflow,
        };
        let folded = status.rows(&HashSet::new(), false);
        assert_eq!(
            folded,
            [
                top(1),
                Row::Passed,
                Row::Workflow {
                    name: "CI".into(),
                    open: false,
                    jobs: vec![0, 4]
                },
                under(2, false),
                Row::Skipped {
                    open: false,
                    count: 1
                },
            ]
        );
        assert!(!status.can_pick(&Row::Passed));
        assert!(status.can_pick(&folded[2]));

        let open = status.rows(&HashSet::from(["CI".to_string()]), true);
        assert_eq!(open.len(), 8);
        assert_eq!(open[3], under(0, false));
        assert_eq!(open[4], under(4, false));
        assert_eq!(open[7], under(3, true));
        // A skipped check did not run: nothing to open.
        assert!(!status.can_pick(&open[7]));
    }
}

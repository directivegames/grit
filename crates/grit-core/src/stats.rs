//! Numbers for the Stats tab: commits over time, how many of them an AI
//! tool helped write, and commits per author, on the checked-out branch.
//! Commits by the GitHub Actions bot are left out.
//!
//! The walk reads only commit objects (dates, authors, messages), never
//! trees or diffs, so a repo of ten thousand commits takes well under a
//! second.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context as _, Result};

use crate::ObjectId;

/// What the Stats tab needs to know about one commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    /// The author's time, in seconds since 1970 (UTC).
    pub time: i64,
    /// The author as `.mailmap` names them.
    pub author: String,
    pub email: String,
    /// An AI tool left its mark on the commit; see [`ai_assisted`].
    pub ai: bool,
}

/// Every commit reachable from HEAD, newest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct History {
    /// HEAD's commit, to tell when the branch moved.
    pub tip: ObjectId,
    /// The checked-out branch; `None` when HEAD is detached.
    pub branch: Option<String>,
    pub commits: Vec<Commit>,
}

/// HEAD's commit, or `None` in a repo with no commits yet. Cheap: grit asks
/// this to tell whether [`read`] needs to run again.
pub fn tip(repo: &Path) -> Result<Option<ObjectId>> {
    let git_repo = gix::open(repo).with_context(|| format!("cannot open {}", repo.display()))?;
    Ok(git_repo.head_id().ok().map(|id| id.detach()))
}

/// Reads every commit reachable from HEAD, except those by the GitHub
/// Actions bot. `None` in a repo with no commits.
pub fn read(repo: &Path) -> Result<Option<History>> {
    let git_repo = gix::open(repo).with_context(|| format!("cannot open {}", repo.display()))?;
    let Ok(tip) = git_repo.head_id() else {
        return Ok(None);
    };
    let tip = tip.detach();
    let branch = git_repo
        .head_name()
        .ok()
        .flatten()
        .map(|name| name.shorten().to_string());
    let mailmap = git_repo.open_mailmap();
    let mut commits = Vec::new();
    let walk = git_repo
        .rev_walk([tip])
        .all()
        .with_context(|| format!("cannot read the history of {}", repo.display()))?;
    for info in walk {
        let info = info?;
        let commit = info.object()?;
        let author = commit.author()?;
        let time = author.time()?.seconds;
        let who = mailmap.resolve(author);
        let (name, email) = (who.name.to_string(), who.email.to_string());
        if github_actions(&name, &email) {
            continue;
        }
        let ai = ai_assisted(&commit.message_raw_sloppy().to_string(), &name, &email);
        commits.push(Commit {
            time,
            author: name,
            email,
            ai,
        });
    }
    Ok(Some(History {
        tip,
        branch,
        commits,
    }))
}

/// Whether the GitHub Actions bot made a commit, as release and version
/// bump workflows do. Such commits are not anybody's work, so Stats skips
/// them. The bot signs as `github-actions[bot]`, or `github-actions` with
/// `github-actions@github.com` in older workflows.
pub fn github_actions(author: &str, email: &str) -> bool {
    let bot = |text: &str| text.to_lowercase().contains("github-actions");
    bot(author) || bot(email)
}

/// AI tools and models grit knows by name, as they appear in a trailer or
/// a bot's name.
const AI_NAMES: &[&str] = &[
    "claude",
    "anthropic",
    "copilot",
    "cursor",
    "codex",
    "openai",
    "chatgpt",
    "gemini",
    "devin",
    "aider",
    "jules",
    "grok",
    "composer",
    "gpt",
];

/// Trailers that name the AI tool or model behind a commit when they name
/// one of `AI_NAMES`. Cursor writes `Made-with: Cursor`; some teams add
/// `Model: Gemini 4 Neon` by hand or with a hook.
const AI_TRAILERS: &[&str] = &["co-authored-by:", "made-with:", "model:"];

/// Whether an AI tool left its mark on a commit: a `Co-authored-by`,
/// `Made-with` or `Model` line naming one, a trailer whose key names one
/// (Claude Code on the web writes `Claude-Session: <link>`), a "Generated
/// with Claude Code" line, aider's `aider:` prefix or `(aider)` author, or
/// an AI bot as the author. A summary in the form `type(scope): text`, such
/// as `fix(editor): keep the toolbar`, counts too: AI tools write their
/// summaries that way. A commit made with AI that says nothing of it and
/// has a plain summary cannot be told apart.
pub fn ai_assisted(message: &str, author: &str, email: &str) -> bool {
    if typed_summary(message.lines().next().unwrap_or("")) {
        return true;
    }
    let names_ai = |text: &str| AI_NAMES.iter().any(|name| text.contains(name));
    let message = message.to_lowercase();
    if message.starts_with("aider: ") {
        return true;
    }
    // A trailer key is one word with a dash, as in `Claude-Session:`, below
    // the summary line, so a summary such as `cursor: fix blink` is not one.
    let ai_key = |line: &str| {
        line.split_once(':').is_some_and(|(key, _)| {
            key.contains('-') && !key.contains(char::is_whitespace) && names_ai(key)
        })
    };
    let marked = message.lines().map(str::trim).enumerate().any(|(i, line)| {
        (AI_TRAILERS.iter().any(|t| line.starts_with(t)) && names_ai(line))
            || (i > 0 && ai_key(line))
            || line.contains("generated with [claude code]")
            || line.contains("generated with claude code")
    });
    if marked {
        return true;
    }
    let (author, email) = (author.to_lowercase(), email.to_lowercase());
    author.ends_with("(aider)")
        || ((author.contains("[bot]") || email.contains("[bot]"))
            && (names_ai(&author) || names_ai(&email)))
}

/// Whether a summary reads `type(scope): text` or `type(scope)!: text`: a
/// lowercase word, a scope in brackets, a colon and a space, then text.
fn typed_summary(summary: &str) -> bool {
    let kind = summary.bytes().take_while(u8::is_ascii_lowercase).count();
    let Some(rest) = summary[kind..].strip_prefix('(').filter(|_| kind > 0) else {
        return false;
    };
    let Some((scope, rest)) = rest.split_once(')') else {
        return false;
    };
    let rest = rest.strip_prefix('!').unwrap_or(rest);
    !scope.is_empty()
        && !scope.starts_with(char::is_whitespace)
        && rest
            .strip_prefix(": ")
            .is_some_and(|text| text.starts_with(|c: char| !c.is_whitespace()))
}

/// How far back the Stats tab looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Range {
    Months3,
    Months6,
    Year,
    #[default]
    All,
}

impl Range {
    pub const ALL: [Range; 4] = [Range::Months3, Range::Months6, Range::Year, Range::All];

    pub fn label(self) -> &'static str {
        match self {
            Range::Months3 => "3 months",
            Range::Months6 => "6 months",
            Range::Year => "1 year",
            Range::All => "All",
        }
    }

    /// The first second the range covers, or `None` for the whole history.
    pub fn since(self, now: i64) -> Option<i64> {
        let days = match self {
            Range::Months3 => 91,
            Range::Months6 => 182,
            Range::Year => 365,
            Range::All => return None,
        };
        Some(now - days * DAY)
    }
}

const DAY: i64 = 86_400;
const WEEK: i64 = 7 * DAY;
/// 1970-01-05, the first Monday after the epoch: weeks start on Monday.
const MONDAY: i64 = 4 * DAY;

/// The Monday 00:00 UTC that starts the week holding `time`.
pub fn week_start(time: i64) -> i64 {
    (time - MONDAY).div_euclid(WEEK) * WEEK + MONDAY
}

/// How long one point of the charts covers: a day while the range is short
/// (under 8 weeks, as for a new repo), else a week.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Step {
    Day,
    #[default]
    Week,
}

impl Step {
    pub fn seconds(self) -> i64 {
        match self {
            Step::Day => DAY,
            Step::Week => WEEK,
        }
    }

    /// The start of the day (UTC) or week (Monday) holding `time`.
    pub fn start(self, time: i64) -> i64 {
        match self {
            Step::Day => time.div_euclid(DAY) * DAY,
            Step::Week => week_start(time),
        }
    }
}

/// Ranges shorter than this get a point a day.
const DAILY_UNDER: i64 = 8 * WEEK;

/// One day or week of the charts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Point {
    /// When the day or week starts, in seconds since 1970.
    pub start: i64,
    /// Commits up to its end, from the branch's first commit.
    pub total: usize,
    pub ai: usize,
    /// Commits made in it.
    pub commits: usize,
    pub ai_commits: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Author {
    pub name: String,
    pub commits: usize,
    pub ai: usize,
}

/// What the Stats tab shows for one range.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Stats {
    /// Commits on the branch, and how many of them AI helped with.
    pub total: usize,
    pub ai: usize,
    /// The same within the range.
    pub in_range: usize,
    pub ai_in_range: usize,
    /// One point per day or week of the range (see `step`), at least two
    /// once there is a commit.
    pub points: Vec<Point>,
    pub step: Step,
    /// Authors with commits in the range, the most commits first.
    pub authors: Vec<Author>,
}

/// Counts `commits` for the range starting at `since` (`None`: all of it),
/// with weeks up to the one holding `now`. Authors are told apart by email,
/// as `.mailmap` resolves them, and named as in their newest commit.
pub fn summarize(commits: &[Commit], since: Option<i64>, now: i64) -> Stats {
    let mut stats = Stats {
        total: commits.len(),
        ai: commits.iter().filter(|c| c.ai).count(),
        ..Stats::default()
    };
    let Some(first) = commits.iter().map(|c| c.time).min() else {
        return stats;
    };
    let in_range = |c: &&Commit| since.is_none_or(|s| c.time >= s);

    // Authors in the range. `commits` is newest first, so the first name
    // seen for an email is the newest.
    let mut by_email: HashMap<String, usize> = HashMap::new();
    for commit in commits.iter().filter(in_range) {
        stats.in_range += 1;
        stats.ai_in_range += usize::from(commit.ai);
        let key = commit.email.to_lowercase();
        let ix = *by_email.entry(key).or_insert_with(|| {
            stats.authors.push(Author {
                name: commit.author.clone(),
                commits: 0,
                ai: 0,
            });
            stats.authors.len() - 1
        });
        stats.authors[ix].commits += 1;
        stats.authors[ix].ai += usize::from(commit.ai);
    }
    stats
        .authors
        .sort_by(|a, b| b.commits.cmp(&a.commits).then_with(|| a.name.cmp(&b.name)));

    // A point per day or week. A commit dated in the future (a wrong clock)
    // counts in the last one.
    let from = since.map_or(first, |s| s.max(first)).min(now);
    let step = if now.max(first) - from < DAILY_UNDER {
        Step::Day
    } else {
        Step::Week
    };
    stats.step = step;
    let last = step.start(now.max(first));
    let mut times: Vec<(i64, bool)> = commits.iter().map(|c| (c.time, c.ai)).collect();
    times.sort_unstable();
    let (mut at, mut total, mut ai) = (0, 0, 0);
    let mut start = step.start(from);
    while start <= last {
        let end = start + step.seconds();
        let (mut made, mut made_ai) = (0, 0);
        while at < times.len() && (times[at].0 < end || start == last) {
            let (time, is_ai) = times[at];
            total += 1;
            ai += usize::from(is_ai);
            // Earlier commits only add to the running total.
            if time >= start {
                made += 1;
                made_ai += usize::from(is_ai);
            }
            at += 1;
        }
        stats.points.push(Point {
            start,
            total,
            ai,
            commits: made,
            ai_commits: made_ai,
        });
        start = end;
    }
    // A line needs two points: start a lone one from where it stood before.
    if let [only] = stats.points[..] {
        stats.points.insert(
            0,
            Point {
                start: only.start - step.seconds(),
                total: only.total - only.commits,
                ai: only.ai - only.ai_commits,
                commits: 0,
                ai_commits: 0,
            },
        );
    }
    stats
}

/// The UTC date of `time` as year, month (1 to 12) and day.
pub fn date(time: i64) -> (i64, u32, u32) {
    // Howard Hinnant's civil_from_days.
    let z = time.div_euclid(DAY) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// `Dec 1, 2026`.
pub fn format_day(time: i64) -> String {
    let (y, m, d) = date(time);
    format!("{} {d}, {y}", MONTHS[m as usize - 1])
}

/// `Dec 5`.
pub fn format_short_day(time: i64) -> String {
    let (_, m, d) = date(time);
    format!("{} {d}", MONTHS[m as usize - 1])
}

/// `Dec 2026`.
pub fn format_month(time: i64) -> String {
    let (y, m, _) = date(time);
    format!("{} {y}", MONTHS[m as usize - 1])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn ai_tools_are_found_by_the_marks_they_leave() {
        let ai = |message: &str| ai_assisted(message, "Sam", "sam@example.com");
        assert!(ai(
            "Fix it\n\nCo-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>\n"
        ));
        assert!(ai(
            "Fix it\n\nCo-authored-by: Copilot <175728472+Copilot@users.noreply.github.com>"
        ));
        assert!(ai(
            "Fix it\n\n🤖 Generated with [Claude Code](https://claude.com/claude-code)"
        ));
        assert!(ai(
            "Speed up the tree\n\n- Memoize rows\n\nMade-with: Cursor"
        ));
        assert!(ai("Fix the toast\n\nModel: Gemini 4 Neon"));
        assert!(ai("Fix the toast\n\nModel: Cursor Grok 4.7"));
        assert!(ai("Fix the toast\n\nModel: Composer"));
        assert!(ai("Fix the toast\n\nModel: GPT-5.6 Sol"));
        assert!(ai(
            "Fix the store\n\nClaude-Session: https://claude.ai/code/session_01abc"
        ));
        assert!(ai("feat(engine,netlab): send GSS inputs once"));
        assert!(ai("fix(editor)!: drop the old toolbar"));
        assert!(ai("aider: Add the parser"));
        assert!(ai_assisted("Fix it", "Sam (aider)", "sam@example.com"));
        assert!(ai_assisted(
            "Fix it",
            "copilot-swe-agent[bot]",
            "198982749+Copilot@users.noreply.github.com"
        ));
        // A person, a bot that is not an AI, and a word in passing.
        assert!(!ai("Fix it\n\nCo-authored-by: Mei <mei@example.com>"));
        assert!(!ai_assisted(
            "Bump deps",
            "dependabot[bot]",
            "x@users.noreply.github.com"
        ));
        assert!(!ai("Move the cursor with the arrow keys"));
        assert!(!ai("Fix it\n\nMade-with: love"));
        assert!(!ai("Fix it\n\nModel: the new shadow pass"));
        assert!(!ai("cursor-blink: stop on focus loss"));
        // A type with no scope, an empty scope, or brackets later on.
        assert!(!ai("fix: keep the toolbar"));
        assert!(!ai("fix(): keep the toolbar"));
        assert!(!ai("Fix the toolbar (editor): keep it"));
        assert!(!ai("Merge branch 'fix(editor)' into develop"));
        assert!(!ai("Fix it\n\nSee the cursor-style docs: they changed"));
    }

    #[test]
    fn github_actions_bot_commits_are_told_apart_from_people() {
        assert!(github_actions(
            "github-actions[bot]",
            "41898282+github-actions[bot]@users.noreply.github.com"
        ));
        assert!(github_actions(
            "github-actions",
            "github-actions@github.com"
        ));
        assert!(github_actions(
            "Release Bot",
            "41898282+github-actions[bot]@users.noreply.github.com"
        ));
        assert!(!github_actions("Sam", "sam@example.com"));
        assert!(!github_actions(
            "dependabot[bot]",
            "49699333+dependabot[bot]@users.noreply.github.com"
        ));
    }

    #[test]
    fn dates_read_back_as_the_calendar_has_them() {
        assert_eq!(date(0), (1970, 1, 1));
        assert_eq!(date(1_709_164_801), (2024, 2, 29));
        assert_eq!(date(1_796_467_111), (2026, 12, 5));
        assert_eq!(format_day(1_796_467_111), "Dec 5, 2026");
        assert_eq!(format_month(1_796_467_111), "Dec 2026");
        assert_eq!(format_short_day(1_796_467_111), "Dec 5");
        // Weeks start on Monday: 2026-12-05 is a Saturday, after Monday the 30th.
        assert_eq!(date(week_start(1_796_467_111)), (2026, 11, 30));
        assert_eq!(
            week_start(week_start(1_796_467_111)),
            week_start(1_796_467_111)
        );
    }

    fn commit(time: i64, email: &str, ai: bool) -> Commit {
        Commit {
            time,
            author: email.split('@').next().unwrap().to_string(),
            email: email.into(),
            ai,
        }
    }

    fn point(start: i64, total: usize, ai: usize, commits: usize, ai_commits: usize) -> Point {
        Point {
            start,
            total,
            ai,
            commits,
            ai_commits,
        }
    }

    #[test]
    fn a_short_range_has_a_point_a_day_with_totals_from_the_first_commit() {
        let monday = week_start(1_796_467_111);
        let now = monday + 2 * DAY + 3600;
        // Newest first, as `read` gives them.
        let commits = vec![
            commit(now - DAY, "sam@x", true),
            commit(monday - DAY, "SAM@x", false),
            commit(monday - 8 * DAY, "mei@x", true),
            commit(monday - 30 * DAY, "mei@x", false),
        ];
        let all = summarize(&commits, None, now);
        assert_eq!((all.total, all.ai, all.in_range), (4, 2, 4));
        assert_eq!(all.step, Step::Day);
        assert_eq!(all.points.len(), 33);
        assert_eq!(all.points[0], point(monday - 30 * DAY, 1, 0, 1, 0));
        assert_eq!(
            *all.points.last().unwrap(),
            point(monday + 2 * DAY, 4, 2, 0, 0)
        );
        // Totals never go down, and the days add up to the commits.
        assert!(all.points.windows(2).all(|w| w[0].total <= w[1].total));
        assert_eq!(all.points.iter().map(|p| p.commits).sum::<usize>(), 4);

        let days = summarize(&commits, Some(monday - 2 * DAY), now);
        assert_eq!((days.total, days.in_range, days.ai_in_range), (4, 2, 1));
        assert_eq!(
            days.points,
            [
                point(monday - 2 * DAY, 2, 1, 0, 0),
                point(monday - DAY, 3, 1, 1, 0),
                point(monday, 3, 1, 0, 0),
                point(monday + DAY, 4, 2, 1, 1),
                point(monday + 2 * DAY, 4, 2, 0, 0),
            ]
        );
        // One author, under two spellings of the email, named as in the newest commit.
        assert_eq!(
            days.authors,
            [Author {
                name: "sam".into(),
                commits: 2,
                ai: 1
            }]
        );
        assert_eq!(all.authors[0].commits, 2);
        assert_eq!(summarize(&[], None, now), Stats::default());
    }

    #[test]
    fn a_long_range_has_a_point_a_week() {
        let monday = week_start(1_796_467_111);
        let now = monday + 3 * DAY;
        let commits = vec![
            commit(monday + DAY, "sam@x", true),
            commit(monday - WEEK + DAY, "sam@x", false),
            commit(monday - WEEK, "sam@x", true),
            commit(monday - 20 * WEEK, "sam@x", false),
        ];
        let stats = summarize(&commits, None, now);
        assert_eq!(stats.step, Step::Week);
        assert_eq!(stats.points.len(), 21);
        let [.., before, last] = stats.points[..] else {
            panic!("too few points");
        };
        assert_eq!(before, point(monday - WEEK, 3, 1, 2, 1));
        assert_eq!(last, point(monday, 4, 2, 1, 1));
    }

    #[test]
    fn a_repo_one_day_old_still_draws_a_line() {
        let now = 1_796_467_111;
        let commits = vec![
            commit(now - 60, "sam@x", true),
            commit(now - 3600, "sam@x", false),
        ];
        let stats = summarize(&commits, None, now);
        let today = Step::Day.start(now);
        assert_eq!(
            stats.points,
            [point(today - DAY, 0, 0, 0, 0), point(today, 2, 1, 2, 1)]
        );
    }

    #[test]
    fn the_walk_reads_every_commit_on_head_with_mailmap_names_but_not_the_actions_bot() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(dir.path())
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init", "-q", "-b", "main"]);
        assert_eq!(read(dir.path()).unwrap(), None);
        git(&["config", "user.name", "Old Name"]);
        git(&["config", "user.email", "me@example.com"]);
        git(&["config", "commit.gpgsign", "false"]);
        git(&["commit", "-q", "--allow-empty", "-m", "one"]);
        git(&[
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "two\n\nCo-Authored-By: Claude <noreply@anthropic.com>",
        ]);
        git(&[
            "-c",
            "user.name=github-actions[bot]",
            "-c",
            "user.email=41898282+github-actions[bot]@users.noreply.github.com",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "Bump the version",
        ]);
        std::fs::write(dir.path().join(".mailmap"), "New Name <me@example.com>\n").unwrap();
        let history = read(dir.path()).unwrap().unwrap();
        assert_eq!(history.branch.as_deref(), Some("main"));
        assert_eq!(Some(history.tip), tip(dir.path()).unwrap());
        let seen: Vec<_> = history
            .commits
            .iter()
            .map(|c| (c.author.as_str(), c.ai))
            .collect();
        assert_eq!(seen, [("New Name", true), ("New Name", false)]);
    }
}

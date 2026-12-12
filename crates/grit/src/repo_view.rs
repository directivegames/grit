//! The right pane: one repo or worktree. Its refs on the left, and beside
//! them two tabs: the local changes with a file's diff, and the history with
//! a commit's details under it.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState, MoveDown};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::resizable::{h_resizable, resizable_panel, v_resizable};
use gpui_kit::component::select::{
    SearchableVec, Select, SelectEvent, SelectGroup, SelectItem, SelectState,
};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tab::TabBar;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::nav;
use crate::prefs;
use crate::shortcuts;
use crate::skin::{self, Part};
use crate::zoom;
use crate::zoom::upx;
use grit_core::ObjectId;
use grit_core::branch::ResetMode;
use grit_core::file_history::{self, FileCommit};
use grit_core::pick::Picks;
use grit_core::preview::Versions;
use grit_core::repo::{self, CommitRow, CopyText, RefKind, Scope};
use grit_core::search::{self, Query};
use grit_core::watch::{self, GitWatcher, WorkWatcher};
use grit_core::{branch, cleanup, diff_tool, remote, stash, submodule};

use crate::changes_panel::{ChangesEvent, ChangesPanel};
use crate::ci::{self, Ci};
use crate::cleanup_dialog;
use crate::commit_panel::{CommitPanel, CommitPanelEvent};
use crate::confirm::{Question, confirm};
use crate::diff_view::{selection_color, tint_header};
use crate::files_panel::{FilesEvent, FilesPanel};
use crate::form::{Form, open_form};
use crate::graph_view::{graph_cell, graph_width, graph_width_range};
use crate::refs_panel::{RefsEvent, RefsPanel};
use crate::stats_panel::StatsPanel;
use crate::terminal_view::{TerminalEvent, TerminalView};
use grit_core::ci::Row;

mod conflicts;

/// A git command that talks to a remote, run from the header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteOp {
    Fetch,
    Pull,
    Rebase,
    Push,
}

impl RemoteOp {
    fn done(self) -> &'static str {
        match self {
            Self::Fetch => "Fetched",
            Self::Pull => "Pulled",
            Self::Rebase => "Pulled and rebased",
            Self::Push => "Pushed",
        }
    }
}

/// The tab beside the refs: the local changes, the history, or the files
/// in the work folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Local,
    Commits,
    Files,
    /// Commits over time and per author.
    Stats,
}

impl Page {
    /// The tabs in the order they show.
    const ALL: [Page; 4] = [Page::Local, Page::Commits, Page::Files, Page::Stats];

    /// The tab after this one, or before it with `back`, going round at
    /// the ends.
    fn next(self, back: bool) -> Page {
        let at = Page::ALL.iter().position(|p| *p == self).unwrap_or(0);
        let n = Page::ALL.len();
        Page::ALL[if back { (at + n - 1) % n } else { (at + 1) % n }]
    }
}

/// The branch picker's names for every branch and for the checked-out one.
const ALL_BRANCHES: &str = "All branches";
const CURRENT_BRANCH: &str = "Current branch";

/// A row of the branch picker over the commit list.
#[derive(Clone)]
struct ScopeItem {
    title: SharedString,
    value: Scope,
}

impl ScopeItem {
    fn new(title: impl Into<SharedString>, value: Scope) -> Self {
        Self {
            title: title.into(),
            value,
        }
    }
}

impl SelectItem for ScopeItem {
    type Value = Scope;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &Scope {
        &self.value
    }
}

/// The branch picker's rows, in groups.
type ScopeItems = SearchableVec<SelectGroup<ScopeItem>>;

/// What the right-click menu of a commit in the history does to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommitAction {
    CherryPick,
    Revert,
    Reset(ResetMode),
    CheckOut,
    Copy(CopyText),
}

/// What the right-click menu of a commit needs to know. The commit list and
/// a file's or folder's history share it, so it names the commit by its id.
#[derive(Clone)]
struct CommitMenu {
    id: ObjectId,
    short: SharedString,
    summary: SharedString,
    view: WeakEntity<RepoView>,
    /// The checked-out branch, or "HEAD" when it is detached.
    head: SharedString,
    on_head_line: bool,
    merge: bool,
    /// This commit is checked out already, with no branch.
    detached_here: bool,
    /// The commits Copy acts on, in list order: every picked one if this
    /// one is picked, else only this one. Filled when the menu opens.
    picked: Vec<ObjectId>,
}

impl CommitMenu {
    fn item(&self, label: impl Into<SharedString>, action: CommitAction) -> PopupMenuItem {
        let (view, info) = (self.view.clone(), self.clone());
        PopupMenuItem::new(label).on_click(move |_, window, cx| {
            let _ = view.update(cx, |this, cx| this.commit_action(&info, action, window, cx));
        })
    }

    /// The menu: copy only, when several commits are picked.
    fn items(self, menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
        let picked = self.picked.len();
        if picked > 1 {
            let copy = |label: String, what| self.item(label, CommitAction::Copy(what));
            return menu
                .item(copy(
                    format!("Copy {picked} hashes and messages"),
                    CopyText::HashesAndMessages,
                ))
                .item(copy(format!("Copy {picked} hashes"), CopyText::Hashes));
        }
        let (tag_view, branch_view) = (self.view.clone(), self.view.clone());
        let (id, short, summary) = (self.id, self.short.clone(), self.summary.clone());
        let tag_short = short.clone();
        let reset = self.clone();
        let revert = if self.merge {
            "Revert merge against its first parent"
        } else {
            "Revert commit"
        };
        menu.item(
            PopupMenuItem::new("Create branch here…").on_click(move |_, window, cx| {
                let _ = branch_view.update(cx, |this, cx| {
                    this.open_branch_dialog(id.to_string(), format!("commit {short}"), window, cx)
                });
            }),
        )
        .item(
            PopupMenuItem::new("Create tag here…").on_click(move |_, window, cx| {
                let _ = tag_view.update(cx, |this, cx| {
                    this.open_tag_dialog(id, tag_short.clone(), summary.clone(), window, cx)
                });
            }),
        )
        .separator()
        .item(
            self.item("Check out this commit…", CommitAction::CheckOut)
                .disabled(self.detached_here),
        )
        .item(
            self.item(
                format!("Cherry-pick onto {}", self.head),
                CommitAction::CherryPick,
            )
            .disabled(self.on_head_line),
        )
        .item(self.item(revert, CommitAction::Revert))
        .submenu(
            format!("Reset {} to here", self.head),
            window,
            cx,
            move |menu, _, _| {
                let item = |label, mode| reset.item(label, CommitAction::Reset(mode));
                menu.item(item("Soft: keep changes staged…", ResetMode::Soft))
                    .item(item("Mixed: keep changes unstaged…", ResetMode::Mixed))
                    .item(item("Hard: discard changes…", ResetMode::Hard))
            },
        )
        .separator()
        .item(self.item(
            "Copy hash and message",
            CommitAction::Copy(CopyText::HashesAndMessages),
        ))
        .item(self.item("Copy commit hash", CommitAction::Copy(CopyText::Hashes)))
    }
}

/// The question before resetting `head` to commit `short`. `after` is how
/// many commits leave the branch, `changed` how many files have uncommitted
/// changes. Hard loses both, so it says so in red; Soft and Mixed keep them.
fn reset_question(
    mode: ResetMode,
    head: &str,
    short: &str,
    after: usize,
    changed: usize,
) -> Question {
    let commits = match after {
        1 => "the commit after it".to_string(),
        n => format!("the {n} commits after it"),
    };
    let moves = format!("Moves {head} to {short}.");
    match mode {
        ResetMode::Hard => {
            let mut body = format!("{moves} The work folder is made to match it.");
            body.push_str(&match changed {
                0 => " There are no uncommitted changes.".to_string(),
                1 => " Uncommitted changes in 1 file are lost.".to_string(),
                n => format!(" Uncommitted changes in {n} files are lost."),
            });
            if after > 0 {
                body.push_str(&format!(
                    " {} leave {head} and are lost, unless another branch or tag has them.",
                    capitalize(&commits)
                ));
            }
            Question {
                title: format!("Reset {head} to {short} and discard changes?").into(),
                body: body.into(),
                ok: "Reset Hard".into(),
                danger: true,
            }
        }
        ResetMode::Mixed | ResetMode::Soft => {
            let how = if mode == ResetMode::Soft {
                "staged"
            } else {
                "unstaged"
            };
            let kept = if after > 0 {
                format!(
                    " The changes of {commits} stay in the work folder, {how}, with any you have now."
                )
            } else if mode == ResetMode::Mixed {
                " Staged changes are unstaged; nothing else changes.".to_string()
            } else {
                String::new()
            };
            Question {
                title: format!("Reset {head} to {short} ({})?", mode.name()).into(),
                body: format!("{moves}{kept}").into(),
                ok: "Reset".into(),
                danger: false,
            }
        }
    }
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Rows per chunk sent from the history thread. The first chunk is on screen
/// before the rest of the walk is done.
const CHUNK: usize = 500;
/// Stop walking after this many commits.
const MAX_COMMITS: usize = 200_000;
const ROW_HEIGHT: f32 = 26.;
/// How long a notice that a write worked stays under the header.
const NOTICE_TIME: Duration = Duration::from_secs(5);
/// The longest the line saying a diff tool is opening stays.
const OPENING_TIME: Duration = Duration::from_secs(20);

/// How often an open repo's CI status is read while its checks run, how
/// long after a push it is read that often, and how soon a git change may
/// read it again.
const CI_POLL: Duration = Duration::from_secs(20);
const CI_AFTER_PUSH: Duration = Duration::from_secs(3 * 60);
const CI_SOON: Duration = Duration::from_secs(30);
/// How many rows Page Up and Page Down move in the list of checks.
const CI_PAGE: usize = 8;
/// How long typing in the commit search must pause before it searches.
const SEARCH_DELAY: Duration = Duration::from_millis(150);
/// The same for a search of the changes, which is slower to run.
const PICKAXE_DELAY: Duration = Duration::from_millis(400);
/// The search box's placeholder, for each kind of search.
const SEARCH_COMMITS: &str = "Search messages, authors and hashes";
const SEARCH_CHANGES: &str = "Search changes: text added or removed";
/// The graph column's dragged width in the saved panel sizes.
const GRAPH_KEY: &str = "graph";

/// What is dragged when the graph column is resized.
#[derive(Clone)]
struct GraphDrag;

impl Render for GraphDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// What a repo view asks of the window.
pub enum RepoViewEvent {
    /// Open the work folder at this path: a submodule, or the repo holding one.
    Open(PathBuf),
    /// Put the submodule at this path in the repo list, or take it off.
    ShowSubmodule(PathBuf, bool),
    /// A submodule was added, removed or checked out: read them again.
    SubmodulesChanged,
    /// `git worktree add` from the refs tree finished: the new folder, or
    /// the error.
    WorktreeAdded(Result<PathBuf, String>),
}

impl EventEmitter<RepoViewEvent> for RepoView {}

pub struct RepoView {
    path: PathBuf,
    name: SharedString,
    /// For a submodule: the work folder that holds it, and that folder's name.
    parent: Option<(PathBuf, SharedString)>,
    branch: Option<SharedString>,
    commits: Vec<CommitRow>,
    /// The widest graph among the rows on screen, in lanes: the graph
    /// column's width until the user drags it.
    view_lanes: u16,
    /// The graph column's width while it is dragged, before it is saved.
    dragged_graph: Option<Pixels>,
    loading: bool,
    error: Option<SharedString>,
    /// The commit row shown in the pane below.
    selected: Option<usize>,
    /// The picked commits: the selected one, and more with Ctrl or Shift.
    picks: Picks<ObjectId>,
    /// Which branches the commit list shows.
    scope: Scope,
    /// The branch picker over the commit list.
    scope_picker: Option<Entity<SelectState<ScopeItems>>>,
    /// Set the picker to `scope` on the next draw, which has the window.
    sync_scope_picker: bool,
    /// The branches in the picker, to rebuild it only when they change.
    scope_branches: Vec<Scope>,
    /// Rows for the picker, put in on the next draw, which has the window.
    new_scope_items: Option<ScopeItems>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    /// The frames of the panels this view draws itself, the commits and the
    /// diff on Local changes: the keys are in a panel while its frame holds
    /// them, and its header is tinted. The other panels keep their own.
    frames: [FocusHandle; 2],
    panel: Entity<CommitPanel>,
    page: Page,
    /// The tab was picked, by the user or by a status read: the status no
    /// longer chooses it. Coming back to the repo or a branch change make the
    /// next status read choose again.
    page_settled: bool,
    /// The branch the last status read saw (`Some(None)` when detached), to
    /// notice a checkout made anywhere.
    seen_branch: Option<Option<String>>,
    /// Made on first draw, because their text boxes need the window.
    changes: Option<Entity<ChangesPanel>>,
    refs: Option<Entity<RefsPanel>>,
    /// The Files tab's tree. It reads nothing until the tab first shows.
    files: Option<Entity<FilesPanel>>,
    /// A ref was clicked before its commit was loaded: select it when it comes.
    pending_jump: Option<ObjectId>,
    _load: Task<()>,
    /// The fetch, pull or push running now.
    remote_op: Option<RemoteOp>,
    /// A git write is running: header buttons and ref actions wait for it.
    busy: bool,
    _remote_task: Option<Task<()>>,
    /// What the last header action did, or git's error; `true` for an error.
    notice: Option<(SharedString, bool)>,
    /// Hides a notice that says a write worked. Errors stay until closed.
    _notice_timer: Option<Task<()>>,
    /// Says a diff tool is on its way, with a spinner.
    opening: Option<SharedString>,
    /// Counts the diff tools opened, so an old one does not hide a new one's line.
    opening_id: u64,
    /// Hides `opening` if the tool never takes the focus.
    _opening_timer: Option<Task<()>>,
    /// The remote's web page; `None` while unknown or when there is none.
    web_url: Option<String>,
    _web_task: Task<()>,
    /// This repo is the one on show in the window.
    on_show: bool,
    /// The Stats tab, made the first time it is shown.
    stats: Option<Entity<StatsPanel>>,
    /// The CI status of every work folder; this view shows its own.
    ci: Entity<Ci>,
    /// The list of checks under the CI button is open.
    ci_open: bool,
    /// The workflows opened in the list of checks, and whether the skipped
    /// checks are open.
    ci_unfolded: std::collections::HashSet<String>,
    ci_skipped_open: bool,
    /// The list of checks has the keys while it is open.
    ci_focus: FocusHandle,
    /// The keys on the Stats tab, so Tab and the window's shortcuts reach
    /// grit there.
    page_focus: FocusHandle,
    /// The row of the list the keys are on, as an index into
    /// `Status::rows`.
    ci_cursor: Option<usize>,
    ci_scroll: ScrollHandle,
    /// When this view last asked for its CI status.
    ci_checked: Option<Instant>,
    /// When grit last pushed from this view: CI is read often for a while
    /// after, as the checks start and finish.
    pushed_at: Option<Instant>,
    _ci_poll: Task<()>,
    /// The shell in this work folder, started the first time it is shown.
    terminal: Option<Entity<TerminalView>>,
    show_terminal: bool,
    _subscriptions: Vec<Subscription>,
    /// The Commits tab shows only the commits that changed one file.
    file_history: Option<FileHistory>,
    /// The search box above the commit list. Made on first draw, as it needs the window.
    search_box: Option<Entity<InputState>>,
    search: Search,
    /// Give the commit list the keys on the next draw.
    want_focus: bool,
    /// The refs the commit list was loaded from, to tell when it is out of date.
    history_signature: Option<u64>,
    _signature_task: Task<()>,
    /// Wakes the view when git changes the repo outside grit.
    _watcher: Option<GitWatcher>,
    _watch_task: Task<()>,
    /// Reads the local changes again when a file in the work folder changes,
    /// while this repo is on show.
    work_watch: Option<(Option<WorkWatcher>, Task<()>)>,
}

/// A search of the commit list. While it has a query, the list shows only
/// the commits that match, without the graph, as Fork does: the matches are
/// often far apart, so stepping through them one by one in the full list
/// would mostly scroll.
#[derive(Default)]
struct Search {
    /// Search the text that commits add or remove (`git log -S`), not their
    /// messages, authors and hashes.
    changes: bool,
    /// What the matches are for; `None` shows every commit.
    query: Option<String>,
    /// Rows of the commit list that match, in list order.
    matches: Vec<usize>,
    running: bool,
    error: Option<SharedString>,
    /// Empty the search box on the next draw, which has the window it needs.
    clear_box: bool,
    /// Dropping it stops the search, and git with it.
    _task: Option<Task<()>>,
}

/// The history of one file, shown in place of the commit list.
struct FileHistory {
    path: String,
    /// The history is of a folder, so it does not follow renames.
    folder: bool,
    /// The picked commits, for Copy; `selected` is the one shown.
    picks: Picks<ObjectId>,
    commits: Vec<FileCommit>,
    loading: bool,
    error: Option<SharedString>,
    selected: Option<usize>,
    scroll: UniformListScrollHandle,
    _load: Task<()>,
}

impl RepoView {
    pub fn new(path: PathBuf, branch: Option<String>, cx: &mut Context<Self>) -> Self {
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let panel = cx.new(|cx| CommitPanel::new(path.clone(), cx));
        let scope = prefs::commit_scope(&path, cx);
        let web_task = Self::load_web_url(path.clone(), cx);
        let (watcher, watch_task) = Self::watch(path.clone(), cx);
        let ci = ci::store(cx);
        let ci_seen = cx.observe(&ci, |_, _, cx| cx.notify());
        Self {
            ci,
            ci_open: false,
            ci_unfolded: Default::default(),
            ci_skipped_open: false,
            ci_focus: cx.focus_handle(),
            page_focus: cx.focus_handle(),
            ci_cursor: None,
            ci_scroll: ScrollHandle::new(),
            ci_checked: None,
            pushed_at: None,
            _ci_poll: Self::poll_ci(cx),
            history_signature: None,
            _signature_task: Self::read_signature(path.clone(), cx),
            _watcher: watcher,
            _watch_task: watch_task,
            work_watch: None,
            _load: Self::load(path.clone(), scope.clone(), cx),
            focus: cx.focus_handle(),
            frames: std::array::from_fn(|_| cx.focus_handle()),
            panel,
            path,
            name: name.into(),
            parent: None,
            branch: branch.map(Into::into),
            commits: Vec::new(),
            view_lanes: 1,
            dragged_graph: None,
            loading: true,
            error: None,
            selected: None,
            picks: Picks::default(),
            scope,
            scope_picker: None,
            sync_scope_picker: true,
            scope_branches: Vec::new(),
            new_scope_items: None,
            scroll: UniformListScrollHandle::new(),
            page: Page::Commits,
            page_settled: false,
            seen_branch: None,
            changes: None,
            files: None,
            refs: None,
            pending_jump: None,
            terminal: None,
            show_terminal: false,
            remote_op: None,
            busy: false,
            _remote_task: None,
            notice: None,
            _notice_timer: None,
            opening: None,
            opening_id: 0,
            _opening_timer: None,
            web_url: None,
            _web_task: web_task,
            on_show: true,
            stats: None,
            _subscriptions: vec![ci_seen],
            file_history: None,
            search_box: None,
            search: Search::default(),
            want_focus: false,
        }
    }

    /// Reads the local changes and the refs again, for example when the
    /// window comes back to the front.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Some(changes) = &self.changes {
            changes.update(cx, |c, cx| c.refresh(cx));
        }
        if let Some(files) = &self.files
            && self.page == Page::Files
        {
            files.update(cx, |f, cx| f.refresh(cx));
        }
        if let Some(refs) = &self.refs {
            refs.update(cx, |r, cx| r.refresh(cx));
        }
    }

    /// Reads everything again after git changed the repo outside grit, such
    /// as a commit in the terminal: the status and refs, and the commit list
    /// when a branch, tag or HEAD moved.
    pub fn catch_up(&mut self, cx: &mut Context<Self>) {
        self.check_ci(false, cx);
        self.sync_stats(cx);
        if self.busy {
            return; // The write running now reloads everything when it ends.
        }
        self.refresh(cx);
        let path = self.path.clone();
        let task = cx.background_spawn(async move { watch::refs_signature(&path).ok() });
        self._signature_task = cx.spawn(async move |this, cx| {
            let signature = task.await;
            let _ = this.update(cx, |this, cx| {
                if signature.is_some() && signature != this.history_signature {
                    this.reload_history(cx);
                }
            });
        });
    }

    /// Remembers which refs the commit list now loading comes from.
    fn read_signature(path: PathBuf, cx: &mut Context<Self>) -> Task<()> {
        let task = cx.background_spawn(async move { watch::refs_signature(&path).ok() });
        cx.spawn(async move |this, cx| {
            let signature = task.await;
            let _ = this.update(cx, |this, _| this.history_signature = signature);
        })
    }

    /// Watches the repo's git folder. A burst of changes, as one commit
    /// makes, is read once, a moment after it ends.
    fn watch(path: PathBuf, cx: &mut Context<Self>) -> (Option<GitWatcher>, Task<()>) {
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<()>();
        let watcher = watch::watch_git(&path, move || {
            let _ = tx.unbounded_send(());
        })
        .ok();
        let task = cx.spawn(async move |this, cx| {
            while rx.next().await.is_some() {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(300))
                        .await;
                    let mut more = false;
                    while rx.try_recv().is_ok() {
                        more = true;
                    }
                    if !more {
                        break;
                    }
                }
                if this.update(cx, |this, cx| this.catch_up(cx)).is_err() {
                    return;
                }
            }
        });
        (watcher, task)
    }

    /// Starts or stops watching the work folder. A burst of changes, as a
    /// checkout or a build makes, reads the status once, a moment after it
    /// ends, or every two seconds while it goes on.
    pub fn watch_work_folder(&mut self, on: bool, cx: &mut Context<Self>) {
        if on == self.work_watch.is_some() {
            return;
        }
        if !on {
            self.work_watch = None;
            return;
        }
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<()>();
        let watcher = watch::watch_work(&self.path, move || {
            let _ = tx.unbounded_send(());
        })
        .ok();
        let task = cx.spawn(async move |this, cx| {
            const QUIET: Duration = Duration::from_millis(400);
            const LONGEST: Duration = Duration::from_secs(2);
            while rx.next().await.is_some() {
                let start = Instant::now();
                loop {
                    cx.background_executor().timer(QUIET).await;
                    let mut more = false;
                    while rx.try_recv().is_ok() {
                        more = true;
                    }
                    if !more || start.elapsed() >= LONGEST {
                        break;
                    }
                }
                let refreshed = this.update(cx, |this, cx| {
                    // A write running now reads the status when it ends.
                    if !this.busy
                        && let Some(changes) = &this.changes
                    {
                        changes.update(cx, |c, cx| c.refresh(cx));
                    }
                });
                if refreshed.is_err() {
                    return;
                }
            }
        });
        self.work_watch = Some((watcher, task));
    }

    /// Makes this the view of submodule `name` (its path in `parent`): the
    /// header names it so and links back to `parent`.
    pub fn set_parent(&mut self, parent: PathBuf, name: String) {
        let parent_name = parent.file_name().map_or_else(
            || parent.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        self.name = name.into();
        self.parent = Some((parent, parent_name.into()));
    }

    /// The work folder's mark in the repo list: local changes and commits
    /// to push and pull, once its status is read.
    pub fn mark(&self, cx: &App) -> Option<grit_core::status::Mark> {
        let changes = self.changes.as_ref()?.read(cx);
        changes.status().map(|status| grit_core::status::Mark {
            changes: !status.is_clean(),
            ahead: status.ahead,
            behind: status.behind,
        })
    }

    /// Loads the commit list again from the start, after HEAD moved.
    fn reload_history(&mut self, cx: &mut Context<Self>) {
        self.commits.clear();
        // The matches are rows of the old list. The search runs again once
        // the new one is read.
        self.search.matches.clear();
        self.search._task = None;
        self.search.running = self.searching();
        self.selected = None;
        self.picks.clear();
        self.pending_jump = None;
        self.loading = true;
        self.error = None;
        self._signature_task = Self::read_signature(self.path.clone(), cx);
        self._load = Self::load(self.path.clone(), self.scope.clone(), cx);
        if let Some(refs) = &self.refs {
            refs.update(cx, |r, cx| r.refresh(cx));
        }
        cx.notify();
    }

    fn ensure_panels(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.changes.is_none() {
            // The diff tool took the focus, so it is open.
            self._subscriptions
                .push(cx.observe_window_activation(window, |this, window, cx| {
                    if !window.is_window_active() {
                        this.done_opening(this.opening_id, cx);
                    }
                }));
            let changes = cx.new(|cx| ChangesPanel::new(self.path.clone(), window, cx));
            self._subscriptions.push(cx.subscribe_in(
                &changes,
                window,
                |this, _, event: &ChangesEvent, window, cx| match event {
                    ChangesEvent::Committed => this.reload_history(cx),
                    ChangesEvent::FileSelected => cx.notify(),
                    ChangesEvent::ShowHistory(path) => {
                        this.show_file_history(path.clone(), false, cx)
                    }
                    ChangesEvent::Resolve(how, paths) => {
                        this.on_resolve(*how, paths.clone(), window, cx)
                    }
                    ChangesEvent::StashAll => this.open_stash_dialog(window, cx),
                    ChangesEvent::Stash { paths, shown } => {
                        this.open_stash_files_dialog(paths.clone(), shown.clone(), window, cx)
                    }
                    ChangesEvent::DiffTool(versions) => this.open_diff_tool(versions.clone(), cx),
                },
            ));
            self._subscriptions.push(cx.subscribe(
                &self.panel,
                |this, _, event: &CommitPanelEvent, cx| match event {
                    CommitPanelEvent::ShowHistory(path) => {
                        this.show_file_history(path.clone(), false, cx)
                    }
                    CommitPanelEvent::DiffTool(versions) => {
                        this.open_diff_tool(versions.clone(), cx)
                    }
                },
            ));
            // Redraw the branch, the counts and the local diff when the status
            // changes, and mark the submodules that have changes.
            self._subscriptions
                .push(cx.observe(&changes, |this, changes, cx| {
                    let status = changes.read(cx).status();
                    let submodules = status.map(|s| s.submodules.clone()).unwrap_or_default();
                    // A repo opens on its local changes when it has some, and
                    // on its history when it has none: when it is opened or
                    // opened again, and when another branch is checked out.
                    if let Some(status) = status {
                        let branch = Some(status.branch.clone());
                        if this.seen_branch.is_some() && this.seen_branch != branch {
                            this.page_settled = false;
                        }
                        this.seen_branch = branch;
                    }
                    if !this.page_settled && status.is_some() {
                        this.page_settled = true;
                        this.page = if changes.read(cx).change_count() > 0 {
                            Page::Local
                        } else {
                            Page::Commits
                        };
                    }
                    if let Some(refs) = &this.refs {
                        refs.update(cx, |r, cx| r.set_changed_submodules(submodules, cx));
                    }
                    let status = changes.read(cx).status().cloned();
                    if let (Some(files), Some(status)) = (this.files.clone(), status) {
                        files.update(cx, |f, cx| f.set_status(&status, cx));
                    }
                    cx.notify();
                }));
            self.changes = Some(changes);
        }
        if self.files.is_none() {
            let files = cx.new(|cx| FilesPanel::new(self.path.clone(), window, cx));
            self._subscriptions
                .push(
                    cx.subscribe(&files, |this, _, event: &FilesEvent, cx| match event {
                        FilesEvent::ShowHistory(path) => {
                            this.show_file_history(path.clone(), false, cx)
                        }
                        FilesEvent::ShowFolderHistory(path) => {
                            this.show_file_history(path.clone(), true, cx)
                        }
                    }),
                );
            self._subscriptions
                .push(cx.observe(&files, |_, _, cx| cx.notify()));
            if self.page == Page::Files {
                files.update(cx, |f, cx| f.activate(cx));
            }
            self.files = Some(files);
        }
        if self.search_box.is_none() {
            let search_box = cx.new(|cx| InputState::new(window, cx).placeholder(SEARCH_COMMITS));
            self._subscriptions.push(cx.subscribe(
                &search_box,
                |this, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.start_search(cx);
                    }
                },
            ));
            self.search_box = Some(search_box);
        }
        if self.refs.is_none() {
            let refs = cx.new(|cx| RefsPanel::new(self.path.clone(), window, cx));
            self._subscriptions.push(cx.subscribe_in(
                &refs,
                window,
                |this, _, event: &RefsEvent, window, cx| this.on_refs_event(event, window, cx),
            ));
            // The branch picker lists the branches the refs panel read.
            self._subscriptions
                .push(cx.observe(&refs, |this, _, cx| this.refresh_scope_items(cx)));
            refs.update(cx, |r, _| r.set_scope(self.scope.clone()));
            self.refs = Some(refs);
        }
        if self.scope_picker.is_none() {
            let (branches, items) = self.scope_items(cx);
            self.scope_branches = branches;
            let picker = cx.new(|cx| SelectState::new(items, None, window, cx).searchable(true));
            self._subscriptions.push(cx.subscribe(
                &picker,
                |this, _, event: &SelectEvent<ScopeItems>, cx| {
                    let SelectEvent::Confirm(Some(scope)) = event else {
                        return;
                    };
                    this.set_scope(scope.clone(), cx);
                },
            ));
            self.scope_picker = Some(picker);
            self.sync_scope_picker = true;
        }
    }

    /// The branch picker's rows: every branch, the current one, then the
    /// local and remote branches the refs panel read.
    fn scope_items(&self, cx: &App) -> (Vec<Scope>, ScopeItems) {
        let refs = self.refs.as_ref().and_then(|r| r.read(cx).refs());
        let local: Vec<ScopeItem> = refs
            .map(|refs| {
                refs.branches
                    .iter()
                    .map(|b| ScopeItem::new(b.name.clone(), Scope::branch(&b.name, false)))
                    .collect()
            })
            .unwrap_or_default();
        let remote: Vec<ScopeItem> = refs
            .map(|refs| {
                refs.remotes
                    .iter()
                    .flat_map(|r| {
                        r.branches.iter().map(move |b| {
                            let name = format!("{}/{}", r.name, b.name);
                            ScopeItem::new(name.clone(), Scope::branch(&name, true))
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let branches = local
            .iter()
            .chain(&remote)
            .map(|item| item.value.clone())
            .collect();
        let mut groups = vec![SelectGroup::new("Show").items([
            ScopeItem::new(ALL_BRANCHES, Scope::All),
            ScopeItem::new(CURRENT_BRANCH, Scope::Head),
        ])];
        if !local.is_empty() {
            groups.push(SelectGroup::new("Branches").items(local));
        }
        if !remote.is_empty() {
            groups.push(SelectGroup::new("Remote branches").items(remote));
        }
        (branches, SearchableVec::new(groups))
    }

    /// Puts the branches the refs panel read in the picker, when they changed.
    fn refresh_scope_items(&mut self, cx: &mut Context<Self>) {
        if self.scope_picker.is_none() {
            return;
        }
        let (branches, items) = self.scope_items(cx);
        if branches == self.scope_branches {
            return;
        }
        self.scope_branches = branches;
        self.new_scope_items = Some(items);
        cx.notify();
    }

    /// Shows only the commits `scope` reaches, and remembers it for this
    /// work folder.
    fn set_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        if scope == self.scope {
            return;
        }
        self.keep_scope(scope, cx);
        self.reload_history(cx);
    }

    /// Ctrl+Shift+B: every branch, or only the current one.
    pub fn toggle_scope(&mut self, cx: &mut Context<Self>) {
        let next = if self.scope == Scope::All {
            Scope::Head
        } else {
            Scope::All
        };
        self.set_scope(next, cx);
    }

    /// Takes `scope` as the one shown, without reading the history again.
    fn keep_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        let path = self.path.clone();
        let _ = prefs::update(cx, |s| s.set_commit_scope(&path, scope.clone()));
        if let Some(refs) = &self.refs {
            refs.update(cx, |r, _| r.set_scope(scope.clone()));
        }
        self.scope = scope;
        self.sync_scope_picker = true;
        cx.notify();
    }

    /// The checked-out branch was clicked in the refs. With local changes
    /// they stay in view, as they are that branch's next commit; its commit
    /// is picked in the list for when Commits opens. Without, as [`Self::jump`].
    fn jump_to_head(&mut self, id: ObjectId, cx: &mut Context<Self>) {
        let changed = self
            .changes
            .as_ref()
            .is_some_and(|c| c.read(cx).change_count() > 0);
        if !changed {
            self.jump(id, cx);
            return;
        }
        self.page = Page::Local;
        self.page_settled = true;
        self.file_history = None;
        self.pending_jump = None;
        // Still loading: the list picks the checked-out commit itself when it
        // comes, without changing the tab.
        if let Some(ix) = self.commits.iter().position(|row| row.id == id) {
            self.select_row(ix, cx);
            self.reveal(ix, ScrollStrategy::Center);
        }
        cx.notify();
    }

    /// Shows commit `id`: selects its row when it is in the list, else shows
    /// it in the pane alone (a stash is not on any branch).
    fn jump(&mut self, id: ObjectId, cx: &mut Context<Self>) {
        self.file_history = None;
        self.page = Page::Commits;
        self.page_settled = true;
        if let Some(ix) = self.commits.iter().position(|row| row.id == id) {
            // A commit the search did not find: show it among all the others.
            if self.searching() && self.shown_position(ix).is_none() {
                self.end_search(cx);
                self.search.clear_box = true;
            }
            self.pending_jump = None;
            self.select(ix, cx);
            self.reveal(ix, ScrollStrategy::Center);
            return;
        }
        self.selected = None;
        self.picks.clear();
        self.pending_jump = self.loading.then_some(id);
        self.panel.update(cx, |panel, cx| panel.show(id, cx));
        cx.notify();
    }

    /// Asks before the Push button sends the checked-out branch, saying what
    /// goes where.
    fn ask_push(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let status = self
            .changes
            .as_ref()
            .and_then(|c| c.read(cx).status().cloned());
        let Some(branch) = status.as_ref().and_then(|s| s.branch.clone()) else {
            // Detached HEAD: git says why it cannot push.
            self.run_remote(RemoteOp::Push, cx);
            return;
        };
        let (title, body) = match status.as_ref().and_then(|s| s.upstream.clone()) {
            Some(upstream) => {
                let ahead = status.as_ref().map_or(0, |s| s.ahead);
                let body = match ahead {
                    0 => format!("{upstream} already has every commit on {branch}."),
                    1 => format!("Sends 1 commit on {branch} to {upstream}."),
                    n => format!("Sends {n} commits on {branch} to {upstream}."),
                };
                (format!("Push {branch} to {upstream}?"), body)
            }
            None => (
                format!("Push {branch}?"),
                format!(
                    "{branch} has no upstream yet. Sends it to the repo's remote under the same name, and tracks it there from now on."
                ),
            ),
        };
        let view = cx.entity().downgrade();
        confirm(
            Question {
                title: title.into(),
                body: body.into(),
                ok: "Push".into(),
                danger: false,
            },
            window,
            cx,
            move |_, cx| {
                let _ = view.update(cx, |this, cx| this.run_remote(RemoteOp::Push, cx));
            },
        );
    }

    /// Runs a fetch, pull or push in the background.
    fn run_remote(&mut self, op: RemoteOp, cx: &mut Context<Self>) {
        self.run_git(Some(op), op.done().into(), cx, move |path| match op {
            RemoteOp::Fetch => remote::fetch(path),
            RemoteOp::Pull => remote::pull(path),
            RemoteOp::Rebase => remote::pull_rebase(path),
            RemoteOp::Push => remote::push(path),
        });
    }

    /// Runs a git write in the background, one at a time. Then reloads the
    /// history (branches moved), the refs and the status, and shows `done`
    /// or git's error under the header.
    fn run_git(
        &mut self,
        op: Option<RemoteOp>,
        done: SharedString,
        cx: &mut Context<Self>,
        action: impl FnOnce(&Path) -> anyhow::Result<()> + Send + 'static,
    ) {
        self.run_git_then(op, done, cx, action, |_, _| {});
    }

    /// [`Self::run_git`], then `then` once git is done, whether it worked or not.
    fn run_git_then(
        &mut self,
        op: Option<RemoteOp>,
        done: SharedString,
        cx: &mut Context<Self>,
        action: impl FnOnce(&Path) -> anyhow::Result<()> + Send + 'static,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.remote_op = op;
        self.notice = None;
        let path = self.path.clone();
        let task = cx.background_spawn(async move { action(&path).map_err(|e| format!("{e:#}")) });
        self._remote_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.remote_op = None;
                let worked = result.is_ok();
                this.notice = Some(match result {
                    Ok(()) => (done, false),
                    Err(err) => (err.into(), true),
                });
                this._notice_timer = worked.then(|| {
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(NOTICE_TIME).await;
                        let _ = this.update(cx, |this, cx| {
                            this.notice = None;
                            cx.notify();
                        });
                    })
                });
                this.reload_history(cx);
                this.refresh(cx);
                this._web_task = Self::load_web_url(this.path.clone(), cx);
                if worked && op == Some(RemoteOp::Push) {
                    this.pushed_at = Some(Instant::now());
                }
                this.check_ci(true, cx);
                this.sync_stats(cx);
                then(this, cx);
            });
        }));
        cx.notify();
    }

    /// The checked-out branch, from the last `git status`.
    fn head_branch(&self, cx: &App) -> Option<String> {
        self.changes
            .as_ref()
            .and_then(|c| c.read(cx).status()?.branch.clone())
    }

    /// A request from the refs tree. Changes are asked about first.
    fn on_refs_event(&mut self, event: &RefsEvent, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        match event {
            RefsEvent::Show(id) => self.jump(*id, cx),
            RefsEvent::ShowHead(id) => self.jump_to_head(*id, cx),
            RefsEvent::OpenSubmodule(name) => {
                cx.emit(RepoViewEvent::Open(submodule::folder_of(&self.path, name)));
            }
            RefsEvent::ShowSubmodule(name, show) => {
                let folder = submodule::folder_of(&self.path, name);
                cx.emit(RepoViewEvent::ShowSubmodule(folder, *show));
            }
            RefsEvent::ShowOnly(scope) => {
                self.set_scope(scope.clone(), cx);
                self.show_page(Page::Commits, window, cx);
            }
            RefsEvent::NewWorktree(branch) => {
                let main = match grit_core::scan::classify(&self.path) {
                    Some(grit_core::scan::RepoKind::LinkedWorktree { main }) => main,
                    _ => self.path.clone(),
                };
                crate::worktree_form::new_worktree(
                    main,
                    self.path.clone(),
                    Some(branch.clone()),
                    window,
                    cx,
                    move |result, cx| {
                        let _ =
                            view.update(cx, |_, cx| cx.emit(RepoViewEvent::WorktreeAdded(result)));
                    },
                );
            }
            RefsEvent::NewBranch(start) => {
                let from = if start == "HEAD" {
                    self.head_branch(cx)
                        .unwrap_or_else(|| "the checked-out commit".into())
                } else {
                    start.clone()
                };
                self.open_branch_dialog(start.clone(), from, window, cx);
            }
            RefsEvent::RenameBranch(old) => {
                let old = old.clone();
                let form = Form {
                    title: format!("Rename {old}").into(),
                    note: None,
                    fields: vec![("New name".into(), old.clone())],
                    check: None,
                    ok: "Rename".into(),
                };
                open_form(form, window, cx, move |values, _, cx| {
                    let new = values.into_iter().next().unwrap_or_default();
                    if new.is_empty() || new == old {
                        return false;
                    }
                    let old = old.clone();
                    let done = format!("Renamed {old} to {new}");
                    let _ = view.update(cx, |this, cx| {
                        this.run_git(None, done.into(), cx, move |path| {
                            branch::rename_branch(path, &old, &new)
                        })
                    });
                    true
                });
            }
            RefsEvent::DeleteBranch(name) => self.ask_delete_branch(name.clone(), window, cx),
            RefsEvent::PushBranch { remote, name } => {
                let (remote, name) = (remote.clone(), name.clone());
                confirm(
                    Question {
                        title: format!("Push {name} to {remote}?").into(),
                        body: format!(
                            "Sends {name} to {remote}/{name}, making that branch if it is new, and tracks it from now on."
                        )
                        .into(),
                        ok: "Push".into(),
                        danger: false,
                    },
                    window,
                    cx,
                    move |_, cx| {
                        let (remote, name) = (remote.clone(), name.clone());
                        let done = format!("Pushed {name} to {remote}");
                        let _ = view.update(cx, |this, cx| {
                            this.run_git(Some(RemoteOp::Push), done.into(), cx, move |path| {
                                branch::push_branch(path, &remote, &name)
                            })
                        });
                    },
                );
            }
            RefsEvent::DeleteRemoteBranch { remote, name } => {
                let (remote, name) = (remote.clone(), name.clone());
                confirm(
                    Question {
                        title: format!("Delete {remote}/{name}?").into(),
                        body: format!(
                            "Deletes the branch {name} on {remote}, for everyone who fetches from it. A local branch of the same name stays."
                        )
                        .into(),
                        ok: "Delete".into(),
                        danger: true,
                    },
                    window,
                    cx,
                    move |_, cx| {
                        let (remote, name) = (remote.clone(), name.clone());
                        let done = format!("Deleted {remote}/{name}");
                        let _ = view.update(cx, |this, cx| {
                            this.run_git(None, done.into(), cx, move |path| {
                                branch::delete_remote_branch(path, &remote, &name)
                            })
                        });
                    },
                );
            }
            RefsEvent::AddSubmodule => {
                let form = Form {
                    title: "Add submodule".into(),
                    note: Some(
                        "Clones a repo into a folder of this one and records it as a submodule. Commit to finish."
                            .into(),
                    ),
                    fields: vec![
                        (
                            "URL, such as https://github.com/owner/repo.git".into(),
                            String::new(),
                        ),
                        (
                            "Folder in this repo (optional), such as libs/repo".into(),
                            String::new(),
                        ),
                    ],
                    check: None,
                    ok: "Add".into(),
                };
                open_form(form, window, cx, move |values, _, cx| {
                    let [url, folder] = <[String; 2]>::try_from(values).unwrap_or_default();
                    let folder = if folder.is_empty() {
                        submodule::folder_from_url(&url)
                    } else {
                        folder
                    };
                    if url.is_empty() || folder.is_empty() {
                        return false;
                    }
                    let done = format!("Added submodule {folder}");
                    let _ = view.update(cx, |this, cx| {
                        this.run_submodule_git(done, cx, move |path| {
                            submodule::add(path, &url, &folder)
                        })
                    });
                    true
                });
            }
            RefsEvent::AddRemote { name } => {
                let form = Form {
                    title: "Add remote".into(),
                    note: Some("Adds the remote and fetches its branches.".into()),
                    fields: vec![
                        ("Name, such as origin or upstream".into(), name.clone()),
                        (
                            "URL, such as https://github.com/owner/repo.git".into(),
                            String::new(),
                        ),
                    ],
                    check: None,
                    ok: "Add".into(),
                };
                open_form(form, window, cx, move |values, _, cx| {
                    let [name, url] = <[String; 2]>::try_from(values).unwrap_or_default();
                    if name.is_empty() || url.is_empty() {
                        return false;
                    }
                    let done = format!("Added {name} and fetched it");
                    let _ = view.update(cx, |this, cx| {
                        this.run_git(Some(RemoteOp::Fetch), done.into(), cx, move |path| {
                            remote::add_remote(path, &name, &url)
                        })
                    });
                    true
                });
            }
            RefsEvent::CleanUpRemote(name) => self.open_cleanup(Some(name.clone()), window, cx),
            RefsEvent::FetchRemote(name) => {
                let name = name.clone();
                let done = format!("Fetched {name}");
                self.run_git(Some(RemoteOp::Fetch), done.into(), cx, move |path| {
                    remote::fetch_remote(path, &name)
                });
            }
            RefsEvent::EditRemote { name, url } => {
                let (old, old_url) = (name.clone(), url.clone());
                let form = Form {
                    title: format!("Edit {old}").into(),
                    note: Some(
                        "Renaming a remote renames its branches and the upstreams that use it."
                            .into(),
                    ),
                    fields: vec![
                        ("Name".into(), old.clone()),
                        ("URL".into(), old_url.clone()),
                    ],
                    check: None,
                    ok: "Save".into(),
                };
                open_form(form, window, cx, move |values, _, cx| {
                    let [new, url] = <[String; 2]>::try_from(values).unwrap_or_default();
                    if new.is_empty() || url.is_empty() {
                        return false;
                    }
                    if new == old && url == old_url {
                        return true;
                    }
                    let old = old.clone();
                    let done = if new == old {
                        format!("Changed the URL of {new}")
                    } else {
                        format!("Renamed {old} to {new}")
                    };
                    let _ = view.update(cx, |this, cx| {
                        this.run_git(None, done.into(), cx, move |path| {
                            remote::edit_remote(path, &old, &new, &url)
                        })
                    });
                    true
                });
            }
            RefsEvent::RemoveRemote(name) => {
                let name = name.clone();
                confirm(
                    Question {
                        title: format!("Remove remote {name}?").into(),
                        body: format!(
                            "Forgets {name} in this repo: its URL, its remote branches here, and the upstreams of local branches that track it. Nothing on the server changes, and you can add it again."
                        )
                        .into(),
                        ok: "Remove".into(),
                        danger: true,
                    },
                    window,
                    cx,
                    move |_, cx| {
                        let name = name.clone();
                        let done = format!("Removed remote {name}");
                        let _ = view.update(cx, |this, cx| {
                            this.run_git(None, done.into(), cx, move |path| {
                                remote::remove_remote(path, &name)
                            })
                        });
                    },
                );
            }
            RefsEvent::UpdateSubmodule(name) => {
                let name = name.clone();
                let done = match &name {
                    Some(name) => format!("Updated {name}"),
                    None => "Updated the submodules".into(),
                };
                self.run_submodule_git(done, cx, move |path| {
                    submodule::update(path, name.as_deref())
                });
            }
            RefsEvent::SyncSubmodule(name) => {
                let name = name.clone();
                let done = match &name {
                    Some(name) => format!("Synced the URL of {name}"),
                    None => "Synced the submodule URLs".into(),
                };
                self.run_git(None, done.into(), cx, move |path| {
                    submodule::sync(path, name.as_deref())
                });
            }
            RefsEvent::RemoveSubmodule(name) => {
                let name = name.clone();
                confirm(
                    Question {
                        title: format!("Remove submodule {name}?").into(),
                        body: format!(
                            "Deletes {name}, its clone in .git/modules and its entry in .gitmodules, and stages the removal for you to commit. Uncommitted changes and unpushed commits in it are lost."
                        )
                        .into(),
                        ok: "Remove".into(),
                        danger: true,
                    },
                    window,
                    cx,
                    move |_, cx| {
                        let name = name.clone();
                        let done = format!("Removed submodule {name}");
                        let _ = view.update(cx, |this, cx| {
                            this.run_submodule_git(done, cx, move |path| {
                                submodule::remove(path, &name)
                            })
                        });
                    },
                );
            }
            // A branch checked out in another work folder: open that folder,
            // as git will not check it out here too.
            RefsEvent::Checkout {
                remote: None,
                branch,
            } => {
                let (path, name) = (self.path.clone(), branch.clone());
                let task =
                    cx.background_spawn(async move { repo::worktree_with_branch(&path, &name) });
                let branch = branch.clone();
                cx.spawn_in(window, async move |this, cx| {
                    let found = task.await.ok().flatten();
                    let _ = this.update_in(cx, |this, window, cx| match found {
                        Some(folder) => cx.emit(RepoViewEvent::Open(folder)),
                        None => this.confirm_checkout(None, branch, window, cx),
                    });
                })
                .detach();
            }
            RefsEvent::Checkout { remote, branch } => {
                self.confirm_checkout(remote.clone(), branch.clone(), window, cx)
            }
            RefsEvent::Merge(name) => {
                let head = self
                    .head_branch(cx)
                    .unwrap_or_else(|| "the checked-out commit".into());
                let name = name.clone();
                confirm(
                    Question {
                        title: format!("Merge {name} into {head}?").into(),
                        body: format!(
                            "Runs git merge {name}. If the branches conflict, git stops and the conflicted files show in the local changes for you to resolve and commit."
                        )
                        .into(),
                        ok: "Merge".into(),
                        danger: false,
                    },
                    window,
                    cx,
                    move |_, cx| {
                        let name = name.clone();
                        let done = format!("Merged {name}");
                        let _ = view.update(cx, |this, cx| {
                            this.run_git(None, done.into(), cx, move |path| {
                                branch::merge(path, &name)
                            })
                        });
                    },
                );
            }
            RefsEvent::PushTag(name) => {
                let name = name.clone();
                confirm(
                    Question {
                        title: format!("Push tag {name}?").into(),
                        body: format!(
                            "Sends the tag {name} to the remote, for everyone who fetches from it."
                        )
                        .into(),
                        ok: "Push".into(),
                        danger: false,
                    },
                    window,
                    cx,
                    move |_, cx| {
                        let name = name.clone();
                        let _ = view.update(cx, |this, cx| {
                            this.run_git(
                                None,
                                format!("Pushed tag {name}").into(),
                                cx,
                                move |path| branch::push_tag(path, &name),
                            )
                        });
                    },
                );
            }
            RefsEvent::DeleteTag { name, on_remote } => {
                let on_remote = *on_remote;
                let (title, body) = if on_remote {
                    (
                        format!("Delete {name} from the remote?"),
                        format!(
                            "Deletes the tag {name} on the remote, for everyone who fetches from it. The tag in this repo stays."
                        ),
                    )
                } else {
                    (
                        format!("Delete tag {name}?"),
                        format!(
                            "Deletes the tag {name} in this repo. A copy on a remote stays there."
                        ),
                    )
                };
                let name = name.clone();
                confirm(
                    Question {
                        title: title.into(),
                        body: body.into(),
                        ok: "Delete".into(),
                        danger: true,
                    },
                    window,
                    cx,
                    move |_, cx| {
                        let name = name.clone();
                        let done = format!("Deleted tag {name}");
                        let _ = view.update(cx, |this, cx| {
                            this.run_git(None, done.into(), cx, move |path| {
                                if on_remote {
                                    branch::delete_remote_tag(path, &name)
                                } else {
                                    branch::delete_tag(path, &name)
                                }
                            })
                        });
                    },
                );
            }
            RefsEvent::NewStash => self.open_stash_dialog(window, cx),
            RefsEvent::ApplyStash { index, target, pop } => {
                let (index, target, pop) = (*index, *target, *pop);
                let done = if pop { "Popped" } else { "Applied" };
                let done = format!("{done} stash@{{{index}}}");
                self.run_git(None, done.into(), cx, move |path| {
                    if pop {
                        stash::stash_pop(path, index, target)
                    } else {
                        stash::stash_apply(path, index, target)
                    }
                });
            }
            RefsEvent::DropStash {
                index,
                target,
                message,
            } => {
                let (index, target) = (*index, *target);
                confirm(
                    Question {
                        title: format!("Drop stash@{{{index}}}?").into(),
                        body: format!(
                            "Deletes the stash \"{message}\" and the changes in it. This cannot be undone in Grit."
                        )
                        .into(),
                        ok: "Drop".into(),
                        danger: true,
                    },
                    window,
                    cx,
                    move |_, cx| {
                        let done = format!("Dropped stash@{{{index}}}");
                        let _ = view.update(cx, |this, cx| {
                            this.run_git(None, done.into(), cx, move |path| {
                                stash::stash_drop(path, index, target)
                            })
                        });
                    },
                );
            }
            RefsEvent::StashBranch { index, target } => {
                let (index, target) = (*index, *target);
                let form = Form {
                    title: format!("New branch from stash@{{{index}}}").into(),
                    note: Some(
                        "Starts at the commit the stash was made on, checks the branch out and applies the stash there, then drops it."
                            .into(),
                    ),
                    fields: vec![("Branch name, such as feature/login".into(), String::new())],
                    check: None,
                    ok: "Create branch".into(),
                };
                open_form(form, window, cx, move |values, _, cx| {
                    let name = values.into_iter().next().unwrap_or_default();
                    if name.is_empty() {
                        return false;
                    }
                    let done = format!("Created branch {name} from stash@{{{index}}}");
                    let _ = view.update(cx, |this, cx| {
                        this.run_git(None, done.into(), cx, move |path| {
                            stash::stash_branch(path, &name, index, target)
                        })
                    });
                    true
                });
            }
        }
    }

    /// Whether there are local changes to stash, and whether all of them are
    /// untracked files. Unknown until the first `git status` comes back.
    fn stashable(&self, cx: &App) -> (bool, bool) {
        let Some(status) = self.changes.as_ref().and_then(|c| c.read(cx).status()) else {
            return (false, false);
        };
        let untracked =
            |e: &grit_core::status::StatusEntry| e.state == grit_core::status::FileState::Untracked;
        let any = !status.staged.is_empty() || !status.unstaged.is_empty();
        let only_untracked =
            any && status.staged.is_empty() && status.unstaged.iter().all(untracked);
        (any, only_untracked)
    }

    /// Asks for a stash message and whether to take untracked files, then
    /// stashes the local changes.
    fn open_stash_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (any, only_untracked) = self.stashable(cx);
        if !any {
            self.notice = Some(("There are no local changes to stash".into(), true));
            cx.notify();
            return;
        }
        let view = cx.entity().downgrade();
        let form = Form {
            title: "Stash changes".into(),
            note: Some(
                "Puts the local changes away and leaves the work folder as the last commit.".into(),
            ),
            fields: vec![("Message (optional)".into(), String::new())],
            check: Some(("Include untracked files".into(), only_untracked)),
            ok: "Stash".into(),
        };
        open_form(form, window, cx, move |values, untracked, cx| {
            let message = values.into_iter().next().unwrap_or_default();
            let _ = view.update(cx, |this, cx| {
                this.run_git(None, "Stashed the local changes".into(), cx, move |path| {
                    stash::stash_push(path, &message, untracked)
                })
            });
            true
        });
    }

    /// Opens Clean up merged branches, on `remote` or else the remote of the
    /// checked-out branch, and deletes what the user picks there.
    fn open_cleanup(
        &mut self,
        remote: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(refs) = self.refs.as_ref().and_then(|r| r.read(cx).refs().cloned()) else {
            return;
        };
        if refs.remotes.is_empty() {
            return;
        }
        let view = cx.entity().downgrade();
        cleanup_dialog::open_cleanup(
            self.path.clone(),
            &refs,
            remote,
            window,
            cx,
            move |remote, names, locals, finished, cx| {
                let done = match (names.len(), locals.len()) {
                    (0, 1) => format!("Deleted {}", locals[0]),
                    (0, l) => format!("Deleted {l} local branches"),
                    (1, 0) => format!("Deleted {} from {remote}", names[0]),
                    (n, 0) => format!("Deleted {n} branches from {remote}"),
                    (n, l) => format!(
                        "Deleted {n} branch{} from {remote} and {l} here",
                        if n == 1 { "" } else { "es" }
                    ),
                };
                view.update(cx, |this, cx| {
                    if this.busy {
                        return false;
                    }
                    this.run_git_then(
                        None,
                        done.into(),
                        cx,
                        move |path| cleanup::delete(path, &remote, &names, &locals),
                        move |this, cx| {
                            let error = this
                                .notice
                                .as_ref()
                                .filter(|(_, is_error)| *is_error)
                                .map(|(text, _)| text.to_string());
                            finished(error, cx);
                        },
                    );
                    true
                })
                .unwrap_or(false)
            },
        );
    }

    /// Asks, then checks out a local branch, or a remote one (`remote` is
    /// its remote) as a local branch that tracks it.
    fn confirm_checkout(
        &mut self,
        remote: Option<String>,
        branch: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.entity().downgrade();
        let (title, body) = match &remote {
            None => (
                format!("Check out {branch}?"),
                format!(
                    "Switches this work folder to {branch}. Git stops if uncommitted changes would be overwritten."
                ),
            ),
            Some(remote) => (
                format!("Check out {remote}/{branch}?"),
                format!(
                    "Switches this work folder to the local branch {branch}, made to track {remote}/{branch} if there is none yet. Git stops if uncommitted changes would be overwritten."
                ),
            ),
        };
        confirm(
            Question {
                title: title.into(),
                body: body.into(),
                ok: "Check out".into(),
                danger: false,
            },
            window,
            cx,
            move |_, cx| {
                let (remote, name) = (remote.clone(), branch.clone());
                let done = format!("Checked out {name}");
                let _ = view.update(cx, |this, cx| {
                    this.run_git(None, done.into(), cx, move |path| match &remote {
                        Some(remote) => branch::checkout_remote(path, remote, &name).map(drop),
                        None => branch::checkout(path, &name),
                    })
                });
            },
        );
    }

    /// Asks for a stash message, then stashes only `paths`, which the user
    /// sees as `shown`. The other local changes stay.
    fn open_stash_files_dialog(
        &mut self,
        paths: Vec<String>,
        shown: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.entity().downgrade();
        let form = Form {
            title: format!("Stash {shown}").into(),
            note: Some(
                "Puts these changes away, staged and not, and leaves the other local changes as they are."
                    .into(),
            ),
            fields: vec![("Message (optional)".into(), String::new())],
            check: None,
            ok: "Stash".into(),
        };
        open_form(form, window, cx, move |values, _, cx| {
            let message = values.into_iter().next().unwrap_or_default();
            let paths = paths.clone();
            let done = format!("Stashed {shown}");
            let _ = view.update(cx, |this, cx| {
                this.run_git(None, done.into(), cx, move |path| {
                    stash::stash_push_paths(path, &message, &paths)
                })
            });
            true
        });
    }

    /// Asks for a tag name and an optional message, then tags commit `id`.
    fn open_tag_dialog(
        &mut self,
        id: ObjectId,
        short: SharedString,
        summary: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = id.to_string();
        let view = cx.entity().downgrade();
        let form = Form {
            title: format!("Tag commit {short}").into(),
            note: Some(summary),
            fields: vec![
                ("Tag name, such as v1.2.0".into(), String::new()),
                (
                    "Message (optional; makes an annotated tag)".into(),
                    String::new(),
                ),
            ],
            check: None,
            ok: "Create tag".into(),
        };
        open_form(form, window, cx, move |values, _, cx| {
            let [tag, text] = <[String; 2]>::try_from(values).unwrap_or_default();
            if tag.is_empty() {
                return false;
            }
            let target = target.clone();
            let done = format!("Tagged {short} as {tag}");
            let _ = view.update(cx, |this, cx| {
                this.run_git(None, done.into(), cx, move |path| {
                    branch::create_tag(path, &tag, &target, &text)
                })
            });
            true
        });
    }

    /// Runs `action` from the right-click menu of a commit. Checking out and
    /// resetting ask first; cherry-pick and revert make a new commit, so they
    /// just run, and a conflict shows git's message.
    fn commit_action(
        &mut self,
        info: &CommitMenu,
        action: CommitAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (target, short) = (info.id.to_string(), info.short.clone());
        let merge = info.merge;
        let head = self
            .head_branch(cx)
            .unwrap_or_else(|| "the detached HEAD".into());
        let view = cx.entity().downgrade();
        match action {
            CommitAction::Copy(what) => self.copy_ids(info.picked.clone(), what, cx),
            CommitAction::CherryPick => {
                let done = format!("Cherry-picked {short} onto {head}");
                self.run_git(None, done.into(), cx, move |path| {
                    branch::cherry_pick(path, &target)
                });
            }
            CommitAction::Revert => {
                let done = if merge {
                    format!("Reverted merge {short} against its first parent")
                } else {
                    format!("Reverted {short}")
                };
                self.run_git(None, done.into(), cx, move |path| {
                    branch::revert(path, &target)
                });
            }
            CommitAction::CheckOut => {
                let question = Question {
                    title: format!("Check out commit {short}?").into(),
                    body: "This checks out the commit itself, not a branch, so HEAD becomes \
                        detached. Commits made there belong to no branch and are easy to lose: \
                        make a branch to keep them. Check out a branch to go back."
                        .into(),
                    ok: "Check out".into(),
                    danger: false,
                };
                confirm(question, window, cx, move |_, cx| {
                    let target = target.clone();
                    let done = format!("Checked out {short}; HEAD is detached");
                    let _ = view.update(cx, |this, cx| {
                        this.run_git(None, done.into(), cx, move |path| {
                            branch::checkout_detached(path, &target)
                        })
                    });
                });
            }
            CommitAction::Reset(mode) => {
                let changed = self
                    .changes
                    .as_ref()
                    .and_then(|c| c.read(cx).status())
                    .map(|s| {
                        let mut paths: Vec<&str> = (s.staged.iter().chain(&s.unstaged))
                            .map(|e| e.path.as_str())
                            .collect();
                        paths.sort_unstable();
                        paths.dedup();
                        paths.len()
                    })
                    .unwrap_or(0);
                let path = self.path.clone();
                let check = target.clone();
                let task = cx.background_spawn(async move { branch::commits_after(&path, &check) });
                cx.spawn_in(window, async move |this, cx| {
                    let after = task.await.unwrap_or(0);
                    let _ = this.update_in(cx, |_, window, cx| {
                        let question = reset_question(mode, &head, &short, after, changed);
                        confirm(question, window, cx, move |_, cx| {
                            let target = target.clone();
                            let done = format!("Reset {head} to {short} ({})", mode.name());
                            let _ = view.update(cx, |this, cx| {
                                this.run_git(None, done.into(), cx, move |path| {
                                    branch::reset(path, &target, mode)
                                })
                            });
                        });
                    });
                })
                .detach();
            }
        }
    }

    /// Asks for a branch name, then makes the branch at `start` (a branch or
    /// commit, shown as `from`), and checks it out if the box is ticked.
    fn open_branch_dialog(
        &mut self,
        start: String,
        from: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.entity().downgrade();
        let form = Form {
            title: "New branch".into(),
            note: Some(format!("Starts at {from}").into()),
            fields: vec![("Branch name, such as feature/login".into(), String::new())],
            check: Some(("Check out the new branch".into(), true)),
            ok: "Create branch".into(),
        };
        open_form(form, window, cx, move |values, checkout, cx| {
            let name = values.into_iter().next().unwrap_or_default();
            if name.is_empty() {
                return false;
            }
            let start = start.clone();
            let done = format!("Created branch {name}");
            let _ = view.update(cx, |this, cx| {
                this.run_git(None, done.into(), cx, move |path| {
                    branch::create_branch(path, &name, &start, checkout)
                })
            });
            true
        });
    }

    /// Asks whether to delete local branch `name`, saying whether commits
    /// would be lost. Whether they would is read off the UI thread first.
    fn ask_delete_branch(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.path.clone();
        let check = name.clone();
        let task = cx.background_spawn(async move { branch::is_merged(&path, &check) });
        cx.spawn_in(window, async move |this, cx| {
            let merged = task.await.unwrap_or(false);
            let _ = this.update_in(cx, |this, window, cx| {
                let head = this
                    .head_branch(cx)
                    .unwrap_or_else(|| "the checked-out commit".into());
                let view = cx.entity().downgrade();
                let question = if merged {
                    Question {
                        title: format!("Delete branch {name}?").into(),
                        body: format!(
                            "Deletes the local branch {name}. Its commits are on {head} or on its upstream, so none are lost."
                        )
                        .into(),
                        ok: "Delete".into(),
                        danger: true,
                    }
                } else {
                    Question {
                        title: format!("Delete branch {name}? It is not merged").into(),
                        body: format!(
                            "{name} has commits that are not on {head} or on its upstream. Deleting it loses them, unless another branch or tag has them."
                        )
                        .into(),
                        ok: "Delete anyway".into(),
                        danger: true,
                    }
                };
                confirm(question, window, cx, move |_, cx| {
                    let name = name.clone();
                    let done = format!("Deleted branch {name}");
                    let _ = view.update(cx, |this, cx| {
                        this.run_git(None, done.into(), cx, move |path| {
                            branch::delete_branch(path, &name)
                        })
                    });
                });
            });
        })
        .detach();
    }

    /// Runs a submodule change, then has the repo list read the submodules again.
    fn run_submodule_git(
        &mut self,
        done: String,
        cx: &mut Context<Self>,
        action: impl FnOnce(&Path) -> anyhow::Result<()> + Send + 'static,
    ) {
        self.run_git_then(None, done.into(), cx, action, |_, cx| {
            cx.emit(RepoViewEvent::SubmodulesChanged)
        });
    }

    /// Finds the remote's web page in the background, for the website button.
    fn load_web_url(path: PathBuf, cx: &mut Context<Self>) -> Task<()> {
        let task = cx.background_spawn(async move { remote::web_url(&path) });
        cx.spawn(async move |this, cx| {
            let url = task.await;
            let _ = this.update(cx, |this, cx| {
                this.web_url = url;
                cx.notify();
            });
        })
    }

    /// Fetch, pull, rebase and push, with the commits to pull and push in
    /// badges on their buttons, then the folder and the remote's website.
    fn render_actions(&self, ahead: usize, behind: usize, cx: &mut Context<Self>) -> Div {
        let ci_button = self.render_ci(cx);
        let busy = self.busy;
        let has_remotes = self
            .refs
            .as_ref()
            .and_then(|r| r.read(cx).refs())
            .is_some_and(|refs| !refs.remotes.is_empty());
        let (badge_bg, badge_fg) = {
            let theme = cx.theme();
            (theme.primary, theme.primary_foreground)
        };
        let badge = move |n: usize| {
            (n > 0).then(|| {
                div()
                    .px_1p5()
                    .rounded_full()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .bg(badge_bg)
                    .text_color(badge_fg)
                    .child(n.to_string())
            })
        };
        let op_button = |id: &'static str,
                         label: &'static str,
                         icon: &'static str,
                         tooltip: &'static str,
                         keys: &'static str,
                         count: usize,
                         op: RemoteOp| {
            Button::new(id)
                .label(label)
                .icon(Icon::empty().path(icon))
                .ghost()
                .tooltip(shortcuts::tip(tooltip, keys))
                .children(badge(count))
                .loading(self.remote_op == Some(op))
                .disabled(busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.remote(op, window, cx);
                }))
        };
        let folder_tip = if cfg!(target_os = "macos") {
            "Show in Finder"
        } else {
            "Show in Explorer"
        };
        h_flex()
            .gap_1()
            .children(ci_button)
            .child(op_button(
                "fetch",
                "Fetch",
                "icons/refresh-cw.svg",
                "git fetch --all",
                "Ctrl+Shift+F",
                0,
                RemoteOp::Fetch,
            ))
            .child(op_button(
                "pull",
                "Pull",
                "icons/arrow-down-to-line.svg",
                "git pull",
                "Ctrl+Shift+L",
                behind,
                RemoteOp::Pull,
            ))
            .child(op_button(
                "rebase",
                "Rebase",
                "icons/git-pull-request-arrow.svg",
                "git pull --rebase --autostash",
                "Ctrl+Shift+R",
                0,
                RemoteOp::Rebase,
            ))
            .child(op_button(
                "push",
                "Push",
                "icons/arrow-up-from-line.svg",
                "git push",
                "Ctrl+Shift+P",
                ahead,
                RemoteOp::Push,
            ))
            .child(
                Button::new("clean-up")
                    .label("Clean up")
                    .icon(Icon::empty().path("icons/broom.svg"))
                    .ghost()
                    .tooltip("Delete the remote's branches that are already merged")
                    .disabled(busy || !has_remotes)
                    .on_click(
                        cx.listener(|this, _, window, cx| this.open_cleanup(None, window, cx)),
                    ),
            )
            .child(
                Button::new("open-folder")
                    .icon(Icon::empty().path("icons/folder-open.svg"))
                    .ghost()
                    .tooltip(shortcuts::tip(folder_tip, "Ctrl+Shift+E"))
                    .on_click(cx.listener(|this, _, _, cx| cx.open_with_system(&this.path))),
            )
            .child(
                Button::new("open-website")
                    .icon(Icon::empty().path("icons/globe.svg"))
                    .ghost()
                    .tooltip(shortcuts::tip(
                        "Open on the remote's website",
                        "Ctrl+Shift+G",
                    ))
                    .disabled(self.web_url.is_none())
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(url) = &this.web_url {
                            cx.open_url(url);
                        }
                    })),
            )
            .child(
                Button::new("toggle-terminal")
                    .icon(Icon::empty().path("icons/square-terminal.svg"))
                    .ghost()
                    .selected(self.show_terminal)
                    .tooltip(shortcuts::tip("Terminal", "Ctrl+`"))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_terminal(window, cx))),
            )
    }

    /// The result of the last fetch, pull or push, under the header.
    /// The line that says a diff tool is opening.
    fn render_opening(&self, cx: &mut Context<Self>) -> Option<Div> {
        let text = self.opening.clone()?;
        let theme = cx.theme();
        Some(
            h_flex()
                .flex_none()
                .gap_2()
                .px_4()
                .py_1()
                .text_sm()
                .text_color(theme.muted_foreground)
                .border_b_1()
                .border_color(theme.border)
                .child(Spinner::new().small())
                .child(text),
        )
    }

    fn render_notice(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (text, is_error) = self.notice.clone()?;
        let theme = cx.theme();
        let color = if is_error {
            theme.danger
        } else {
            theme.success
        };
        Some(
            h_flex()
                .flex_none()
                .gap_2()
                .px_4()
                .py_1()
                .text_sm()
                .bg(color.opacity(0.08))
                .border_b_1()
                .border_color(theme.border)
                .child(div().flex_1().min_w_0().text_color(color).child(text))
                .child(
                    Button::new("notice-close")
                        .icon(Icon::empty().path("icons/x.svg"))
                        .ghost()
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.notice = None;
                            cx.notify();
                        })),
                ),
        )
    }

    /// Walks the history on its own thread and appends each chunk as it arrives.
    /// Dropping the returned task closes the channel, which stops the thread.
    fn load(path: PathBuf, scope: Scope, cx: &mut Context<Self>) -> Task<()> {
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Result<Vec<CommitRow>, String>>();
        // The scope the walk used: every branch when the asked branch is gone.
        let used = Arc::new(Mutex::new(None));
        let used_by_walk = used.clone();
        std::thread::spawn(move || {
            let result = repo::history(&path, &scope, MAX_COMMITS, CHUNK, |rows| {
                tx.unbounded_send(Ok(rows)).is_ok()
            });
            match result {
                Ok(scope) => *used_by_walk.lock().unwrap_or_else(|e| e.into_inner()) = Some(scope),
                Err(err) => {
                    let _ = tx.unbounded_send(Err(format!("{err:#}")));
                }
            }
        });
        cx.spawn(async move |this, cx| {
            while let Some(message) = rx.next().await {
                let alive = this.update(cx, |this, cx| {
                    match message {
                        Ok(rows) => {
                            let start = this.commits.len();
                            let head = rows.iter().position(|r| r.head);
                            this.commits.extend(rows);
                            // Open on the checked-out commit: the worktrees of a
                            // repo share one history, and its newest commit is
                            // the same in each of them.
                            if let Some(want) = this.pending_jump
                                && let Some(ix) =
                                    this.commits[start..].iter().position(|r| r.id == want)
                            {
                                // A ref clicked while loading: its commit came.
                                this.pending_jump = None;
                                this.select(start + ix, cx);
                                this.reveal(start + ix, ScrollStrategy::Center);
                            } else if this.selected.is_none()
                                && this.pending_jump.is_none()
                                && let Some(head) = head
                            {
                                this.select_row(start + head, cx);
                                this.reveal(start + head, ScrollStrategy::Center);
                            }
                        }
                        Err(err) => this.error = Some(err.into()),
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
            }
            let used = used.lock().unwrap_or_else(|e| e.into_inner()).take();
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                // The branch shown is gone: the list has every branch now.
                if let Some(used) = used
                    && used != this.scope
                {
                    this.keep_scope(used, cx);
                }
                // HEAD was past the end of the list: start at the top.
                if this.selected.is_none()
                    && this.pending_jump.take().is_none()
                    && !this.commits.is_empty()
                {
                    this.select_row(0, cx);
                }
                // Search the whole list, not the part read when the search began.
                if this.searching() {
                    this.start_search(cx);
                }
                cx.notify();
            });
        })
    }

    /// Selects commit row `ix`, keeps it on screen, shows it in the panel
    /// below, and switches to the Commits tab.
    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.page = Page::Commits;
        self.select_row(ix, cx);
    }

    /// Selects commit row `ix` without changing the tab, for the selection
    /// made when the history loads: a repo with local changes opens on them.
    fn select_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(id) = self.commits.get(ix).map(|row| row.id) else {
            return;
        };
        self.picks.only(id);
        self.show_row(ix, cx);
    }

    /// Shows commit row `ix` in the pane below without changing the picks.
    fn show_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(id) = self.commits.get(ix).map(|row| row.id) else {
            return;
        };
        self.selected = Some(ix);
        self.reveal(ix, ScrollStrategy::Nearest);
        self.panel.update(cx, |panel, cx| panel.show(id, cx));
        cx.notify();
    }

    /// A click on commit row `ix`: alone it picks only that commit, with
    /// Ctrl or Cmd it adds or takes it off, and with Shift it picks the
    /// range from the last click.
    fn click_row(&mut self, ix: usize, modifiers: Modifiers, cx: &mut Context<Self>) {
        let Some(id) = self.commits.get(ix).map(|row| row.id) else {
            return;
        };
        if modifiers.shift {
            let shown = self.shown_ids();
            self.picks.range(&id, shown);
            self.show_row(ix, cx);
        } else if modifiers.control || modifiers.platform {
            if self.picks.toggle(id) {
                self.show_row(ix, cx);
            } else if let Some(&other) = self.picks.in_order(self.shown_ids()).first() {
                // Keep showing a picked commit.
                if let Some(other) = self.commits.iter().position(|row| row.id == other) {
                    self.show_row(other, cx);
                }
            } else {
                cx.notify();
            }
        } else {
            self.select(ix, cx);
        }
    }

    /// The ids of the commits the list shows, in list order.
    fn shown_ids(&self) -> Vec<ObjectId> {
        (0..self.shown_rows())
            .filter_map(|pos| self.row_at(pos).map(|ix| self.commits[ix].id))
            .collect()
    }

    /// The commits a menu on row `ix` acts on, in list order: every picked
    /// one if `ix` is picked, else only `ix`. With no row, the picked ones.
    fn picked_for(&self, ix: Option<usize>) -> Vec<ObjectId> {
        match ix.and_then(|ix| self.commits.get(ix)) {
            Some(row) if !self.picks.contains(&row.id) => vec![row.id],
            _ => self.picks.in_order(self.commits.iter().map(|row| row.id)),
        }
    }

    /// Puts the hashes or messages of the commits `picked_for(ix)` gives on
    /// the clipboard.
    fn copy_commits(&mut self, ix: Option<usize>, what: CopyText, cx: &mut Context<Self>) {
        let ids = self.picked_for(ix);
        self.copy_ids(ids, what, cx);
    }

    /// Puts the hashes or messages of `ids` on the clipboard. Messages are
    /// read off the UI thread.
    fn copy_ids(&mut self, ids: Vec<ObjectId>, what: CopyText, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        let path = self.path.clone();
        let task = cx.background_spawn(async move { repo::copy_text(&path, &ids, what) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
                Err(err) => {
                    this.notice = Some((format!("{err:#}").into(), true));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The tab to show before the status is read: a guess from the window's
    /// own check for changes. The first status read settles it.
    /// The repo is opened again: catch up with git, and let the status read
    /// that starts pick the tab, as when it was first opened.
    pub fn reopen(&mut self, cx: &mut Context<Self>) {
        self.page_settled = false;
        self.catch_up(cx);
    }

    pub fn start_on(&mut self, page: Page) {
        self.page = page;
    }

    /// The open page's main list: the file list on Local changes, the commit
    /// list in the history. It gets the keys when nothing else should.
    pub fn main_focus(&self, cx: &App) -> FocusHandle {
        match (&self.page, &self.changes, &self.files) {
            (Page::Local, Some(changes), _) => changes.read(cx).list_focus(),
            (Page::Files, _, Some(files)) => files.read(cx).list_focus(),
            _ => self.focus.clone(),
        }
    }

    /// Shows the local changes or the history, and gives its list the keys.
    /// Shows the next tab, or the one before with `back`, for Tab and
    /// Shift+Tab.
    pub fn next_page(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.show_page(self.page.next(back), window, cx);
    }

    pub fn show_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        self.page_settled = true;
        match page {
            Page::Commits => window.focus(&self.focus, cx),
            Page::Local => {
                if let Some(changes) = &self.changes {
                    let handle = changes.read(cx).list_focus();
                    window.focus(&handle, cx);
                }
            }
            Page::Files => {
                if let Some(files) = &self.files {
                    files.update(cx, |f, cx| f.activate(cx));
                    let handle = files.read(cx).list_focus();
                    window.focus(&handle, cx);
                }
            }
            Page::Stats => window.focus(&self.page_focus, cx),
        }
        self.sync_stats(cx);
        cx.notify();
    }

    /// Makes the Stats tab the first time it shows, and has it read the
    /// history again if the branch moved. Only while it is on show: the
    /// history is not read for a tab nobody looks at.
    fn sync_stats(&mut self, cx: &mut Context<Self>) {
        if self.page != Page::Stats {
            return;
        }
        let path = self.path.clone();
        let stats = self
            .stats
            .get_or_insert_with(|| cx.new(|_| StatsPanel::new(path)))
            .clone();
        stats.update(cx, |stats, cx| stats.refresh(cx));
    }

    /// Tells the view whether this repo is the one on show, so its CI is
    /// read often only while it is.
    pub fn set_on_show(&mut self, on: bool) {
        self.on_show = on;
    }

    /// Asks for this folder's CI status again. Unless `now`, not if it was
    /// asked for in the last half minute, as git changes come in bursts.
    fn check_ci(&mut self, now: bool, cx: &mut Context<Self>) {
        if !now && self.ci_checked.is_some_and(|at| at.elapsed() < CI_SOON) {
            return;
        }
        self.ci_checked = Some(Instant::now());
        let path = self.path.clone();
        self.ci.update(cx, |ci, cx| ci.check(vec![path], cx));
    }

    /// Reads the CI status every little while when it matters: while this
    /// repo is on show and its checks run, or soon after a push, before
    /// they have started. The repo list's own round covers the rest.
    fn poll_ci(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(CI_POLL).await;
                let alive = this.update(cx, |this, cx| {
                    let running = this
                        .ci
                        .read(cx)
                        .status(&this.path)
                        .is_some_and(|(_, s)| s.state == grit_core::ci::State::Running);
                    let pushed = this
                        .pushed_at
                        .is_some_and(|at| at.elapsed() < CI_AFTER_PUSH);
                    if this.on_show && (running || pushed) {
                        this.check_ci(true, cx);
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        })
    }

    /// Opens or folds a workflow in the list of checks; `None` is the
    /// skipped checks.
    fn toggle_ci_group(&mut self, group: Option<String>, cx: &mut Context<Self>) {
        match group {
            Some(name) => {
                if !self.ci_unfolded.remove(&name) {
                    self.ci_unfolded.insert(name);
                }
            }
            None => self.ci_skipped_open = !self.ci_skipped_open,
        }
        cx.notify();
    }

    fn set_ci_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if open && !self.ci_open {
            self.ci_cursor = self
                .ci_rows(cx)
                .and_then(|(status, rows)| rows.iter().position(|row| status.can_pick(row)));
        }
        self.ci_open = open;
        cx.notify();
    }

    /// This folder's checks and the rows of the list as it is now.
    fn ci_rows(&self, cx: &App) -> Option<(grit_core::ci::Status, Vec<Row>)> {
        let (_, status) = self.ci.read(cx).status(&self.path)?;
        let rows = status.rows(&self.ci_unfolded, self.ci_skipped_open);
        Some((status.clone(), rows))
    }

    /// Does what a row of the list of checks does, from a click or the
    /// keys: opens a check's log, or opens or folds a workflow.
    fn pick_ci_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some((status, rows)) = self.ci_rows(cx) else {
            return;
        };
        self.ci_cursor = Some(ix);
        match rows.get(ix) {
            Some(Row::Check { index, .. }) => {
                if let Some(url) = status.checks.get(*index).and_then(|c| c.url.clone()) {
                    self.open_ci_page(url, cx);
                }
            }
            Some(Row::Workflow { name, .. }) => self.toggle_ci_group(Some(name.clone()), cx),
            Some(Row::Skipped { .. }) => self.toggle_ci_group(None, cx),
            Some(Row::Passed) | None => {}
        }
    }

    /// The list keys in the list of checks: Up, Down, Page Up, Page Down,
    /// Home and End move over the rows that do something; Enter or Space
    /// does it; Right opens a workflow and Left folds it, or goes from a job
    /// up to its workflow. Esc closes the list (the popover does that).
    fn on_ci_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keys = &event.keystroke;
        if keys.modifiers.control || keys.modifiers.platform || keys.modifiers.alt {
            return;
        }
        let Some((status, rows)) = self.ci_rows(cx) else {
            return;
        };
        let picks: Vec<usize> = (0..rows.len())
            .filter(|&i| status.can_pick(&rows[i]))
            .collect();
        let cursor = self.ci_cursor.filter(|c| picks.contains(c));
        let key = keys.key.as_str();
        match (key, cursor.and_then(|c| rows.get(c).map(|row| (c, row)))) {
            ("enter" | "space", Some((c, _))) => {
                cx.stop_propagation();
                self.pick_ci_row(c, cx);
            }
            (
                "right",
                Some((c, Row::Workflow { open: false, .. } | Row::Skipped { open: false, .. })),
            )
            | (
                "left",
                Some((c, Row::Workflow { open: true, .. } | Row::Skipped { open: true, .. })),
            ) => {
                cx.stop_propagation();
                self.pick_ci_row(c, cx);
            }
            (
                "left",
                Some((
                    c,
                    Row::Check {
                        index,
                        indent: true,
                        ..
                    },
                )),
            ) => {
                cx.stop_propagation();
                let parent = rows[..c].iter().rposition(
                    |row| matches!(row, Row::Workflow { jobs, .. } if jobs.contains(index)),
                );
                if let Some(parent) = parent {
                    self.ci_cursor = Some(parent);
                    self.ci_scroll.scroll_to_item(parent);
                    cx.notify();
                }
            }
            ("left" | "right", _) => cx.stop_propagation(),
            (key, _) => {
                let at = cursor.and_then(|c| picks.iter().position(|&p| p == c));
                if let Some(next) = nav::step(key, at, picks.len(), CI_PAGE) {
                    cx.stop_propagation();
                    self.ci_cursor = Some(picks[next]);
                    self.ci_scroll.scroll_to_item(picks[next]);
                    cx.notify();
                }
            }
        }
    }

    /// Opens a check's page, or the commit's checks, in the user's browser.
    fn open_ci_page(&mut self, url: String, cx: &mut Context<Self>) {
        self.set_ci_open(false, cx);
        cx.open_url(&url);
    }

    /// The CI button in the header, with the list of checks it opens.
    /// `None` when the branch's pushed commit has no checks, or grit cannot
    /// read them.
    fn render_ci(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (target, status) = self.ci.read(cx).status(&self.path)?.clone();
        let color = ci::color(status.state, cx.theme());
        let label = format!("CI {}", ci::summary(&status));
        let tooltip = format!("CI on {} at {}", target.upstream, &target.commit[..7]);
        let (toggle, list) = (cx.entity().downgrade(), cx.entity().downgrade());
        let (focus, scroll) = (self.ci_focus.clone(), self.ci_scroll.clone());
        Some(
            Popover::new("ci-popover")
                .anchor(Anchor::TopRight)
                .open(self.ci_open)
                .track_focus(&self.ci_focus)
                .on_open_change(move |open, _, cx| {
                    let _ = toggle.update(cx, |this, cx| this.set_ci_open(*open, cx));
                })
                .trigger(
                    Button::new("ci")
                        .label(label)
                        .icon(Icon::empty().path(ci::icon(status.state)).text_color(color))
                        .ghost()
                        .tooltip(tooltip),
                )
                .content(move |_, _, cx| {
                    let (rows, cursor) = list
                        .upgrade()
                        .map(|view| {
                            let view = view.read(cx);
                            let rows = status.rows(&view.ci_unfolded, view.ci_skipped_open);
                            (rows, view.ci_cursor)
                        })
                        .unwrap_or_default();
                    let keys = list.clone();
                    ci_list(&target, &status, &rows, cursor, &scroll, list.clone(), cx)
                        .track_focus(&focus)
                        .on_key_down(move |event, _, cx| {
                            let _ = keys.update(cx, |this, cx| this.on_ci_key(event, cx));
                        })
                })
                .into_any_element(),
        )
    }

    /// The tab bar over the two pages, with the number of changed files.
    fn render_tabs(&self, cx: &mut Context<Self>) -> TabBar {
        let count = self
            .changes
            .as_ref()
            .map_or(0, |c| c.read(cx).change_count());
        let selected = match self.page {
            Page::Local => 0,
            Page::Commits => 1,
            Page::Files => 2,
            Page::Stats => 3,
        };
        let view = cx.entity().downgrade();
        crate::page_tabs::bar("repo-tabs", selected)
            .child(crate::page_tabs::tab(
                "icons/file-pen-line.svg",
                format!("Local changes ({count})"),
                selected == 0,
            ))
            .child(crate::page_tabs::tab(
                "icons/git-commit-horizontal.svg",
                "Commits",
                selected == 1,
            ))
            .child(crate::page_tabs::tab(
                "icons/folder-tree.svg",
                "Files",
                selected == 2,
            ))
            .child(crate::page_tabs::tab(
                "icons/chart-line.svg",
                "Stats",
                selected == 3,
            ))
            .on_click(move |ix, window, cx| {
                let page = match *ix {
                    0 => Page::Local,
                    1 => Page::Commits,
                    2 => Page::Files,
                    _ => Page::Stats,
                };
                let _ = view.update(cx, |this, cx| this.show_page(page, window, cx));
            })
    }

    /// Runs `op` as its header button does: Push asks first. Does nothing
    /// while another git command runs.
    pub fn remote(&mut self, op: RemoteOp, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if op == RemoteOp::Push {
            self.ask_push(window, cx);
        } else {
            self.run_remote(op, cx);
        }
    }

    /// Opens the remote's website, as the globe button does.
    pub fn open_website(&self, cx: &mut App) {
        if let Some(url) = &self.web_url {
            cx.open_url(url);
        }
    }

    /// Whether the keys are somewhere in the refs panel, for Tab.
    pub fn refs_have_focus(&self, window: &Window, cx: &App) -> bool {
        self.refs
            .as_ref()
            .is_some_and(|refs| refs.read(cx).frame.contains_focused(window, cx))
    }

    /// Gives the keys to the refs tree. Returns false while there is no refs
    /// panel yet.
    pub fn focus_refs(&self, window: &mut Window, cx: &mut App) -> bool {
        let Some(refs) = &self.refs else {
            return false;
        };
        refs.update(cx, |refs, cx| refs.focus_tree(window, cx));
        true
    }

    /// Gives the keys to the open tab's list.
    pub fn focus_main(&self, window: &mut Window, cx: &mut App) {
        let handle = self.main_focus(cx);
        window.focus(&handle, cx);
    }

    /// Puts the keys in the filter above the refs.
    pub fn focus_refs_filter(&self, window: &mut Window, cx: &mut App) {
        if let Some(refs) = &self.refs {
            refs.update(cx, |refs, cx| refs.focus_filter(window, cx));
        }
    }

    /// Whether the terminal has the keys, so keys the shell uses go to it.
    pub fn terminal_has_focus(&self, window: &Window, cx: &App) -> bool {
        self.show_terminal
            && self
                .terminal
                .as_ref()
                .is_some_and(|t| t.read(cx).focus_handle().contains_focused(window, cx))
    }

    /// Shows or hides the terminal under the columns. Showing it gives it the keys.
    pub fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_terminal = !self.show_terminal;
        if self.show_terminal {
            let terminal = match &self.terminal {
                Some(terminal) => terminal.clone(),
                None => {
                    let terminal = cx.new(|cx| TerminalView::new(self.path.clone(), cx));
                    self._subscriptions.push(cx.subscribe_in(
                        &terminal,
                        window,
                        |this, _, event: &TerminalEvent, window, cx| match event {
                            TerminalEvent::Close => {
                                this.show_terminal = false;
                                window.focus(&this.focus, cx);
                                cx.notify();
                            }
                        },
                    ));
                    self.terminal = Some(terminal.clone());
                    terminal
                }
            };
            let handle = terminal.read(cx).focus_handle();
            window.focus(&handle, cx);
        } else {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    /// Opens a change in the user's diff tool. A tool can take seconds to
    /// start, so a line under the header says it is on its way until grit
    /// loses the focus to the tool, git ends, or [`OPENING_TIME`] passes.
    /// Git waits for the tool to close, so this runs on its own.
    fn open_diff_tool(&mut self, versions: Versions, cx: &mut Context<Self>) {
        let name = versions
            .after
            .as_ref()
            .or(versions.before.as_ref())
            .map(|v| v.path().rsplit('/').next().unwrap_or_default().to_string())
            .unwrap_or_default();
        self.opening_id += 1;
        let id = self.opening_id;
        self.opening = Some(format!("Opening {name} in the diff tool…").into());
        self._opening_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(OPENING_TIME).await;
            let _ = this.update(cx, |this, cx| this.done_opening(id, cx));
        }));
        cx.notify();
        let path = self.path.clone();
        let task = cx.background_spawn(async move {
            diff_tool::open(&path, &versions).map_err(|e| format!("{e:#}"))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.done_opening(id, cx);
                if let Err(err) = result {
                    this.notice = Some((err.into(), true));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Takes away the line that says diff tool `id` is opening, unless a
    /// newer one replaced it.
    fn done_opening(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.opening_id == id && self.opening.take().is_some() {
            self._opening_timer = None;
            cx.notify();
        }
    }

    /// Shows the commits that changed path, a file or a `folder`, in the
    /// Commits tab, newest first.
    fn show_file_history(&mut self, path: String, folder: bool, cx: &mut Context<Self>) {
        self.page = Page::Commits;
        self.page_settled = true;
        let (repo, file) = (self.path.clone(), path.clone());
        let task = cx.background_spawn(async move {
            let history = if folder {
                file_history::folder_history(&repo, &file)
            } else {
                file_history::file_history(&repo, &file)
            };
            history.map_err(|e| format!("{e:#}"))
        });
        let load = cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(history) = this.file_history.as_mut() else {
                    return;
                };
                history.loading = false;
                match result {
                    Ok(commits) => history.commits = commits,
                    Err(err) => history.error = Some(err.into()),
                }
                if !history.commits.is_empty() {
                    this.select_file_commit(0, cx);
                }
                cx.notify();
            });
        });
        self.file_history = Some(FileHistory {
            path,
            folder,
            picks: Picks::default(),
            commits: Vec::new(),
            loading: true,
            error: None,
            selected: None,
            scroll: UniformListScrollHandle::new(),
            _load: load,
        });
        self.want_focus = true;
        cx.notify();
    }

    /// Back to every commit, with the commit that was selected there.
    fn close_file_history(&mut self, cx: &mut Context<Self>) {
        self.file_history = None;
        if let Some(ix) = self.selected {
            self.select(ix, cx);
        }
        cx.notify();
    }

    /// Picks row ix of a file's or folder's history alone and shows it.
    fn select_file_commit(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(history) = self.file_history.as_mut() else {
            return;
        };
        let Some(id) = history.commits.get(ix).map(|c| c.id) else {
            return;
        };
        history.picks.only(id);
        self.show_file_commit(ix, cx);
    }

    /// A click on row ix of the history, picking as in the commit list:
    /// alone, with Ctrl or Cmd to add or take off, with Shift for a range.
    fn click_file_row(&mut self, ix: usize, modifiers: Modifiers, cx: &mut Context<Self>) {
        let Some(history) = self.file_history.as_mut() else {
            return;
        };
        let Some(id) = history.commits.get(ix).map(|c| c.id) else {
            return;
        };
        if modifiers.shift {
            let order: Vec<ObjectId> = history.commits.iter().map(|c| c.id).collect();
            history.picks.range(&id, order);
            self.show_file_commit(ix, cx);
        } else if modifiers.control || modifiers.platform {
            if history.picks.toggle(id) {
                self.show_file_commit(ix, cx);
            } else {
                cx.notify();
            }
        } else {
            self.select_file_commit(ix, cx);
        }
    }

    /// The commits a menu on history commit `id` acts on, as `picked_for`
    /// does for the commit list.
    fn history_picked_for(&self, id: ObjectId) -> Vec<ObjectId> {
        match &self.file_history {
            Some(history) if history.picks.contains(&id) => {
                history.picks.in_order(history.commits.iter().map(|c| c.id))
            }
            _ => vec![id],
        }
    }

    /// Shows row ix of the history, with the file picked, without changing
    /// the picks.
    fn show_file_commit(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(history) = self.file_history.as_mut() else {
            return;
        };
        let Some(commit) = history.commits.get(ix) else {
            return;
        };
        let (id, path) = (commit.id, commit.path.clone());
        history.selected = Some(ix);
        history.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        self.panel
            .update(cx, |panel, cx| panel.show_file(id, path, cx));
        cx.notify();
    }

    /// Whether Ctrl+F should search the commits: the Commits tab shows every
    /// commit, and the keys are in its list or in the commit under it.
    pub fn finds_commits(&self, window: &Window, cx: &App) -> bool {
        self.page == Page::Commits
            && self.file_history.is_none()
            && (self.own_frame(Part::Commits).contains_focused(window, cx)
                || self.panel.read(cx).frame.contains_focused(window, cx))
    }

    /// Puts the keys in the commit search box, with its text picked so
    /// typing replaces it.
    /// Whether Ctrl+F should search the files: the Files tab is open and the
    /// keys are not in the refs.
    pub fn finds_files(&self, window: &Window, cx: &App) -> bool {
        self.page == Page::Files && !self.refs_have_focus(window, cx)
    }

    pub fn focus_files_search(&self, window: &mut Window, cx: &mut App) {
        if let Some(files) = &self.files {
            let search_box = files.read(cx).search_box();
            FilesPanel::focus_search(&search_box, window, cx);
        }
    }

    pub fn focus_commit_search(&self, window: &mut Window, cx: &mut App) {
        if let Some(search_box) = &self.search_box {
            search_box.update(cx, |search_box, cx| {
                search_box.focus(window, cx);
                search_box.select_all(window, cx);
            });
        }
    }

    /// The commit list shows only what the search found.
    fn searching(&self) -> bool {
        self.search.query.is_some()
    }

    /// The commit row shown at `pos` in the list on screen.
    fn row_at(&self, pos: usize) -> Option<usize> {
        match self.search.query {
            Some(_) => self.search.matches.get(pos).copied(),
            None => (pos < self.commits.len()).then_some(pos),
        }
    }

    /// Where commit row `ix` is in the list on screen, if it is shown.
    fn shown_position(&self, ix: usize) -> Option<usize> {
        match self.search.query {
            Some(_) => self.search.matches.binary_search(&ix).ok(),
            None => Some(ix),
        }
    }

    /// Scrolls commit row `ix` into view, if the list shows it.
    fn reveal(&self, ix: usize, strategy: ScrollStrategy) {
        if let Some(pos) = self.shown_position(ix) {
            self.scroll.scroll_to_item(pos, strategy);
        }
    }

    /// Searches the commits for the text in the search box, a moment after
    /// the typing stops. Typing again stops the search running now, and git
    /// with it. Results come in as the search goes.
    fn start_search(&mut self, cx: &mut Context<Self>) {
        let Some(search_box) = &self.search_box else {
            return;
        };
        let text = search_box.read(cx).value().trim().to_string();
        let Some(query) = Query::new(&text) else {
            self.end_search(cx);
            return;
        };
        let changes = self.search.changes;
        self.search.query = Some(text.clone());
        self.search.running = true;
        self.search.error = None;
        let delay = if changes { PICKAXE_DELAY } else { SEARCH_DELAY };
        let path = self.path.clone();
        let scope = self.scope.clone();
        self.search._task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let Ok(ids) = this.update(cx, |this, _| {
                this.commits.iter().map(|row| row.id).collect::<Vec<_>>()
            }) else {
                return;
            };
            let (tx, mut rx) = futures::channel::mpsc::unbounded::<Result<Vec<usize>, String>>();
            std::thread::spawn(move || {
                let rows: HashMap<ObjectId, usize> = ids
                    .into_iter()
                    .enumerate()
                    .map(|(ix, id)| (id, ix))
                    .collect();
                // Matches not in the list, past its end, are left out.
                let mut send = |found: Vec<ObjectId>| {
                    let found: Vec<usize> = found
                        .iter()
                        .filter_map(|id| rows.get(id).copied())
                        .collect();
                    if found.is_empty() {
                        !tx.is_closed()
                    } else {
                        tx.unbounded_send(Ok(found)).is_ok()
                    }
                };
                let result = if changes {
                    search::pickaxe(&path, &text, &mut send)
                } else {
                    search::search(&path, &scope, &query, MAX_COMMITS, &mut send)
                };
                if let Err(err) = result {
                    let _ = tx.unbounded_send(Err(format!("{err:#}")));
                }
            });
            // The last results stay on screen until the first new ones come.
            let mut fresh = true;
            while let Some(message) = rx.next().await {
                let alive = this.update(cx, |this, cx| {
                    let matches = &mut this.search.matches;
                    if std::mem::take(&mut fresh) {
                        matches.clear();
                    }
                    match message {
                        Ok(rows) => {
                            let ordered = matches.last().is_none_or(|last| rows[0] > *last);
                            matches.extend(rows);
                            if !ordered {
                                matches.sort_unstable();
                                matches.dedup();
                            }
                        }
                        Err(err) => this.search.error = Some(err.into()),
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                if fresh {
                    this.search.matches.clear();
                }
                this.search.running = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Back to every commit, with the selected one in view.
    fn end_search(&mut self, cx: &mut Context<Self>) {
        let was_searching = self.search.query.take().is_some();
        self.search.matches.clear();
        self.search.running = false;
        self.search.error = None;
        self.search._task = None;
        if was_searching && let Some(ix) = self.selected {
            self.scroll.scroll_to_item(ix, ScrollStrategy::Center);
        }
        cx.notify();
    }

    /// Empties the search box and shows every commit again.
    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(search_box) = &self.search_box {
            search_box.update(cx, |search_box, cx| search_box.set_value("", window, cx));
        }
        self.end_search(cx);
    }

    /// Down or Enter in the search box: the keys go to the list, on the
    /// selected commit if the list shows it, else on the first row.
    fn enter_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        match self
            .selected
            .filter(|&ix| self.shown_position(ix).is_some())
        {
            Some(ix) => self.reveal(ix, ScrollStrategy::Nearest),
            None => {
                if let Some(first) = self.row_at(0) {
                    self.select(first, cx);
                }
            }
        }
        cx.notify();
    }

    /// Switches the search between the commits' messages and their changes.
    fn toggle_search_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.changes = !self.search.changes;
        let placeholder = if self.search.changes {
            SEARCH_CHANGES
        } else {
            SEARCH_COMMITS
        };
        if let Some(search_box) = &self.search_box {
            search_box.update(cx, |search_box, cx| {
                search_box.set_placeholder(placeholder, window, cx);
                search_box.focus(window, cx);
            });
        }
        // The other kind's results would read as this one's until new ones come.
        self.search.matches.clear();
        self.start_search(cx);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(history) = &self.file_history {
            let (key, m) = (event.keystroke.key.as_str(), &event.keystroke.modifiers);
            if key == "escape" {
                cx.stop_propagation();
                self.close_file_history(cx);
                return;
            }
            if key == "c" && (m.control || m.platform) && !m.alt && !m.shift {
                cx.stop_propagation();
                let ids = history.picks.in_order(history.commits.iter().map(|c| c.id));
                self.copy_ids(ids, CopyText::HashesAndMessages, cx);
                return;
            }
            let len = history.commits.len();
            // Shift with Up or Down makes the picked range longer or shorter.
            if m.shift
                && (key == "up" || key == "down")
                && let Some(at) = history.selected
            {
                cx.stop_propagation();
                let next = if key == "up" {
                    at.checked_sub(1)
                } else {
                    Some(at + 1)
                };
                if let Some(next) = next.filter(|&n| n < len) {
                    let id = history.commits[next].id;
                    let order: Vec<ObjectId> = history.commits.iter().map(|c| c.id).collect();
                    if let Some(history) = self.file_history.as_mut() {
                        history.picks.range(&id, order);
                    }
                    self.show_file_commit(next, cx);
                }
                return;
            }
            let page = nav::page(&history.scroll, len);
            if let Some(next) = nav::step(&event.keystroke.key, history.selected, len, page) {
                cx.stop_propagation();
                self.select_file_commit(next, cx);
            }
            return;
        }
        let key = event.keystroke.key.as_str();
        if key == "escape" && self.searching() {
            cx.stop_propagation();
            self.clear_search(window, cx);
            return;
        }
        let m = &event.keystroke.modifiers;
        if key == "c" && (m.control || m.platform) && !m.alt && !m.shift {
            cx.stop_propagation();
            self.copy_commits(None, CopyText::HashesAndMessages, cx);
            return;
        }
        let len = self.shown_rows();
        let at = self.selected.and_then(|ix| self.shown_position(ix));
        // Shift with Up or Down makes the picked range longer or shorter.
        if m.shift
            && (key == "up" || key == "down")
            && let Some(at) = at
        {
            cx.stop_propagation();
            let next = if key == "up" {
                at.checked_sub(1)
            } else {
                Some(at + 1)
            };
            if let Some(ix) = next.and_then(|pos| self.row_at(pos)) {
                let id = self.commits[ix].id;
                let shown = self.shown_ids();
                self.picks.range(&id, shown);
                self.show_row(ix, cx);
            }
            return;
        }
        // Up on the top row goes back to the search box, as in the refs.
        if key == "up" && (at == Some(0) || (at.is_none() && self.searching())) {
            cx.stop_propagation();
            self.focus_commit_search(window, cx);
            return;
        }
        let page = nav::page(&self.scroll, len);
        let Some(next) = nav::step(key, at, len, page).and_then(|pos| self.row_at(pos)) else {
            return;
        };
        cx.stop_propagation();
        self.select(next, cx);
    }

    /// How many rows the commit list shows.
    fn shown_rows(&self) -> usize {
        match self.search.query {
            Some(_) => self.search.matches.len(),
            None => self.commits.len(),
        }
    }

    /// A live value for a skin's texts, by name: see `grit_core::skin::VALUES`.
    pub fn skin_value(&self, name: &str, cx: &App) -> Option<String> {
        let status = self
            .changes
            .as_ref()
            .and_then(|c| c.read(cx).status().cloned());
        match name {
            "repo" => Some(self.name.to_string()),
            "branch" => match &status {
                Some(s) => Some(s.branch.clone().unwrap_or_else(|| "detached".into())),
                None => self.branch.as_ref().map(ToString::to_string),
            },
            "commits" => (!self.commits.is_empty()).then(|| self.commits.len().to_string()),
            "ahead" => status
                .filter(|s| s.upstream.is_some())
                .map(|s| s.ahead.to_string()),
            "behind" => status
                .filter(|s| s.upstream.is_some())
                .map(|s| s.behind.to_string()),
            "changes" => status.map(|s| {
                let mut paths: Vec<&str> = s
                    .staged
                    .iter()
                    .chain(&s.unstaged)
                    .map(|e| e.path.as_str())
                    .collect();
                paths.sort_unstable();
                paths.dedup();
                paths.len().to_string()
            }),
            _ => None,
        }
    }

    fn render_header(&self, cx: &mut Context<Self>) -> Div {
        let status = self
            .changes
            .as_ref()
            .and_then(|c| c.read(cx).status().cloned());
        let (ahead, behind) = status
            .as_ref()
            .filter(|s| s.upstream.is_some())
            .map_or((0, 0), |s| (s.ahead, s.behind));
        let actions = self.render_actions(ahead as usize, behind as usize, cx);
        let heading_font = skin::heading_font(cx);
        let theme = cx.theme();
        let n = self.commits.len();
        let commits = if n == 1 { "commit" } else { "commits" };
        let count = if self.loading {
            format!("{n} {commits}, loading…")
        } else {
            format!("{n} {commits}")
        };
        // The live branch from `git status`, once read; the sidebar's until then.
        let branch: Option<SharedString> = match &status {
            Some(s) => s
                .branch
                .clone()
                .map(Into::into)
                .or_else(|| Some("detached".into())),
            None => self.branch.clone(),
        };
        h_flex()
            .flex_none()
            .gap_3()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .when_some(self.parent.clone(), |el, (path, name)| {
                el.child(
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new("parent")
                                .label(name)
                                .ghost()
                                .tooltip("Open the repo that holds this submodule")
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(RepoViewEvent::Open(path.clone()));
                                })),
                        )
                        .child(div().text_color(theme.muted_foreground).child("›")),
                )
            })
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .when_some(heading_font, |el, font| el.font_family(font).text_xl())
                    .child(self.name.clone()),
            )
            .when_some(branch, |el, branch| {
                el.child(
                    div()
                        .px_2()
                        .rounded_md()
                        .text_sm()
                        .bg(theme.blue.opacity(0.15))
                        .text_color(theme.blue)
                        .child(branch),
                )
            })
            .child(actions)
            .child(div().flex_1())
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(count),
            )
    }

    /// The graph column's width: as dragged, else as wide as the graph on screen.
    fn graph_column(&self, cx: &App) -> Pixels {
        if let Some(width) = self.dragged_graph {
            return width;
        }
        match prefs::get(cx).panels.get(GRAPH_KEY) {
            Some(lanes_px) if lanes_px.is_finite() && *lanes_px > 0. => {
                let (min, max) = graph_width_range();
                upx(*lanes_px).clamp(min, max)
            }
            _ => graph_width(self.view_lanes),
        }
    }

    /// Saves the dragged graph width, so every repo and the next start use it.
    fn save_graph_width(&mut self, cx: &mut Context<Self>) {
        if let Some(width) = self.dragged_graph.take() {
            let unscaled = f32::from(width) / zoom::scale();
            let _ = prefs::update(cx, |s| {
                s.panels.insert(GRAPH_KEY.into(), unscaled);
            });
            cx.notify();
        }
    }

    fn render_columns(&self, focused: bool, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let graph = self.graph_column(cx);
        // The handle on the graph column's right edge: drag it to set the
        // width, double-click it to fit the graph on screen again.
        let handle = div()
            .id("graph-resize")
            .absolute()
            .top_0()
            .bottom_0()
            .right(upx(-8.))
            .w(upx(8.))
            .cursor_col_resize()
            .hover(|style| style.bg(theme.border))
            .on_drag(GraphDrag, |drag, _, _, cx| cx.new(|_| drag.clone()))
            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                if event.click_count() == 2 {
                    this.dragged_graph = None;
                    let _ = prefs::update(cx, |s| {
                        s.panels.remove(GRAPH_KEY);
                    });
                    cx.notify();
                }
            }));
        tint_header(h_flex(), focused, theme)
            .flex_none()
            .h(upx(24.))
            .px_4()
            .gap_3()
            .text_xs()
            .text_color(theme.muted_foreground)
            .border_b_1()
            .border_color(theme.border)
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<GraphDrag>, window, cx| {
                    // The column starts after the header's padding.
                    let left = event.bounds.left() + window.rem_size();
                    let (min, max) = graph_width_range();
                    this.dragged_graph = Some((event.event.position.x - left).clamp(min, max));
                    cx.notify();
                }),
            )
            // Search results have no graph: they are not one line of history.
            .when(!self.searching(), |el| {
                el.child(
                    div()
                        .relative()
                        .flex_none()
                        .h_full()
                        .w(graph)
                        .border_r_1()
                        .border_color(theme.border)
                        .child(handle),
                )
            })
            .child(div().flex_1().child("Description"))
            .child(div().flex_none().w(upx(110.)).child("Author"))
            .child(div().flex_none().w(upx(72.)).child("Commit"))
            .child(div().flex_none().w(upx(120.)).child("Date"))
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let selection = selection_color(self.focus.is_focused(window), &theme);
        let searching = self.searching();
        // Fit the graph to the rows on screen; the header follows next frame.
        let lanes = range
            .clone()
            .filter_map(|ix| self.commits.get(ix))
            .map(|row| row.graph.width)
            .max()
            .unwrap_or(1);
        if !searching && lanes != self.view_lanes {
            self.view_lanes = lanes;
            cx.notify();
        }
        let graph = self.graph_column(cx);
        let view = cx.entity().downgrade();
        let branch = self.head_branch(cx);
        let detached = branch.is_none();
        let head: SharedString = branch.unwrap_or_else(|| "HEAD".into()).into();
        range
            .filter_map(|pos| self.row_at(pos))
            .filter_map(|ix| self.commits.get(ix).map(|row| (ix, row)))
            .map(|(ix, row)| {
                let selected = self.picks.contains(&row.id);
                let ring_fill = if selected {
                    selection
                } else {
                    theme.background
                };
                h_flex()
                    .id(ix)
                    .w_full()
                    .h(upx(ROW_HEIGHT))
                    .px_4()
                    .gap_3()
                    .text_sm()
                    .when(selected, |el| el.bg(selection))
                    .when(!selected, |el| el.hover(|style| style.bg(theme.list_hover)))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        window.focus(&this.focus, cx);
                        this.click_row(ix, event.modifiers(), cx);
                    }))
                    // A right-click on a row that is not picked picks it
                    // alone, so the menu acts on what it shows.
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus, cx);
                            let picked = this
                                .commits
                                .get(ix)
                                .is_some_and(|r| this.picks.contains(&r.id));
                            if !picked {
                                this.select(ix, cx);
                            }
                        }),
                    )
                    .context_menu({
                        let view = view.clone();
                        let info = CommitMenu {
                            id: row.id,
                            short: row.short_id.clone().into(),
                            summary: row.summary.clone().into(),
                            view: view.clone(),
                            head: head.clone(),
                            on_head_line: row.on_head_line,
                            merge: row.graph.merge,
                            detached_here: row.head && detached,
                            picked: Vec::new(),
                        };
                        move |menu, window, cx| {
                            let picked = view
                                .upgrade()
                                .map_or_else(|| vec![info.id], |v| v.read(cx).picked_for(Some(ix)));
                            CommitMenu {
                                picked,
                                ..info.clone()
                            }
                            .items(menu, window, cx)
                        }
                    })
                    .when(!searching, |el| {
                        el.child(graph_cell(&row.graph, graph, ring_fill))
                    })
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .gap_1()
                            // The badges take at most half the cell, so the
                            // summary still shows in a narrow column.
                            .when(!row.refs.is_empty(), |el| {
                                el.child(
                                    h_flex()
                                        .flex_shrink(1.)
                                        .min_w_0()
                                        .max_w(relative(0.5))
                                        .overflow_hidden()
                                        .gap_1()
                                        .children(row.refs.iter().map(|label| {
                                            let color = match label.kind {
                                                RefKind::Head => theme.blue,
                                                RefKind::LocalBranch => theme.success,
                                                RefKind::RemoteBranch => theme.info,
                                                RefKind::Tag => theme.warning,
                                            };
                                            div()
                                                .flex_none()
                                                .px_1()
                                                .rounded_sm()
                                                .text_xs()
                                                .bg(color.opacity(0.15))
                                                .text_color(color)
                                                .child(label.name.clone())
                                        })),
                                )
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .when(row.head, |el| el.font_weight(FontWeight::BOLD))
                                    .child(row.summary.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(upx(110.))
                            .truncate()
                            .text_color(theme.muted_foreground)
                            .child(row.author.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(upx(72.))
                            .text_color(theme.muted_foreground)
                            .child(row.short_id.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(upx(120.))
                            .text_color(theme.muted_foreground)
                            .child(row.date.clone()),
                    )
                    .into_any_element()
            })
            .collect()
    }
}

impl RepoView {
    /// The search box over the commit list, the switch to search the
    /// changes, and what the search found.
    fn render_search_bar(&self, cx: &mut Context<Self>) -> Option<Div> {
        let search_box = self.search_box.as_ref()?;
        let theme = cx.theme().clone();
        let n = self.search.matches.len();
        let status = if let Some(err) = self.search.error.clone() {
            Some(
                div()
                    .min_w_0()
                    .max_w(upx(320.))
                    .truncate()
                    .text_color(theme.danger)
                    .child(err),
            )
        } else if self.search.running {
            Some(
                h_flex()
                    .gap_1()
                    .child(Spinner::new().small())
                    .child(match n {
                        0 => "Searching…".to_string(),
                        _ => format!("{n} found, searching…"),
                    }),
            )
        } else if self.searching() {
            Some(div().child(match n {
                0 => "No commits found".to_string(),
                1 => "1 commit found".to_string(),
                _ => format!("{n} commits found"),
            }))
        } else {
            None
        };
        let input = div()
            .flex_1()
            .min_w_0()
            .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
                cx.stop_propagation();
                this.enter_results(window, cx);
            }))
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                cx.stop_propagation();
                this.enter_results(window, cx);
            }))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                cx.stop_propagation();
                this.clear_search(window, cx);
                window.focus(&this.focus, cx);
            }))
            .child(
                Input::new(search_box).small().cleanable(true).prefix(
                    Icon::empty()
                        .path("icons/search.svg")
                        .small()
                        .text_color(theme.muted_foreground),
                ),
            );
        let picker = self.scope_picker.as_ref().map(|picker| {
            div().flex_none().w(upx(180.)).child(
                Select::new(picker)
                    .small()
                    .placeholder(ALL_BRANCHES)
                    .search_placeholder("Find a branch")
                    .menu_width(upx(280.))
                    .when(self.scope != Scope::All, |el| el.text_color(theme.blue)),
            )
        });
        Some(
            h_flex()
                .flex_none()
                .gap_2()
                .px_2()
                .py_1()
                .text_xs()
                .text_color(theme.muted_foreground)
                .border_b_1()
                .border_color(theme.border)
                .children(picker)
                .child(input)
                .children(status.map(|s| s.flex_none()))
                .child(
                    Button::new("search-changes")
                        .label("Changes")
                        .icon(Icon::empty().path("icons/file-diff.svg"))
                        .ghost()
                        .small()
                        .selected(self.search.changes)
                        .tooltip(
                            "Search the text that commits add or remove (git log -S), \
                             not their messages",
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_search_changes(window, cx)
                        })),
                ),
        )
    }

    /// A file's history in place of the commit list: a banner that says
    /// whose history it is, then one row per commit, without the graph.
    fn render_file_history(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let Some(history) = &self.file_history else {
            return div();
        };
        let n = history.commits.len();
        let count = if history.loading {
            "loading…".to_string()
        } else if n == 1 {
            "1 commit".to_string()
        } else {
            format!("{n} commits")
        };
        let banner = h_flex()
            .flex_none()
            .h(upx(30.))
            .px_4()
            .gap_2()
            .text_sm()
            .bg(theme.blue.opacity(0.08))
            .border_b_1()
            .border_color(theme.border)
            .child(
                Icon::empty()
                    .path("icons/file-clock.svg")
                    .text_color(theme.blue),
            )
            .child(div().flex_none().child("History of"))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(history.path.clone()),
            )
            .child(div().flex_none().text_color(theme.muted_foreground).child(
                match history.folder {
                    true => format!("· {count}"),
                    false => format!("· {count} · follows renames"),
                },
            ))
            .child(div().flex_1())
            .child(
                Button::new("close-file-history")
                    .icon(Icon::empty().path("icons/x.svg"))
                    .ghost()
                    .small()
                    .tooltip("Back to all commits (Esc)")
                    .on_click(cx.listener(|this, _, _, cx| this.close_file_history(cx))),
            );
        let body = if let Some(err) = history.error.clone() {
            div()
                .p_4()
                .text_sm()
                .text_color(theme.danger)
                .child(err)
                .into_any_element()
        } else if !history.loading && n == 0 {
            div()
                .p_4()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child("No commits have this file yet.")
                .into_any_element()
        } else {
            uniform_list(
                "file-history",
                n,
                cx.processor(|this, range, window, cx| this.render_file_rows(range, window, cx)),
            )
            .track_scroll(&history.scroll)
            .size_full()
            .into_any_element()
        };
        v_flex()
            .size_full()
            .child(banner)
            .child(div().flex_1().min_h_0().child(body))
    }

    fn render_file_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let selection = selection_color(self.focus.is_focused(window), &theme);
        let view = cx.entity().downgrade();
        let branch = self.head_branch(cx);
        let detached = branch.is_none();
        let head: SharedString = branch.unwrap_or_else(|| "HEAD".into()).into();
        let head_id = self.commits.iter().find(|row| row.head).map(|row| row.id);
        let Some(history) = &self.file_history else {
            return Vec::new();
        };
        range
            .filter_map(|ix| history.commits.get(ix).map(|c| (ix, c)))
            .map(|(ix, commit)| {
                let selected = history.picks.contains(&commit.id);
                // An older name, from before a rename.
                let renamed =
                    (!history.folder && commit.path != history.path).then(|| commit.path.clone());
                h_flex()
                    .id(("file-commit", ix))
                    .w_full()
                    .h(upx(ROW_HEIGHT))
                    .px_4()
                    .gap_3()
                    .text_sm()
                    .when(selected, |el| el.bg(selection))
                    .when(!selected, |el| el.hover(|style| style.bg(theme.list_hover)))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        window.focus(&this.focus, cx);
                        this.click_file_row(ix, event.modifiers(), cx);
                    }))
                    // A right-click on a row that is not picked picks it
                    // alone, so the menu acts on what it shows.
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus, cx);
                            let picked = this.file_history.as_ref().is_some_and(|h| {
                                h.commits.get(ix).is_some_and(|c| h.picks.contains(&c.id))
                            });
                            if !picked {
                                this.select_file_commit(ix, cx);
                            }
                        }),
                    )
                    .context_menu({
                        let view = view.clone();
                        // The history is of HEAD, so every commit is on its line.
                        let info = CommitMenu {
                            id: commit.id,
                            short: commit.short_id.clone().into(),
                            summary: commit.summary.clone().into(),
                            view: view.clone(),
                            head: head.clone(),
                            on_head_line: true,
                            merge: commit.merge,
                            detached_here: detached && head_id == Some(commit.id),
                            picked: Vec::new(),
                        };
                        move |menu, window, cx| {
                            let picked = view.upgrade().map_or_else(
                                || vec![info.id],
                                |v| v.read(cx).history_picked_for(info.id),
                            );
                            CommitMenu {
                                picked,
                                ..info.clone()
                            }
                            .items(menu, window, cx)
                        }
                    })
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .child(div().min_w_0().truncate().child(commit.summary.clone()))
                            .when_some(renamed, |el, old| {
                                el.child(
                                    div()
                                        .flex_none()
                                        .px_1()
                                        .rounded_sm()
                                        .text_xs()
                                        .bg(theme.info.opacity(0.15))
                                        .text_color(theme.info)
                                        .child(format!("as {old}")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(upx(110.))
                            .truncate()
                            .text_color(theme.muted_foreground)
                            .child(commit.author.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(upx(72.))
                            .text_color(theme.muted_foreground)
                            .child(commit.short_id.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(upx(120.))
                            .text_color(theme.muted_foreground)
                            .child(commit.date.clone()),
                    )
                    .into_any_element()
            })
            .collect()
    }

    /// The diff of the selected local file, with a button to move it to the other side.
    /// The Files tab: the work folder's tree, and the picked file's text.
    fn render_files_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(files) = self.files.clone() else {
            return div().into_any_element();
        };
        let theme = cx.theme().clone();
        let frame = files.read(cx).frame.clone();
        let details = self.own_frame(Part::Details);
        let pane = if files.read(cx).has_file() {
            files.read(cx).diff().into_any_element()
        } else {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child("Select a file to see it.")
                .into_any_element()
        };
        let pane = div().size_full().track_focus(details).child(pane);
        h_resizable("files-split")
            .on_resize(prefs::remember(&[("files", 0)]))
            .child(
                resizable_panel()
                    .size(prefs::panel_size("files", 300., cx))
                    .fixed()
                    .size_range(px(180.)..px(800.))
                    .child(skin::focus_frame(Part::Changes, &frame, files, cx)),
            )
            .child(resizable_panel().child(skin::focus_frame(Part::Details, details, pane, cx)))
            .into_any_element()
    }

    fn render_local_pane(&self, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let Some(changes) = self.changes.clone() else {
            return div().into_any_element();
        };
        let Some(staged) = changes.read(cx).selection().map(|(staged, _)| staged) else {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child("Select a changed file to see its diff.")
                .into_any_element();
        };
        if changes.read(cx).selection_conflicted() {
            return self.render_conflict_pane(&changes, focused, cx);
        }
        // The buttons act on every picked file, not only the one shown.
        let count = changes.read(cx).marked_count().max(1);
        let files = if count == 1 {
            "file".to_string()
        } else {
            format!("{count} files")
        };
        let (label, color, action) = if staged {
            ("Staged", theme.success, format!("Unstage {files}"))
        } else {
            ("Unstaged", theme.warning, format!("Stage {files}"))
        };
        let discard_changes = changes.clone();
        let diff = changes.read(cx).diff();
        v_flex()
            .size_full()
            .child(
                tint_header(h_flex(), focused, &theme)
                    .flex_none()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .px_1p5()
                            .rounded_sm()
                            .text_xs()
                            .bg(color.opacity(0.15))
                            .text_color(color)
                            .child(label),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("discard-picked")
                            .label(format!("Discard {files}…"))
                            .icon(Icon::empty().path("icons/undo-2.svg"))
                            .outline()
                            .small()
                            .tooltip(shortcuts::tip("Discard", "Delete"))
                            .on_click(move |_, window, cx| {
                                discard_changes.update(cx, |c, cx| c.discard_marked(window, cx));
                            }),
                    )
                    .child(
                        Button::new("toggle-stage")
                            .label(action.clone())
                            .outline()
                            .small()
                            .tooltip(shortcuts::tip(&action, "Enter"))
                            .on_click(move |_, _, cx| {
                                changes.update(cx, |c, cx| c.toggle_selected(cx));
                            }),
                    ),
            )
            .child(div().flex_1().min_h_0().child(diff))
            .into_any_element()
    }
}

impl RepoView {
    /// The frame of the commits list, or of the diff on Local changes.
    fn own_frame(&self, part: Part) -> &FocusHandle {
        &self.frames[usize::from(part != Part::Commits)]
    }
}

impl Focusable for RepoView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for RepoView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_panels(window, cx);
        if self.want_focus {
            self.want_focus = false;
            window.focus(&self.focus, cx);
        }
        if std::mem::take(&mut self.search.clear_box)
            && let Some(search_box) = &self.search_box
        {
            search_box.update(cx, |search_box, cx| search_box.set_value("", window, cx));
        }
        if let Some(items) = self.new_scope_items.take()
            && let Some(picker) = &self.scope_picker
        {
            picker.update(cx, |picker, cx| picker.set_items(items, window, cx));
            self.sync_scope_picker = true;
        }
        if std::mem::take(&mut self.sync_scope_picker)
            && let Some(picker) = &self.scope_picker
        {
            let scope = self.scope.clone();
            picker.update(cx, |picker, cx| {
                picker.set_selected_value(&scope, window, cx)
            });
        }
        let body = if let Some(err) = self.error.clone() {
            div()
                .p_4()
                .text_color(cx.theme().danger)
                .child(err)
                .into_any_element()
        } else {
            uniform_list(
                "commits",
                self.shown_rows(),
                cx.processor(|this, range, window, cx| this.render_rows(range, window, cx)),
            )
            .track_scroll(&self.scroll)
            .size_full()
            .into_any_element()
        };
        let columns_focused = self.own_frame(Part::Commits).contains_focused(window, cx);
        // The search box is outside the list's key handler, so the list's
        // keys (Home, End, the arrows) stay with the text box.
        let search_bar = match self.file_history {
            Some(_) => None,
            None => self.render_search_bar(cx),
        };
        let list = v_flex().size_full().children(search_bar).child(
            v_flex()
                .flex_1()
                .min_h_0()
                .track_focus(&self.focus)
                .on_key_down(cx.listener(Self::on_key_down))
                .map(|el| match self.file_history.is_some() {
                    true => el.child(self.render_file_history(cx)),
                    false => el
                        .child(self.render_columns(columns_focused, cx))
                        .child(div().flex_1().min_h_0().child(body)),
                }),
        );
        let page = match self.page {
            Page::Commits => v_resizable("repo-split")
                .on_resize(prefs::remember(&[("history", 0)]))
                .child(
                    resizable_panel()
                        .size(prefs::panel_size("history", 380., cx))
                        .fixed()
                        .size_range(px(120.)..px(2000.))
                        .child(skin::focus_frame(
                            Part::Commits,
                            self.own_frame(Part::Commits),
                            list,
                            cx,
                        )),
                )
                .child(resizable_panel().child(skin::focus_frame(
                    Part::Details,
                    &self.panel.read(cx).frame,
                    self.panel.clone(),
                    cx,
                )))
                .into_any_element(),
            Page::Local => {
                let changes_frame = self.changes.as_ref().map(|c| c.read(cx).frame.clone());
                let changes = self
                    .changes
                    .clone()
                    .map_or_else(|| div().into_any_element(), |c| c.into_any_element());
                let split = h_resizable("local-split")
                    .on_resize(prefs::remember(&[("changes", 0)]))
                    .child(
                        resizable_panel()
                            .size(prefs::panel_size("changes", 300., cx))
                            .fixed()
                            .size_range(px(240.)..px(800.))
                            .child(match &changes_frame {
                                Some(frame) => skin::focus_frame(Part::Changes, frame, changes, cx),
                                None => skin::frame(Part::Changes, changes, cx),
                            }),
                    )
                    .child(resizable_panel().child(skin::focus_frame(
                        Part::Details,
                        self.own_frame(Part::Details),
                        self.render_local_pane(
                            self.own_frame(Part::Details).contains_focused(window, cx),
                            cx,
                        ),
                        cx,
                    )));
                v_flex()
                    .size_full()
                    .children(self.render_conflict_banner(cx))
                    .child(div().flex_1().min_h_0().child(split))
                    .into_any_element()
            }
            Page::Files => self.render_files_page(cx),
            Page::Stats => div()
                .size_full()
                .track_focus(&self.page_focus)
                .children(self.stats.clone())
                .into_any_element(),
        };
        let tabs = v_flex()
            .size_full()
            .child(
                div()
                    .flex_none()
                    .px_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(self.render_tabs(cx)),
            )
            .child(div().flex_1().min_h_0().child(page));
        let refs_frame = self.refs.as_ref().map(|r| r.read(cx).frame.clone());
        let refs = self
            .refs
            .clone()
            .map_or_else(|| div().into_any_element(), |r| r.into_any_element());
        let columns = h_resizable("repo-columns")
            .on_resize(prefs::remember(&[("refs", 0)]))
            .child(
                resizable_panel()
                    .size(prefs::panel_size("refs", 220., cx))
                    .fixed()
                    .size_range(px(160.)..px(600.))
                    .child(match &refs_frame {
                        Some(frame) => skin::focus_frame(Part::Refs, frame, refs, cx),
                        None => skin::frame(Part::Refs, refs, cx),
                    }),
            )
            .child(resizable_panel().child(tabs));
        let body = match self.terminal.clone().filter(|_| self.show_terminal) {
            Some(terminal) => v_resizable("repo-terminal")
                .on_resize(prefs::remember(&[("terminal", 1)]))
                .child(resizable_panel().child(columns))
                .child(
                    resizable_panel()
                        .size(prefs::panel_size("terminal", 260., cx))
                        .fixed()
                        .size_range(px(80.)..px(2000.))
                        .child(skin::focus_frame(
                            Part::Terminal,
                            &terminal.read(cx).frame.clone(),
                            terminal,
                            cx,
                        )),
                )
                .into_any_element(),
            None => columns.into_any_element(),
        };
        v_flex()
            .size_full()
            .on_drop(cx.listener(|this, _: &GraphDrag, _, cx| this.save_graph_width(cx)))
            .child(skin::frame_bar(Part::Header, self.render_header(cx), cx))
            .children(self.render_opening(cx))
            .children(self.render_notice(cx))
            .child(div().flex_1().min_h_0().child(body))
    }
}

/// The folded row of checks that did not run to the end: `2 skipped`,
/// `1 cancelled`, or `2 skipped, 1 cancelled`.
fn skipped_label(status: &grit_core::ci::Status, count: usize) -> String {
    let cancelled = status
        .checks
        .iter()
        .filter(|c| c.note.as_deref() == Some("cancelled"))
        .count();
    match (count - cancelled.min(count), cancelled) {
        (skipped, 0) => format!("{skipped} skipped"),
        (0, cancelled) => format!("{cancelled} cancelled"),
        (skipped, cancelled) => format!("{skipped} skipped, {cancelled} cancelled"),
    }
}

/// The list under the CI button, drawn from `rows` (see `Status::rows`):
/// failed and running checks first, then the passed ones folded under their
/// workflow, then the skipped ones folded at the bottom. `cursor` is the row
/// the keys are on.
fn ci_list(
    target: &grit_core::ci::Target,
    status: &grit_core::ci::Status,
    rows: &[Row],
    cursor: Option<usize>,
    scroll: &ScrollHandle,
    view: WeakEntity<RepoView>,
    cx: &App,
) -> Div {
    use grit_core::ci::{State, format_duration, span};
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let cursor_bg = selection_color(true, theme);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let small = |text: String| div().flex_none().text_xs().text_color(muted).child(text);
    let chevron = |open: bool| {
        Icon::empty()
            .path(if open {
                "icons/chevron-down.svg"
            } else {
                "icons/chevron-right.svg"
            })
            .small()
            .text_color(muted)
    };
    let items = rows.iter().enumerate().map(|(ix, row)| {
        let pickable = status.can_pick(row);
        let base = h_flex()
            .id(("ci-row", ix))
            .gap_2()
            .px_2()
            .py_1()
            .rounded(upx(4.))
            .when(cursor == Some(ix), |el| el.bg(cursor_bg))
            .when(pickable, |el| {
                let view = view.clone();
                el.cursor_pointer()
                    .hover(|el| el.bg(theme.list_hover))
                    .on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| this.pick_ci_row(ix, cx));
                    })
            });
        match row {
            Row::Check {
                index,
                indent,
                workflow,
            } => {
                let check = &status.checks[*index];
                let skipped = check.skipped();
                let icon = match check.note.as_deref() {
                    Some("queued") => Some("icons/clock.svg"),
                    Some("skipped" | "cancelled") => None,
                    _ => Some(ci::icon(check.state)),
                };
                let mut detail: Vec<String> = Vec::new();
                if *workflow && let Some(w) = &check.workflow {
                    detail.push(w.clone());
                }
                if let Some(note) = check.note.as_deref().filter(|n| *n != "skipped") {
                    detail.push(note.to_string());
                }
                if let Some(secs) = check.duration(now).filter(|_| !skipped) {
                    detail.push(format_duration(secs));
                }
                base.when(*indent, |el| el.pl(upx(30.)))
                    .when(skipped, |el| el.text_color(muted))
                    .children(icon.map(|icon| {
                        Icon::empty()
                            .path(icon)
                            .small()
                            .text_color(ci::color(check.state, theme))
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(check.name.clone()),
                    )
                    .when(!detail.is_empty(), |el| el.child(small(detail.join(" · "))))
                    .into_any_element()
            }
            Row::Passed => div()
                .px_2()
                .pt_2()
                .text_xs()
                .text_color(muted)
                .child("Passed")
                .into_any_element(),
            Row::Workflow { name, open, jobs } => {
                let mut detail = match jobs.len() {
                    1 => "1 job".to_string(),
                    n => format!("{n} jobs"),
                };
                if let Some(secs) = span(&status.checks, jobs, now) {
                    detail.push_str(&format!(" · {}", format_duration(secs)));
                }
                base.child(chevron(*open))
                    .child(
                        Icon::empty()
                            .path(ci::icon(State::Passed))
                            .small()
                            .text_color(ci::color(State::Passed, theme)),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                    .child(small(detail))
                    .into_any_element()
            }
            Row::Skipped { open, count } => base
                .mt_1()
                .border_t_1()
                .border_color(theme.border)
                .text_color(muted)
                .child(chevron(*open))
                .child(Icon::empty().path("icons/skip-forward.svg").small())
                .child(skipped_label(status, *count))
                .into_any_element(),
        }
    });
    let mut counts: Vec<String> = Vec::new();
    for (n, word) in [
        (status.count(State::Failed), "failed"),
        (status.count(State::Running), "running"),
        (status.count(State::Passed), "passed"),
    ] {
        if n > 0 {
            counts.push(format!("{n} {word}"));
        }
    }
    let more = status.total.saturating_sub(status.checks.len());
    v_flex()
        .w(upx(400.))
        .gap_0p5()
        .text_sm()
        .child(
            div()
                .px_2()
                .pb_1()
                .text_xs()
                .text_color(muted)
                .child(format!(
                    "{} at {} · {}",
                    target.upstream,
                    &target.commit[..7.min(target.commit.len())],
                    counts.join(", ")
                )),
        )
        .child(
            v_flex()
                .id("ci-checks")
                .max_h(upx(560.))
                .overflow_y_scroll()
                .track_scroll(scroll)
                .children(items),
        )
        .when(more > 0, |el| {
            el.child(
                div()
                    .px_2()
                    .text_xs()
                    .text_color(muted)
                    .child(format!("and {more} more")),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::Page;

    #[test]
    fn tab_goes_round_the_pages_both_ways() {
        assert_eq!(Page::Local.next(false), Page::Commits);
        assert_eq!(Page::Stats.next(false), Page::Local);
        assert_eq!(Page::Local.next(true), Page::Stats);
        assert_eq!(Page::Files.next(true), Page::Commits);
    }
}

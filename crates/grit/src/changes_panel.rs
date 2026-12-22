//! Local changes: unstaged and staged files and the commit box. The diff of
//! the selected file is shown by the repo view, under the commit list.
//!
//! Files can be picked several at a time, as in a file manager: Ctrl-click
//! (Cmd-click on macOS) adds or removes one, Shift-click picks a range. The
//! picked files are staged, unstaged or discarded together. Hunks and
//! lines picked in the diff of a file are staged, unstaged or discarded on
//! their own.

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::resizable::{resizable_panel, v_resizable};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use grit_core::conflict::{self, OpKind, Operation};
use grit_core::patch::{self, PartAction};
use grit_core::pick::Picks;
use grit_core::preview;
use grit_core::status::{self, FileState, Status, StatusEntry};

use crate::confirm::{Question, confirm, describe_files};
use crate::diff_view::{
    DiffEvent, DiffView, Parts, PathLayout, PreviewFile, diff_title, file_row, tint_header,
};
use crate::file_menu::{self, file_items};
use crate::nav;
use crate::prefs;
use dg_ui::zoom::upx;

/// The setting that keeps how the unstaged and staged lists share the height.
const UNSTAGED_SHARE: &str = "unstaged_share";

/// The least height of each list: its header and a row or so.
const LIST_MIN_HEIGHT: Pixels = px(60.);

pub enum ChangesEvent {
    /// HEAD moved, so the commit list must reload.
    Committed,
    /// The user picked a file: show its diff.
    FileSelected,
    /// Show the commits that changed this file.
    ShowHistory(String),
    /// Resolve conflicted files.
    Resolve(Resolve, Vec<String>),
    /// Stash only these files. `paths` has both paths of a renamed file;
    /// `shown` names the files for the user.
    Stash { paths: Vec<String>, shown: String },
    /// Stash all the local changes.
    StashAll,
    /// Compare these two versions in the user's diff tool.
    DiffTool(preview::Versions),
}

/// A way to resolve conflicted files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolve {
    /// Take my side whole.
    Mine,
    /// Take the other side whole.
    Theirs,
    /// Open the configured merge tool, or the file in its app.
    MergeTool,
    /// Stage the file as it is now.
    Mark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Unstaged,
    Staged,
}

impl Side {
    fn other(self) -> Self {
        match self {
            Side::Unstaged => Side::Staged,
            Side::Staged => Side::Unstaged,
        }
    }
}

pub struct ChangesPanel {
    /// The panel's frame in the repo view: the keys are somewhere in the
    /// panel while it holds them, and the panel's header is tinted.
    pub frame: FocusHandle,
    repo: PathBuf,
    status: Option<Status>,
    /// The merge, rebase, cherry-pick or revert git stopped in, if any.
    operation: Option<Operation>,
    /// The merge tool `git mergetool` runs, read while files are conflicted.
    merge_tool: Option<String>,
    /// The merge message put in the commit box, to clear it again once the
    /// merge is done.
    prefilled: Option<String>,
    error: Option<SharedString>,
    /// The file whose diff shows, by side and path, so it survives a refresh.
    selected: Option<(Side, String)>,
    /// The row under the mouse, the only one that shows its Stage or
    /// Unstage button. The others leave the room to the file's folder.
    hovered: Option<(Side, String)>,
    /// The picked files, all on `marked_side`. The selected file is one of them.
    marked: Picks<String>,
    marked_side: Side,
    diff: Entity<DiffView>,
    message: Entity<TextareaState>,
    amend: bool,
    /// What a running write is doing, such as "Committing…". Writes are one at a time.
    busy: Option<SharedString>,
    /// The last failed write, with git's message.
    action_error: Option<SharedString>,
    unstaged_scroll: UniformListScrollHandle,
    staged_scroll: UniformListScrollHandle,
    /// The file lists' focus: arrow keys move through both lists while they have it.
    list_focus: FocusHandle,
    _status_task: Option<Task<()>>,
    _diff_task: Option<Task<()>>,
    _action_task: Option<Task<()>>,
    _diff_events: Subscription,
}

impl EventEmitter<ChangesEvent> for ChangesPanel {}

impl ChangesPanel {
    pub fn new(repo: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let message = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Commit message")
                .rows(4)
        });
        let diff = cx.new(DiffView::new);
        let diff_events = cx.subscribe_in(&diff, window, |this, _, event, window, cx| {
            this.apply_part(event, window, cx)
        });
        let mut this = Self {
            repo,
            status: None,
            operation: None,
            merge_tool: None,
            prefilled: None,
            error: None,
            selected: None,
            marked: Picks::default(),
            marked_side: Side::Unstaged,
            hovered: None,
            diff,
            message,
            amend: false,
            busy: None,
            action_error: None,
            unstaged_scroll: UniformListScrollHandle::new(),
            staged_scroll: UniformListScrollHandle::new(),
            list_focus: cx.focus_handle(),
            frame: cx.focus_handle(),
            _status_task: None,
            _diff_task: None,
            _action_task: None,
            _diff_events: diff_events,
        };
        this.refresh(cx);
        this
    }

    /// The diff of the selected file, for the repo view to place.
    pub fn diff(&self) -> Entity<DiffView> {
        self.diff.clone()
    }

    /// The selected file and whether it is on the staged side.
    pub fn selection(&self) -> Option<(bool, &str)> {
        self.selected
            .as_ref()
            .map(|(side, path)| (*side == Side::Staged, path.as_str()))
    }

    /// How many files are picked.
    pub fn marked_count(&self) -> usize {
        self.marked.len()
    }

    /// Stages the picked files, or unstages them when they are staged.
    pub fn toggle_selected(&mut self, cx: &mut Context<Self>) {
        let paths = self.marked_paths();
        match self.marked_side {
            Side::Unstaged => self.stage(paths, cx),
            Side::Staged => self.unstage(paths, cx),
        }
    }

    pub fn status(&self) -> Option<&Status> {
        self.status.as_ref()
    }

    /// The merge, rebase, cherry-pick or revert in progress.
    pub fn operation(&self) -> Option<&Operation> {
        self.operation.as_ref()
    }

    /// The merge tool `git mergetool` would open, if one is set.
    pub fn merge_tool(&self) -> Option<&str> {
        self.merge_tool.as_deref()
    }

    /// The conflicted files, in list order.
    pub fn conflicted(&self) -> Vec<String> {
        self.list(Side::Unstaged)
            .iter()
            .filter(|e| e.state == FileState::Conflicted)
            .map(|e| e.path.clone())
            .collect()
    }

    /// Whether the selected file is conflicted.
    pub fn selection_conflicted(&self) -> bool {
        matches!(&self.selected, Some((Side::Unstaged, path))
            if self.entry(Side::Unstaged, path).is_some_and(|e| e.state == FileState::Conflicted))
    }

    /// The conflicted files among the picked ones.
    pub fn marked_conflicted(&self) -> Vec<String> {
        if self.marked_side != Side::Unstaged {
            return Vec::new();
        }
        self.conflicted()
            .into_iter()
            .filter(|p| self.marked.contains(p))
            .collect()
    }

    /// What the commit box says now.
    pub fn commit_message(&self, cx: &App) -> String {
        self.message.read(cx).value().to_string()
    }

    /// `message` went into a merge commit: the box clears once the merge is
    /// done, if it still says that.
    pub fn message_used(&mut self, message: String) {
        if !message.trim().is_empty() {
            self.prefilled = Some(message);
        }
    }

    /// Number of changed files, each counted once even when both staged and unstaged.
    /// The file lists' focus: what has the keys when the tab shows.
    pub fn list_focus(&self) -> FocusHandle {
        self.list_focus.clone()
    }

    pub fn change_count(&self) -> usize {
        let Some(status) = &self.status else { return 0 };
        let mut paths: Vec<&str> = status
            .staged
            .iter()
            .chain(&status.unstaged)
            .map(|e| e.path.as_str())
            .collect();
        paths.sort_unstable();
        paths.dedup();
        paths.len()
    }

    /// Runs `git status` off the UI thread and redraws.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let repo = self.repo.clone();
        let task = cx.background_spawn(async move {
            let mut status = status::status(&repo).map_err(|e| format!("{e:#}"))?;
            let operation = conflict::operation_in_progress(&repo).ok().flatten();
            // Conflicted files lead the list.
            status
                .unstaged
                .sort_by_key(|e| e.state != FileState::Conflicted);
            let conflicts = status
                .unstaged
                .iter()
                .any(|e| e.state == FileState::Conflicted);
            let tool = conflicts.then(|| conflict::merge_tool(&repo)).flatten();
            Ok::<_, String>((status, operation, tool))
        });
        self._status_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok((status, operation, tool)) => {
                        this.status = Some(status);
                        this.operation = operation;
                        this.merge_tool = tool;
                        this.error = None;
                        this.keep_selection(cx);
                    }
                    Err(err) => this.error = Some(err.into()),
                }
                cx.notify();
            });
        }));
    }

    fn list(&self, side: Side) -> &[StatusEntry] {
        match (&self.status, side) {
            (Some(status), Side::Staged) => &status.staged,
            (Some(status), Side::Unstaged) => &status.unstaged,
            (None, _) => &[],
        }
    }

    /// The picked files, in list order.
    fn marked_paths(&self) -> Vec<String> {
        self.list(self.marked_side)
            .iter()
            .filter(|e| self.marked.contains(&e.path))
            .map(|e| e.path.clone())
            .collect()
    }

    /// The files a row's action works on: the picked files when the row is
    /// one of them, else the row's file alone.
    fn targets(&self, side: Side, path: &str) -> Vec<String> {
        if side == self.marked_side && self.marked.contains(path) {
            self.marked_paths()
        } else {
            vec![path.to_string()]
        }
    }

    /// After a refresh: keep the picked files still on their side, and the
    /// selected file if it is still there, else pick the first unstaged
    /// file, else the first staged one.
    fn keep_selection(&mut self, cx: &mut Context<Self>) {
        if self.status.is_none() {
            return;
        }
        let on_side: BTreeSet<String> = self
            .list(self.marked_side)
            .iter()
            .map(|e| e.path.clone())
            .collect();
        self.marked.retain(|p| on_side.contains(p));
        let still_there = self
            .selected
            .as_ref()
            .is_some_and(|(side, path)| self.list(*side).iter().any(|e| &e.path == path));
        let next = if still_there {
            self.selected.clone()
        } else {
            self.list(Side::Unstaged)
                .first()
                .map(|e| (Side::Unstaged, e.path.clone()))
                .or_else(|| {
                    self.list(Side::Staged)
                        .first()
                        .map(|e| (Side::Staged, e.path.clone()))
                })
        };
        match next {
            Some((side, path)) => {
                if side != self.marked_side || self.marked.is_empty() {
                    self.marked_side = side;
                    self.marked.only(path.clone());
                }
                self.show(side, path, cx);
            }
            None => {
                self.selected = None;
                self.marked.clear();
                self.diff.update(cx, |d, cx| d.clear(cx));
            }
        }
    }

    fn entry(&self, side: Side, path: &str) -> Option<StatusEntry> {
        self.list(side).iter().find(|e| e.path == path).cloned()
    }

    /// Picks only this file and shows its diff.
    fn select(&mut self, side: Side, path: String, cx: &mut Context<Self>) {
        self.marked_side = side;
        self.marked.only(path.clone());
        self.show(side, path, cx);
    }

    /// The paths of one side's list, in list order.
    fn paths(&self, side: Side) -> Vec<String> {
        self.list(side).iter().map(|e| e.path.clone()).collect()
    }

    /// A click on a row: alone, with Ctrl or Cmd to add or remove it, or
    /// with Shift to pick the range from the last click, as in the commit
    /// list. Picks stay in one list, so a click in the other list starts
    /// again there.
    fn click(&mut self, side: Side, path: String, modifiers: Modifiers, cx: &mut Context<Self>) {
        let same_side = side == self.marked_side && !self.marked.is_empty();
        if (modifiers.control || modifiers.platform) && same_side {
            if self.marked.toggle(path.clone()) {
                self.show(side, path, cx);
            } else if let Some(first) = self.marked_paths().into_iter().next() {
                // Keep showing a picked file.
                self.show(side, first, cx);
            }
            return;
        }
        if modifiers.shift && same_side {
            let order = self.paths(side);
            self.marked.range(&path, order);
            self.show(side, path, cx);
            return;
        }
        self.select(side, path, cx);
    }

    /// Shows the diff of one file without changing which files are picked.
    fn show(&mut self, side: Side, path: String, cx: &mut Context<Self>) {
        let Some(entry) = self.entry(side, &path) else {
            return;
        };
        self.selected = Some((side, path));
        let repo = self.repo.clone();
        let title = diff_title(&entry.path, entry.old_path.as_deref());
        let staged = side == Side::Staged;
        let parts = patch::can_pick(&entry).then_some(if staged {
            Parts::Staged
        } else {
            Parts::Unstaged
        });
        let file = PreviewFile {
            repo: repo.clone(),
            path: entry.path.clone(),
            versions: preview::local_versions(&entry, staged),
        };
        let task = cx.background_spawn(async move {
            status::local_diff(&repo, &entry, staged).map_err(|e| format!("{e:#}"))
        });
        self._diff_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.diff.update(cx, |d, cx| {
                    d.set(title, result, Some(file), cx);
                    d.allow_parts(parts, cx);
                })
            });
        }));
        cx.notify();
    }

    /// Runs a write off the UI thread, then refreshes. Shows git's error if it fails.
    fn run(
        &mut self,
        label: &'static str,
        cx: &mut Context<Self>,
        action: impl FnOnce(PathBuf) -> anyhow::Result<()> + Send + 'static,
    ) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(label.into());
        self.action_error = None;
        let repo = self.repo.clone();
        let task = cx.background_spawn(async move { action(repo).map_err(|e| format!("{e:#}")) });
        self._action_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                if let Err(err) = result {
                    this.action_error = Some(err.into());
                }
                this.refresh(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Moves `paths` to the other side. They stay picked there, and the
    /// selected file stays selected.
    fn follow_to_other_side(&mut self, from: Side, paths: &[String]) {
        let to = from.other();
        if let Some((side, path)) = &mut self.selected
            && *side == from
            && paths.contains(path)
        {
            *side = to;
        }
        self.marked_side = to;
        self.marked.set(paths.iter().cloned());
    }

    fn stage(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        self.follow_to_other_side(Side::Unstaged, &paths);
        self.run("Staging…", cx, move |repo| status::stage(&repo, &paths));
    }

    fn unstage(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        self.follow_to_other_side(Side::Staged, &paths);
        self.run("Unstaging…", cx, move |repo| {
            status::unstage(&repo, &paths)
        });
    }

    /// Asks the repo view to stash the picked files, staged and not.
    pub fn stash_marked(&mut self, cx: &mut Context<Self>) {
        let entries: Vec<&StatusEntry> = self
            .list(self.marked_side)
            .iter()
            .filter(|e| self.marked.contains(&e.path))
            .collect();
        if entries.is_empty() || self.busy.is_some() {
            return;
        }
        if entries.iter().any(|e| e.state == FileState::Conflicted) {
            self.action_error = Some(
                "A conflicted file cannot be stashed: resolve it first, or abort the merge.".into(),
            );
            cx.notify();
            return;
        }
        let shown: Vec<String> = entries.iter().map(|e| e.path.clone()).collect();
        let mut paths = shown.clone();
        paths.extend(entries.iter().filter_map(|e| e.old_path.clone()));
        let shown = describe_files(&shown);
        cx.emit(ChangesEvent::Stash { paths, shown });
    }

    /// Asks, then throws away the changes of the picked files.
    pub fn discard_marked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.marked_side;
        let entries: Vec<StatusEntry> = self
            .list(side)
            .iter()
            .filter(|e| self.marked.contains(&e.path))
            .cloned()
            .collect();
        if entries.is_empty() || self.busy.is_some() {
            return;
        }
        if entries.iter().any(|e| e.state == FileState::Conflicted) {
            self.action_error = Some(
                "A conflicted file cannot be discarded: use mine or theirs, or abort the merge."
                    .into(),
            );
            cx.notify();
            return;
        }
        let paths: Vec<String> = entries.iter().map(|e| e.path.clone()).collect();
        let untracked = entries
            .iter()
            .filter(|e| e.state == FileState::Untracked)
            .count();
        let mut body = match side {
            Side::Unstaged => format!(
                "The changes to {} that are not staged will be lost.",
                describe_files(&paths)
            ),
            Side::Staged => format!(
                "All changes to {}, staged and not staged, will be lost. Files new since the last commit are deleted.",
                describe_files(&paths)
            ),
        };
        if side == Side::Unstaged && untracked > 0 {
            body.push_str(&format!(
                " {untracked} untracked file{} will be deleted.",
                if untracked == 1 { "" } else { "s" }
            ));
        }
        body.push_str(" This cannot be undone.");
        let title = if paths.len() == 1 {
            "Discard changes?".to_string()
        } else {
            format!("Discard changes to {} files?", paths.len())
        };
        let this = cx.entity().downgrade();
        confirm(
            Question {
                title: title.into(),
                body: body.into(),
                ok: "Discard".into(),
                danger: true,
            },
            window,
            cx,
            move |_, cx| {
                let entries = entries.clone();
                let _ = this.update(cx, |this, cx| {
                    this.run("Discarding…", cx, move |repo| match side {
                        Side::Unstaged => status::discard_unstaged(&repo, &entries),
                        Side::Staged => status::discard_staged(&repo, &entries),
                    });
                });
            },
        );
    }

    /// Stages, unstages or discards hunks or lines picked in the diff of the
    /// selected file. Discarding asks first.
    fn apply_part(&mut self, event: &DiffEvent, window: &mut Window, cx: &mut Context<Self>) {
        let DiffEvent::Apply {
            action,
            diff,
            lines,
            hunk,
        } = event;
        let Some((side, path)) = self.selected.clone() else {
            return;
        };
        if self.busy.is_some() || action.staged() != (side == Side::Staged) {
            return;
        }
        let Some(entry) = self.entry(side, &path) else {
            return;
        };
        let count = lines.len();
        let (action, diff, lines) = (*action, diff.clone(), lines.clone());
        let work = move |repo: PathBuf| patch::apply_part(&repo, &entry, action, &diff, &lines);
        match action {
            PartAction::Stage => self.run("Staging…", cx, work),
            PartAction::Unstage => self.run("Unstaging…", cx, work),
            PartAction::Discard => {
                let (title, what) = if *hunk {
                    ("Discard hunk?", "This hunk".to_string())
                } else if count == 1 {
                    ("Discard line?", "This line".to_string())
                } else {
                    ("Discard lines?", format!("These {count} lines"))
                };
                let this = cx.entity().downgrade();
                confirm(
                    Question {
                        title: title.into(),
                        body: format!(
                            "{what} of {path} will be lost from the work folder. This cannot be undone."
                        )
                        .into(),
                        ok: "Discard".into(),
                        danger: true,
                    },
                    window,
                    cx,
                    move |_, cx| {
                        let work = work.clone();
                        let _ = this.update(cx, |this, cx| this.run("Discarding…", cx, work));
                    },
                );
            }
        }
    }

    fn toggle_amend(&mut self, amend: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.amend = amend;
        // Start an amend from HEAD's message, as git commit --amend does.
        if amend
            && self.message.read(cx).value().trim().is_empty()
            && let Ok(message) = status::head_message(&self.repo)
        {
            self.message
                .update(cx, |m, cx| m.set_value(message, window, cx));
        }
        cx.notify();
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let message = self.message.read(cx).value().to_string();
        if message.trim().is_empty() {
            self.action_error = Some("Write a commit message first.".into());
            cx.notify();
            return;
        }
        let amend = self.amend;
        self.busy = Some(
            if amend {
                "Amending…"
            } else {
                "Committing…"
            }
            .into(),
        );
        self.action_error = None;
        let repo = self.repo.clone();
        let task = cx.background_spawn(async move {
            status::commit(&repo, &message, amend).map_err(|e| format!("{e:#}"))
        });
        self._action_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = None;
                match result {
                    Ok(_) => {
                        this.amend = false;
                        this.message.update(cx, |m, cx| m.set_value("", window, cx));
                        cx.emit(ChangesEvent::Committed);
                    }
                    Err(err) => this.action_error = Some(err.into()),
                }
                this.refresh(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn render_list(
        &mut self,
        side: Side,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let focused = self.list_focus.is_focused(window);
        let list = self.list(side);
        range
            .filter_map(|ix| list.get(ix).map(|e| (ix, e)))
            .map(|(ix, entry)| {
                let color = match entry.state {
                    FileState::Added | FileState::Untracked => theme.success,
                    FileState::Deleted => theme.danger,
                    FileState::Modified | FileState::TypeChanged => theme.warning,
                    FileState::Renamed | FileState::Copied => theme.info,
                    FileState::Conflicted => theme.danger,
                };
                let picked = side == self.marked_side && self.marked.contains(&entry.path);
                // The files the row's menu acts on: the picked ones when the
                // row is one of them, else the row alone.
                let menu_count = if picked { self.marked.len() } else { 1 };
                let path = entry.path.clone();
                let id = if side == Side::Staged {
                    ("staged", ix)
                } else {
                    ("unstaged", ix)
                };
                let button_label = if side == Side::Staged {
                    "Unstage"
                } else {
                    "Stage"
                };
                let button_path = path.clone();
                let hover_path = path.clone();
                let hovered = self.hovered.as_ref() == Some(&(side, entry.path.clone()));
                let menu_path = path.clone();
                let menu_entry = entry.clone();
                let menu_repo = self.repo.clone();
                let panel = cx.entity().downgrade();
                let conflicted = entry.state == FileState::Conflicted;
                let button_label = if conflicted {
                    "Mark as resolved"
                } else {
                    button_label
                };
                let sides = resolve_labels(self.operation.as_ref());
                let has_tool = self.merge_tool.is_some();
                file_row(
                    id,
                    entry.state.letter(),
                    color,
                    &entry.path,
                    PathLayout::Whole,
                    picked,
                    focused,
                    &theme,
                )
                .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                    let row = (side, hover_path.clone());
                    if *over {
                        this.hovered = Some(row);
                    } else if this.hovered.as_ref() == Some(&row) {
                        this.hovered = None;
                    } else {
                        return;
                    }
                    cx.notify();
                }))
                // Click picks; double-click moves the file (or the picked
                // files it is one of) to the other list.
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    window.focus(&this.list_focus, cx);
                    if event.click_count() >= 2 {
                        this.move_files(side, &path, cx);
                    } else {
                        this.click(side, path.clone(), event.modifiers(), cx);
                        cx.emit(ChangesEvent::FileSelected);
                    }
                }))
                .context_menu(move |menu, _, _| {
                    let path = menu_path.clone();
                    let (move_panel, discard_panel, stash_panel, history_panel) =
                        (panel.clone(), panel.clone(), panel.clone(), panel.clone());
                    let (move_path, discard_path, stash_path, history_path) =
                        (path.clone(), path.clone(), path.clone(), path.clone());
                    let menu = if conflicted {
                        conflict_items(menu, &panel, &path, &sides, has_tool).separator()
                    } else {
                        menu
                    };
                    let (move_label, discard_label, stash_label) = if menu_count > 1 {
                        (
                            format!("{button_label} {menu_count} files"),
                            format!("Discard {menu_count} files…"),
                            format!("Stash {menu_count} files…"),
                        )
                    } else {
                        (
                            button_label.to_string(),
                            "Discard changes…".to_string(),
                            "Stash…".to_string(),
                        )
                    };
                    let menu = menu
                        .item(PopupMenuItem::new(move_label).on_click(move |_, _, cx| {
                            let _ = move_panel
                                .update(cx, |this, cx| this.move_files(side, &move_path, cx));
                        }))
                        .item(
                            PopupMenuItem::new(discard_label).on_click(move |_, window, cx| {
                                let _ = discard_panel.update(cx, |this, cx| {
                                    // A file outside the picked ones is discarded alone.
                                    if !(side == this.marked_side
                                        && this.marked.contains(&discard_path))
                                    {
                                        this.select(side, discard_path.clone(), cx);
                                        cx.emit(ChangesEvent::FileSelected);
                                    }
                                    this.discard_marked(window, cx);
                                });
                            }),
                        )
                        .item(PopupMenuItem::new(stash_label).on_click(move |_, _, cx| {
                            let _ = stash_panel.update(cx, |this, cx| {
                                // A file outside the picked ones is stashed alone.
                                if !(side == this.marked_side && this.marked.contains(&stash_path))
                                {
                                    this.select(side, stash_path.clone(), cx);
                                    cx.emit(ChangesEvent::FileSelected);
                                }
                                this.stash_marked(cx);
                            });
                        }));
                    // History, Open and Show in Explorer are for one file;
                    // the picked files can only have their paths copied.
                    if menu_count > 1 {
                        let (copy_panel, copy_path) = (panel.clone(), path.clone());
                        return menu.separator().item(
                            PopupMenuItem::new(format!("Copy {menu_count} paths")).on_click(
                                move |_, _, cx| {
                                    let _ = copy_panel.update(cx, |this, cx| {
                                        this.copy_paths(side, &copy_path, cx)
                                    });
                                },
                            ),
                        );
                    }
                    let versions = preview::local_versions(&menu_entry, side == Side::Staged);
                    let (diff_panel, diff_versions) = (history_panel.clone(), versions.clone());
                    file_items(
                        menu.separator(),
                        menu_repo.clone(),
                        path,
                        versions,
                        move |_, cx| {
                            let path = history_path.clone();
                            let _ = history_panel
                                .update(cx, |_, cx| cx.emit(ChangesEvent::ShowHistory(path)));
                        },
                        Some(Rc::new(move |_, cx| {
                            let versions = diff_versions.clone();
                            let _ = diff_panel
                                .update(cx, |_, cx| cx.emit(ChangesEvent::DiffTool(versions)));
                        })),
                    )
                })
                .child(div().flex_1())
                .when(conflicted && !hovered, |row| {
                    row.child(
                        div()
                            .px_1()
                            .rounded_sm()
                            .text_xs()
                            .bg(theme.danger.opacity(0.15))
                            .text_color(theme.danger)
                            .child("Conflict"),
                    )
                })
                .when(hovered, |row| {
                    row.child(
                        Button::new(("row-action", ix))
                            .label(button_label)
                            .ghost()
                            .small()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.move_files(side, &button_path, cx);
                            })),
                    )
                })
                .into_any_element()
            })
            .collect()
    }

    /// Copies the full path of the file at `path`, or of the picked files it
    /// is one of, one per line.
    fn copy_paths(&self, side: Side, path: &str, cx: &mut App) {
        file_menu::copy_paths(&self.repo, &self.targets(side, path), cx);
    }

    /// Stages or unstages the file at `path`, with the files picked with it.
    fn move_files(&mut self, side: Side, path: &str, cx: &mut Context<Self>) {
        let paths = self.targets(side, path);
        match side {
            Side::Unstaged => self.stage(paths, cx),
            Side::Staged => self.unstage(paths, cx),
        }
    }

    fn render_section(&mut self, side: Side, focused: bool, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let count = self.list(side).len();
        // The header only has actions on the whole list; the picked files
        // have the right-click menu, Enter, Delete and the row buttons. The
        // arrows say where the changes go: aside to a stash, down to Staged,
        // or back up.
        let (title, all_label, all_icon) = match side {
            Side::Unstaged => ("Unstaged", "Stage all", "icons/arrow-down.svg"),
            Side::Staged => ("Staged", "Unstage all", "icons/arrow-up.svg"),
        };
        let busy = self.busy.is_some();
        let any_change =
            !self.list(Side::Unstaged).is_empty() || !self.list(Side::Staged).is_empty();
        let list = match side {
            Side::Unstaged => uniform_list(
                "unstaged",
                count,
                cx.processor(|this, range, window, cx| {
                    this.render_list(Side::Unstaged, range, window, cx)
                }),
            )
            .track_scroll(&self.unstaged_scroll),
            Side::Staged => uniform_list(
                "staged",
                count,
                cx.processor(|this, range, window, cx| {
                    this.render_list(Side::Staged, range, window, cx)
                }),
            )
            .track_scroll(&self.staged_scroll),
        };
        v_flex()
            .size_full()
            .child(
                tint_header(h_flex(), focused, &theme)
                    .flex_none()
                    .px_2()
                    .py_1()
                    .gap_1()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .border_b_1()
                    .border_color(theme.border)
                    .overflow_hidden()
                    // In a narrow panel the title gives way, not the buttons.
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(format!("{title} ({count})")),
                    )
                    .when(side == Side::Unstaged, |el| {
                        el.child(
                            Button::new("stash-all")
                                .label("Stash all")
                                .icon(Icon::empty().path("icons/arrow-left.svg"))
                                .ghost()
                                .xsmall()
                                .tooltip("Stash all local changes, staged and not")
                                .disabled(!any_change || busy)
                                .on_click(
                                    cx.listener(|_, _, _, cx| cx.emit(ChangesEvent::StashAll)),
                                ),
                        )
                    })
                    .child(
                        Button::new(all_label)
                            .label(all_label)
                            .icon(Icon::empty().path(all_icon))
                            .ghost()
                            .xsmall()
                            .disabled(count == 0 || busy)
                            .on_click(cx.listener(move |this, _, _, cx| match side {
                                Side::Unstaged => {
                                    this.run("Staging…", cx, |repo| status::stage_all(&repo))
                                }
                                Side::Staged => {
                                    this.run("Unstaging…", cx, |repo| status::unstage_all(&repo))
                                }
                            })),
                    ),
            )
            .child(div().flex_1().min_h_0().child(list.size_full()))
    }

    fn render_commit_box(&mut self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let staged = self.list(Side::Staged).len();
        let merging = self
            .operation
            .as_ref()
            .is_some_and(|op| op.kind == OpKind::Merge);
        // Git refuses to commit while files are conflicted.
        let conflicted = self
            .list(Side::Unstaged)
            .iter()
            .any(|e| e.state == FileState::Conflicted);
        let can_commit =
            self.busy.is_none() && !conflicted && (staged > 0 || self.amend || merging);
        let label = match (&self.busy, self.amend) {
            (Some(busy), _) => busy.to_string(),
            (None, true) => "Amend last commit".into(),
            (None, false) if merging => "Commit merge".into(),
            (None, false) => format!("Commit {staged} file{}", if staged == 1 { "" } else { "s" }),
        };
        v_flex()
            .flex_none()
            .gap_2()
            .p_2()
            .border_t_1()
            .border_color(theme.border)
            .child(Textarea::new(&self.message))
            .when_some(self.action_error.clone(), |el, err| {
                el.child(
                    div()
                        .id("action-error")
                        .max_h(upx(120.))
                        .overflow_y_scroll()
                        .text_xs()
                        .text_color(theme.danger)
                        .child(err),
                )
            })
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Checkbox::new("amend")
                            .label("Amend")
                            .checked(self.amend)
                            .on_click(cx.listener(|this, checked: &bool, window, cx| {
                                this.toggle_amend(*checked, window, cx)
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("commit")
                            .label(label)
                            .primary()
                            .tooltip(crate::shortcuts::tip("Commit", "Ctrl+Enter"))
                            .disabled(!can_commit)
                            .on_click(cx.listener(|this, _, window, cx| this.commit(window, cx))),
                    ),
            )
    }

    /// Up and down walk the unstaged files, then the staged ones, as one
    /// list. Enter stages or unstages the picked files, Delete
    /// discards them, Ctrl+A (Cmd+A) picks every file on their side, and
    /// Ctrl+C (Cmd+C) copies their paths.
    fn on_list_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keys = &event.keystroke;
        let command = keys.modifiers.control || keys.modifiers.platform;
        match keys.key.as_str() {
            "enter" if !command => {
                cx.stop_propagation();
                self.toggle_selected(cx);
                return;
            }
            "delete" | "backspace" => {
                cx.stop_propagation();
                self.discard_marked(window, cx);
                return;
            }
            "c" if command && !keys.modifiers.alt && !keys.modifiers.shift => {
                cx.stop_propagation();
                if let Some((side, path)) = self.selected.clone() {
                    self.copy_paths(side, &path, cx);
                }
                return;
            }
            "d" if command && !keys.modifiers.alt && !keys.modifiers.shift => {
                cx.stop_propagation();
                if let Some((side, path)) = self.selected.clone()
                    && let Some(entry) = self.entry(side, &path)
                {
                    let versions = preview::local_versions(&entry, side == Side::Staged);
                    cx.emit(ChangesEvent::DiffTool(versions));
                }
                return;
            }
            "a" if command => {
                cx.stop_propagation();
                let all = self.paths(self.marked_side);
                self.marked.set(all);
                cx.notify();
                return;
            }
            "up" | "down" if keys.modifiers.shift && !command => {
                cx.stop_propagation();
                self.extend_pick(keys.key == "up", cx);
                return;
            }
            _ => {}
        }
        let all: Vec<(Side, String)> = self
            .list(Side::Unstaged)
            .iter()
            .map(|e| (Side::Unstaged, e.path.clone()))
            .chain(
                self.list(Side::Staged)
                    .iter()
                    .map(|e| (Side::Staged, e.path.clone())),
            )
            .collect();
        let current = self
            .selected
            .as_ref()
            .and_then(|sel| all.iter().position(|item| item == sel));
        let page = match self.selected.as_ref().map(|(side, _)| *side) {
            Some(Side::Staged) => nav::page(&self.staged_scroll, self.list(Side::Staged).len()),
            _ => nav::page(&self.unstaged_scroll, self.list(Side::Unstaged).len()),
        };
        let Some(next) = nav::step(&keys.key, current, all.len(), page) else {
            return;
        };
        cx.stop_propagation();
        let (side, path) = all[next].clone();
        let unstaged = self.list(Side::Unstaged).len();
        match side {
            Side::Unstaged => self
                .unstaged_scroll
                .scroll_to_item(next, ScrollStrategy::Nearest),
            Side::Staged => self
                .staged_scroll
                .scroll_to_item(next - unstaged, ScrollStrategy::Nearest),
        }
        self.select(side, path, cx);
        cx.emit(ChangesEvent::FileSelected);
    }

    /// Shift with Up or Down makes the picked range longer or shorter, as in
    /// the commit list. It stops at the end of the list rather than going on
    /// into the other one, as picks stay in one list.
    fn extend_pick(&mut self, up: bool, cx: &mut Context<Self>) {
        let Some((side, path)) = self.selected.clone() else {
            return;
        };
        let order = self.paths(side);
        let Some(at) = order.iter().position(|p| *p == path) else {
            return;
        };
        let Some(next) = (if up { at.checked_sub(1) } else { Some(at + 1) }) else {
            return;
        };
        let Some(to) = order.get(next).cloned() else {
            return;
        };
        if side != self.marked_side || !self.marked.contains(&path) {
            self.marked_side = side;
            self.marked.only(path);
        }
        self.marked.range(&to, order);
        match side {
            Side::Unstaged => self
                .unstaged_scroll
                .scroll_to_item(next, ScrollStrategy::Nearest),
            Side::Staged => self
                .staged_scroll
                .scroll_to_item(next, ScrollStrategy::Nearest),
        }
        self.show(side, to, cx);
        cx.emit(ChangesEvent::FileSelected);
    }

    /// While a merge is stopped, the commit box starts with git's merge
    /// message so it can be edited; once the merge is done it is cleared,
    /// unless the user changed it.
    fn prefill_merge_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let merge_message = self
            .operation
            .as_ref()
            .filter(|op| op.kind == OpKind::Merge)
            .and_then(|op| op.message.clone());
        match (merge_message, self.prefilled.is_some()) {
            (Some(message), false) => {
                if self.message.read(cx).value().trim().is_empty() {
                    self.message
                        .update(cx, |m, cx| m.set_value(message.clone(), window, cx));
                }
                self.prefilled = Some(message);
            }
            (None, true) => {
                let prefilled = self.prefilled.take();
                if prefilled.as_deref() == Some(&*self.message.read(cx).value()) {
                    self.message.update(cx, |m, cx| m.set_value("", window, cx));
                }
            }
            _ => {}
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = &event.keystroke;
        if keys.key == "enter" && (keys.modifiers.control || keys.modifiers.platform) {
            cx.stop_propagation();
            self.commit(window, cx);
        }
    }
}

impl Render for ChangesPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.prefill_merge_message(window, cx);
        let focused = self.frame.contains_focused(window, cx);
        let theme = cx.theme().clone();
        if let Some(err) = self.error.clone() {
            return div()
                .p_4()
                .text_sm()
                .text_color(theme.danger)
                .child(err)
                .into_any_element();
        }
        if self.status.is_none() {
            return div()
                .p_4()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child("Reading status…")
                .into_any_element();
        }
        let share = prefs::panel_share(UNSTAGED_SHARE, cx);
        // Relative heights rather than `size`, which is in pixels: the lists
        // share whatever height the commit box leaves.
        let lists = v_resizable("changes-lists")
            .on_resize(prefs::remember_share(UNSTAGED_SHARE))
            .child(
                resizable_panel()
                    .h(relative(share))
                    .size_range(LIST_MIN_HEIGHT..Pixels::MAX)
                    .child(self.render_section(Side::Unstaged, focused, cx)),
            )
            .child(
                resizable_panel()
                    .h(relative(1. - share))
                    .size_range(LIST_MIN_HEIGHT..Pixels::MAX)
                    .child(self.render_section(Side::Staged, focused, cx)),
            );
        v_flex()
            .size_full()
            .on_key_down(cx.listener(Self::on_key_down))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .track_focus(&self.list_focus)
                    .on_key_down(cx.listener(Self::on_list_key_down))
                    .child(lists),
            )
            .child(self.render_commit_box(cx))
            .into_any_element()
    }
}

/// The labels of Use mine and Use theirs, naming each side when an
/// operation is in progress, such as `Use mine (feature)`.
pub fn resolve_labels(operation: Option<&Operation>) -> (SharedString, SharedString) {
    match operation.map(Operation::side_names) {
        Some((mine, theirs)) => (
            format!("Use mine ({mine})").into(),
            format!("Use theirs ({theirs})").into(),
        ),
        None => ("Use mine".into(), "Use theirs".into()),
    }
}

/// The right-click items of a conflicted file, before Mark as resolved.
/// They act on the picked conflicted files when `path` is one of them.
fn conflict_items(
    menu: PopupMenu,
    panel: &WeakEntity<ChangesPanel>,
    path: &str,
    (mine, theirs): &(SharedString, SharedString),
    has_tool: bool,
) -> PopupMenu {
    let item = |label: SharedString, how: Resolve| {
        let (panel, path) = (panel.clone(), path.to_string());
        PopupMenuItem::new(label).on_click(move |_, _, cx| {
            let _ = panel.update(cx, |this, cx| {
                let picked = this.marked_conflicted();
                let paths = if how != Resolve::MergeTool && picked.contains(&path) {
                    picked
                } else {
                    vec![path.clone()]
                };
                cx.emit(ChangesEvent::Resolve(how, paths));
            });
        })
    };
    let tool = if has_tool {
        "Open in merge tool"
    } else {
        "Open to resolve"
    };
    menu.item(item(mine.clone(), Resolve::Mine))
        .item(item(theirs.clone(), Resolve::Theirs))
        .item(item(tool.into(), Resolve::MergeTool))
}

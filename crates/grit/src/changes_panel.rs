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

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use grit_core::patch::{self, PartAction};
use grit_core::preview;
use grit_core::status::{self, FileState, Status, StatusEntry};

use crate::confirm::{Question, confirm, describe_files};
use crate::diff_view::{
    DiffEvent, DiffView, Parts, PathLayout, PreviewFile, diff_title, file_row, tint_header,
};
use crate::file_menu::file_items;
use crate::nav;
use crate::zoom::upx;

pub enum ChangesEvent {
    /// HEAD moved, so the commit list must reload.
    Committed,
    /// The user picked a file: show its diff.
    FileSelected,
    /// Show the commits that changed this file.
    ShowHistory(String),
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
    error: Option<SharedString>,
    /// The file whose diff shows, by side and path, so it survives a refresh.
    selected: Option<(Side, String)>,
    /// The row under the mouse, the only one that shows its Stage or
    /// Unstage button. The others leave the room to the file's folder.
    hovered: Option<(Side, String)>,
    /// The picked files, all on `marked_side`. The selected file is one of them.
    marked: BTreeSet<String>,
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
            error: None,
            selected: None,
            marked: BTreeSet::new(),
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
        let task =
            cx.background_spawn(async move { status::status(&repo).map_err(|e| format!("{e:#}")) });
        self._status_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(status) => {
                        this.status = Some(status);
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
                    self.marked = BTreeSet::from([path.clone()]);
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
        self.marked = BTreeSet::from([path.clone()]);
        self.show(side, path, cx);
    }

    /// A click on a row: alone, with Ctrl or Cmd to add or remove it, or
    /// with Shift to pick the range from the selected file.
    fn click(&mut self, side: Side, path: String, modifiers: Modifiers, cx: &mut Context<Self>) {
        let same_side = side == self.marked_side && !self.marked.is_empty();
        if (modifiers.control || modifiers.platform) && same_side {
            if self.marked.contains(&path) {
                if self.marked.len() > 1 {
                    self.marked.remove(&path);
                    // Keep showing a picked file.
                    if let Some(first) = self.marked_paths().into_iter().next() {
                        self.show(side, first, cx);
                    }
                }
            } else {
                self.marked.insert(path.clone());
                self.show(side, path, cx);
            }
            return;
        }
        if modifiers.shift && same_side {
            let list = self.list(side);
            let anchor = self
                .selected
                .as_ref()
                .filter(|(s, _)| *s == side)
                .and_then(|(_, p)| list.iter().position(|e| &e.path == p));
            let target = list.iter().position(|e| e.path == path);
            if let (Some(a), Some(b)) = (anchor, target) {
                let range = a.min(b)..=a.max(b);
                self.marked = list[range].iter().map(|e| e.path.clone()).collect();
                cx.notify();
                return;
            }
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
        self.marked = paths.iter().cloned().collect();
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
                    let (move_panel, discard_panel, history_panel) =
                        (panel.clone(), panel.clone(), panel.clone());
                    let (move_path, discard_path, history_path) =
                        (path.clone(), path.clone(), path.clone());
                    let menu = menu
                        .item(PopupMenuItem::new(button_label).on_click(move |_, _, cx| {
                            let _ = move_panel
                                .update(cx, |this, cx| this.move_files(side, &move_path, cx));
                        }))
                        .item(PopupMenuItem::new("Discard changes…").on_click(
                            move |_, window, cx| {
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
                            },
                        ))
                        .separator();
                    file_items(
                        menu,
                        menu_repo.clone(),
                        path,
                        preview::local_versions(&menu_entry, side == Side::Staged),
                        move |_, cx| {
                            let path = history_path.clone();
                            let _ = history_panel
                                .update(cx, |_, cx| cx.emit(ChangesEvent::ShowHistory(path)));
                        },
                    )
                })
                .child(div().flex_1())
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
        let (title, all_label, some_label) = match side {
            Side::Unstaged => ("Unstaged", "Stage all", "Stage"),
            Side::Staged => ("Staged", "Unstage all", "Unstage"),
        };
        let busy = self.busy.is_some();
        // With more than one file picked here, buttons for just those.
        let picked = if side == self.marked_side {
            self.marked.len()
        } else {
            0
        };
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
            .flex_1()
            .min_h_0()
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
                    .child(format!("{title} ({count})"))
                    .child(div().flex_1())
                    .when(picked > 0, |el| {
                        el.child(
                            Button::new(SharedString::from(format!("discard-{title}")))
                                .icon(Icon::empty().path("icons/undo-2.svg"))
                                .ghost()
                                .small()
                                .tooltip(if picked == 1 {
                                    "Discard changes (Delete)".to_string()
                                } else {
                                    format!("Discard changes to {picked} files (Delete)")
                                })
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.discard_marked(window, cx)
                                })),
                        )
                    })
                    .when(picked > 1, |el| {
                        el.child(
                            Button::new(SharedString::from(format!("move-picked-{title}")))
                                .label(format!("{some_label} {picked}"))
                                .ghost()
                                .small()
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_selected(cx))),
                        )
                    })
                    .child(
                        Button::new(all_label)
                            .label(all_label)
                            .ghost()
                            .small()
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
        let can_commit = self.busy.is_none() && (staged > 0 || self.amend);
        let label = match (&self.busy, self.amend) {
            (Some(busy), _) => busy.to_string(),
            (None, true) => "Amend last commit".into(),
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
    /// discards them, and Ctrl+A (Cmd+A) picks every file on their side.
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
            "a" if command => {
                cx.stop_propagation();
                self.marked = self
                    .list(self.marked_side)
                    .iter()
                    .map(|e| e.path.clone())
                    .collect();
                cx.notify();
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
        v_flex()
            .size_full()
            .on_key_down(cx.listener(Self::on_key_down))
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .track_focus(&self.list_focus)
                    .on_key_down(cx.listener(Self::on_list_key_down))
                    .child(self.render_section(Side::Unstaged, focused, cx))
                    .child(self.render_section(Side::Staged, focused, cx)),
            )
            .child(self.render_commit_box(cx))
            .into_any_element()
    }
}

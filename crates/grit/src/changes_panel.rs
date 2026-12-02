//! Local changes: unstaged and staged files and the commit box. The diff of
//! the selected file is shown by the repo view, under the commit list.

use std::ops::Range;
use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use grit_core::status::{self, FileState, Status, StatusEntry};

use crate::diff_view::{DiffView, diff_title, file_row};

pub enum ChangesEvent {
    /// HEAD moved, so the commit list must reload.
    Committed,
    /// The user picked a file: show its diff.
    FileSelected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Unstaged,
    Staged,
}

pub struct ChangesPanel {
    repo: PathBuf,
    status: Option<Status>,
    error: Option<SharedString>,
    /// The selected file, by side and path, so it survives a refresh.
    selected: Option<(Side, String)>,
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
}

impl EventEmitter<ChangesEvent> for ChangesPanel {}

impl ChangesPanel {
    pub fn new(repo: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let message = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Commit message")
                .rows(4)
        });
        let mut this = Self {
            repo,
            status: None,
            error: None,
            selected: None,
            diff: cx.new(DiffView::new),
            message,
            amend: false,
            busy: None,
            action_error: None,
            unstaged_scroll: UniformListScrollHandle::new(),
            staged_scroll: UniformListScrollHandle::new(),
            list_focus: cx.focus_handle(),
            _status_task: None,
            _diff_task: None,
            _action_task: None,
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

    /// Stages the selected file, or unstages it when it is staged.
    pub fn toggle_selected(&mut self, cx: &mut Context<Self>) {
        let Some((side, path)) = self.selected.clone() else {
            return;
        };
        match side {
            Side::Unstaged => self.stage(path, cx),
            Side::Staged => self.unstage(path, cx),
        }
    }

    pub fn status(&self) -> Option<&Status> {
        self.status.as_ref()
    }

    /// Number of changed files, each counted once even when both staged and unstaged.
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

    /// After a refresh: keep the selected file if it is still on its side,
    /// else pick the first unstaged file, else the first staged one.
    fn keep_selection(&mut self, cx: &mut Context<Self>) {
        let Some(status) = &self.status else { return };
        let still_there = self.selected.as_ref().is_some_and(|(side, path)| {
            let list = if *side == Side::Staged {
                &status.staged
            } else {
                &status.unstaged
            };
            list.iter().any(|e| &e.path == path)
        });
        let next = if still_there {
            self.selected.clone()
        } else {
            status
                .unstaged
                .first()
                .map(|e| (Side::Unstaged, e.path.clone()))
                .or_else(|| {
                    status
                        .staged
                        .first()
                        .map(|e| (Side::Staged, e.path.clone()))
                })
        };
        match next {
            Some((side, path)) => self.select(side, path, cx),
            None => {
                self.selected = None;
                self.diff.update(cx, |d, cx| d.clear(cx));
            }
        }
    }

    fn entry(&self, side: Side, path: &str) -> Option<StatusEntry> {
        let status = self.status.as_ref()?;
        let list = if side == Side::Staged {
            &status.staged
        } else {
            &status.unstaged
        };
        list.iter().find(|e| e.path == path).cloned()
    }

    fn select(&mut self, side: Side, path: String, cx: &mut Context<Self>) {
        let Some(entry) = self.entry(side, &path) else {
            return;
        };
        self.selected = Some((side, path));
        let repo = self.repo.clone();
        let title = diff_title(&entry.path, entry.old_path.as_deref());
        let staged = side == Side::Staged;
        let task = cx.background_spawn(async move {
            status::local_diff(&repo, &entry, staged).map_err(|e| format!("{e:#}"))
        });
        self._diff_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.diff.update(cx, |d, cx| d.set(title, result, cx))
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

    fn stage(&mut self, path: String, cx: &mut Context<Self>) {
        // The file stays selected, now on the staged side.
        self.selected = Some((Side::Staged, path.clone()));
        self.run("Staging…", cx, move |repo| status::stage(&repo, &[path]));
    }

    fn unstage(&mut self, path: String, cx: &mut Context<Self>) {
        self.selected = Some((Side::Unstaged, path.clone()));
        self.run("Unstaging…", cx, move |repo| {
            status::unstage(&repo, &[path])
        });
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
        let Some(status) = &self.status else {
            return Vec::new();
        };
        let list = if side == Side::Staged {
            &status.staged
        } else {
            &status.unstaged
        };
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
                let selected = self
                    .selected
                    .as_ref()
                    .is_some_and(|(s, p)| *s == side && p == &entry.path);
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
                file_row(
                    id,
                    entry.state.letter(),
                    color,
                    &entry.path,
                    selected,
                    focused,
                    &theme,
                )
                .group("file-row")
                // Click selects; double-click moves the file to the other list.
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    if event.click_count() >= 2 {
                        match side {
                            Side::Unstaged => this.stage(path.clone(), cx),
                            Side::Staged => this.unstage(path.clone(), cx),
                        }
                    } else {
                        this.select(side, path.clone(), cx);
                        cx.emit(ChangesEvent::FileSelected);
                    }
                }))
                .child(div().flex_1())
                .child(
                    div()
                        .flex_none()
                        .invisible()
                        .group_hover("file-row", |s| s.visible())
                        .child(
                            Button::new(("row-action", ix))
                                .label(button_label)
                                .ghost()
                                .xsmall()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    match side {
                                        Side::Unstaged => this.stage(button_path.clone(), cx),
                                        Side::Staged => this.unstage(button_path.clone(), cx),
                                    }
                                })),
                        ),
                )
                .into_any_element()
            })
            .collect()
    }

    fn render_section(&mut self, side: Side, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let count = self.status.as_ref().map_or(0, |s| {
            if side == Side::Staged {
                s.staged.len()
            } else {
                s.unstaged.len()
            }
        });
        let (title, all_label) = match side {
            Side::Unstaged => ("Unstaged", "Stage all"),
            Side::Staged => ("Staged", "Unstage all"),
        };
        let busy = self.busy.is_some();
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
                h_flex()
                    .flex_none()
                    .px_2()
                    .py_1()
                    .gap_2()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .border_b_1()
                    .border_color(theme.border)
                    .child(format!("{title} ({count})"))
                    .child(div().flex_1())
                    .child(
                        Button::new(all_label)
                            .label(all_label)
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
        let staged = self.status.as_ref().map_or(0, |s| s.staged.len());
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
                        .max_h(px(120.))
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
                            .small()
                            .disabled(!can_commit)
                            .on_click(cx.listener(|this, _, window, cx| this.commit(window, cx))),
                    ),
            )
    }

    /// Up and down walk the unstaged files, then the staged ones, as one list.
    fn on_list_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(status) = &self.status else { return };
        let all: Vec<(Side, String)> = status
            .unstaged
            .iter()
            .map(|e| (Side::Unstaged, e.path.clone()))
            .chain(status.staged.iter().map(|e| (Side::Staged, e.path.clone())))
            .collect();
        if all.is_empty() {
            return;
        }
        let last = all.len() - 1;
        let current = self
            .selected
            .as_ref()
            .and_then(|sel| all.iter().position(|item| item == sel))
            .unwrap_or(0);
        let next = match event.keystroke.key.as_str() {
            "up" => current.saturating_sub(1),
            "down" => (current + 1).min(last),
            "home" => 0,
            "end" => last,
            _ => return,
        };
        cx.stop_propagation();
        let (side, path) = all[next].clone();
        let unstaged = status.unstaged.len();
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        let count = self.change_count();
        v_flex()
            .size_full()
            .on_key_down(cx.listener(Self::on_key_down))
            .child(
                div()
                    .flex_none()
                    .px_2()
                    .py_1p5()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .border_b_1()
                    .border_color(theme.border)
                    .child(format!("Local changes ({count})")),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .track_focus(&self.list_focus)
                    .on_key_down(cx.listener(Self::on_list_key_down))
                    .child(self.render_section(Side::Unstaged, cx))
                    .child(self.render_section(Side::Staged, cx)),
            )
            .child(self.render_commit_box(cx))
            .into_any_element()
    }
}

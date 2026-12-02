//! The right pane: one repo or worktree, with its history and its local changes.

use std::ops::Range;
use std::path::PathBuf;

use futures::StreamExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::resizable::{resizable_panel, v_resizable};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use twig_core::remote;
use twig_core::repo::{self, CommitRow, RefKind};

use crate::changes_panel::{ChangesEvent, ChangesPanel};
use crate::commit_panel::CommitPanel;
use crate::graph_view::{graph_cell, graph_width};

/// A git command that talks to a remote, run from the header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RemoteOp {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    History,
    Changes,
}

/// Rows per chunk sent from the history thread. The first chunk is on screen
/// before the rest of the walk is done.
const CHUNK: usize = 500;
/// Stop walking after this many commits.
const MAX_COMMITS: usize = 200_000;
const ROW_HEIGHT: f32 = 26.;

pub struct RepoView {
    path: PathBuf,
    name: SharedString,
    branch: Option<SharedString>,
    commits: Vec<CommitRow>,
    /// The widest graph row loaded so far, in lanes.
    graph_lanes: u16,
    loading: bool,
    error: Option<SharedString>,
    selected: Option<usize>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    panel: Entity<CommitPanel>,
    tab: Tab,
    /// Made on first draw, because its message box needs the window.
    changes: Option<Entity<ChangesPanel>>,
    _load: Task<()>,
    /// The fetch, pull or push running now.
    remote_op: Option<RemoteOp>,
    _remote_task: Option<Task<()>>,
    /// What the last header action did, or git's error; `true` for an error.
    notice: Option<(SharedString, bool)>,
    /// The remote's web page; `None` while unknown or when there is none.
    web_url: Option<String>,
    _web_task: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl RepoView {
    pub fn new(path: PathBuf, branch: Option<String>, cx: &mut Context<Self>) -> Self {
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let panel = cx.new(|cx| CommitPanel::new(path.clone(), cx));
        let web_task = Self::load_web_url(path.clone(), cx);
        Self {
            _load: Self::load(path.clone(), cx),
            focus: cx.focus_handle(),
            panel,
            path,
            name: name.into(),
            branch: branch.map(Into::into),
            commits: Vec::new(),
            graph_lanes: 1,
            loading: true,
            error: None,
            selected: None,
            scroll: UniformListScrollHandle::new(),
            tab: Tab::History,
            changes: None,
            remote_op: None,
            _remote_task: None,
            notice: None,
            web_url: None,
            _web_task: web_task,
            _subscriptions: Vec::new(),
        }
    }

    /// Reads the local changes again, for example when the window comes back to the front.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Some(changes) = &self.changes {
            changes.update(cx, |c, cx| c.refresh(cx));
        }
    }

    /// Loads the commit list again from the start, after HEAD moved.
    fn reload_history(&mut self, cx: &mut Context<Self>) {
        self.commits.clear();
        self.graph_lanes = 1;
        self.selected = None;
        self.loading = true;
        self.error = None;
        self._load = Self::load(self.path.clone(), cx);
        cx.notify();
    }

    fn ensure_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.changes.is_some() {
            return;
        }
        let changes = cx.new(|cx| ChangesPanel::new(self.path.clone(), window, cx));
        self._subscriptions
            .push(
                cx.subscribe(&changes, |this, _, event: &ChangesEvent, cx| match event {
                    ChangesEvent::Committed => this.reload_history(cx),
                }),
            );
        // Redraw the tab's count and the branch when the status changes.
        self._subscriptions
            .push(cx.observe(&changes, |_, _, cx| cx.notify()));
        self.changes = Some(changes);
    }

    /// Runs a fetch, pull or push in the background, then reloads the
    /// history (branches moved) and the status (ahead and behind).
    fn run_remote(&mut self, op: RemoteOp, cx: &mut Context<Self>) {
        if self.remote_op.is_some() {
            return;
        }
        self.remote_op = Some(op);
        self.notice = None;
        let path = self.path.clone();
        let task = cx.background_spawn(async move {
            match op {
                RemoteOp::Fetch => remote::fetch(&path),
                RemoteOp::Pull => remote::pull(&path),
                RemoteOp::Rebase => remote::pull_rebase(&path),
                RemoteOp::Push => remote::push(&path),
            }
            .map_err(|e| format!("{e:#}"))
        });
        self._remote_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.remote_op = None;
                this.notice = Some(match result {
                    Ok(()) => (op.done().into(), false),
                    Err(err) => (err.into(), true),
                });
                this.reload_history(cx);
                this.refresh(cx);
                this._web_task = Self::load_web_url(this.path.clone(), cx);
            });
        }));
        cx.notify();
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
        let busy = self.remote_op.is_some();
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
                         count: usize,
                         op: RemoteOp| {
            Button::new(id)
                .label(label)
                .icon(Icon::empty().path(icon))
                .ghost()
                .tooltip(tooltip)
                .children(badge(count))
                .loading(self.remote_op == Some(op))
                .disabled(busy)
                .on_click(cx.listener(move |this, _, _, cx| this.run_remote(op, cx)))
        };
        let folder_tip = if cfg!(target_os = "macos") {
            "Show in Finder"
        } else {
            "Show in Explorer"
        };
        h_flex()
            .gap_1()
            .child(op_button(
                "fetch",
                "Fetch",
                "icons/refresh-cw.svg",
                "git fetch --all",
                0,
                RemoteOp::Fetch,
            ))
            .child(op_button(
                "pull",
                "Pull",
                "icons/arrow-down-to-line.svg",
                "git pull",
                behind,
                RemoteOp::Pull,
            ))
            .child(op_button(
                "rebase",
                "Rebase",
                "icons/git-pull-request-arrow.svg",
                "git pull --rebase --autostash",
                0,
                RemoteOp::Rebase,
            ))
            .child(op_button(
                "push",
                "Push",
                "icons/arrow-up-from-line.svg",
                "git push",
                ahead,
                RemoteOp::Push,
            ))
            .child(
                Button::new("open-folder")
                    .icon(Icon::empty().path("icons/folder-open.svg"))
                    .ghost()
                    .tooltip(folder_tip)
                    .on_click(cx.listener(|this, _, _, cx| cx.open_with_system(&this.path))),
            )
            .child(
                Button::new("open-website")
                    .icon(Icon::empty().path("icons/globe.svg"))
                    .ghost()
                    .tooltip("Open on the remote's website")
                    .disabled(self.web_url.is_none())
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(url) = &this.web_url {
                            cx.open_url(url);
                        }
                    })),
            )
    }

    /// The result of the last fetch, pull or push, under the header.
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
                        .xsmall()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.notice = None;
                            cx.notify();
                        })),
                ),
        )
    }

    fn set_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        if tab == Tab::Changes {
            self.refresh(cx);
        }
        cx.notify();
    }

    /// Walks the history on its own thread and appends each chunk as it arrives.
    /// Dropping the returned task closes the channel, which stops the thread.
    fn load(path: PathBuf, cx: &mut Context<Self>) -> Task<()> {
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Result<Vec<CommitRow>, String>>();
        std::thread::spawn(move || {
            let result = repo::history(&path, MAX_COMMITS, CHUNK, |rows| {
                tx.unbounded_send(Ok(rows)).is_ok()
            });
            if let Err(err) = result {
                let _ = tx.unbounded_send(Err(format!("{err:#}")));
            }
        });
        cx.spawn(async move |this, cx| {
            while let Some(message) = rx.next().await {
                let alive = this.update(cx, |this, cx| {
                    match message {
                        Ok(rows) => {
                            let widest = rows.iter().map(|r| r.graph.width).max().unwrap_or(1);
                            this.graph_lanes = this.graph_lanes.max(widest);
                            let start = this.commits.len();
                            let head = rows.iter().position(|r| r.head);
                            this.commits.extend(rows);
                            // Open on the checked-out commit: the worktrees of a
                            // repo share one history, and its newest commit is
                            // the same in each of them.
                            if this.selected.is_none()
                                && let Some(head) = head
                            {
                                this.select(start + head, cx);
                                this.scroll
                                    .scroll_to_item(start + head, ScrollStrategy::Center);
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
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                // HEAD was past the end of the list: start at the top.
                if this.selected.is_none() && !this.commits.is_empty() {
                    this.select(0, cx);
                }
                cx.notify();
            });
        })
    }

    /// Selects commit row `ix`, keeps it on screen, and shows it in the panel below.
    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(id) = self.commits.get(ix).map(|row| row.id) else {
            return;
        };
        self.selected = Some(ix);
        self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        self.panel.update(cx, |panel, cx| panel.show(id, cx));
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let last = self.commits.len().saturating_sub(1);
        let current = self.selected.unwrap_or(0);
        let next = match event.keystroke.key.as_str() {
            "up" => current.saturating_sub(1),
            "down" => (current + 1).min(last),
            "pageup" => current.saturating_sub(20),
            "pagedown" => (current + 20).min(last),
            "home" => 0,
            "end" => last,
            _ => return,
        };
        cx.stop_propagation();
        self.select(next, cx);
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
        let change_count = self
            .changes
            .as_ref()
            .map_or(0, |c| c.read(cx).change_count());
        let theme = cx.theme();
        let count = match self.tab {
            Tab::History if self.loading => format!("{} commits, loading…", self.commits.len()),
            Tab::History => format!("{} commits", self.commits.len()),
            Tab::Changes => String::new(),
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
        let tabs = h_flex()
            .gap_1()
            .child(
                Button::new("tab-history")
                    .label("History")
                    .ghost()
                    .small()
                    .selected(self.tab == Tab::History)
                    .on_click(cx.listener(|this, _, _, cx| this.set_tab(Tab::History, cx))),
            )
            .child(
                Button::new("tab-changes")
                    .label(if change_count > 0 {
                        format!("Changes ({change_count})")
                    } else {
                        "Changes".into()
                    })
                    .ghost()
                    .small()
                    .selected(self.tab == Tab::Changes)
                    .on_click(cx.listener(|this, _, _, cx| this.set_tab(Tab::Changes, cx))),
            );
        h_flex()
            .flex_none()
            .gap_3()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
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
            .child(tabs)
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(count),
            )
    }

    fn render_columns(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        h_flex()
            .flex_none()
            .h(px(24.))
            .px_4()
            .gap_3()
            .text_xs()
            .text_color(theme.muted_foreground)
            .border_b_1()
            .border_color(theme.border)
            .child(div().flex_none().w(graph_width(self.graph_lanes)))
            .child(div().flex_1().child("Description"))
            .child(div().w(px(160.)).child("Author"))
            .child(div().w(px(72.)).child("Commit"))
            .child(div().w(px(120.)).child("Date"))
    }

    fn render_rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let lanes = self.graph_lanes;
        range
            .filter_map(|ix| self.commits.get(ix).map(|row| (ix, row)))
            .map(|(ix, row)| {
                let selected = self.selected == Some(ix);
                let ring_fill = if selected {
                    theme.list_active
                } else {
                    theme.background
                };
                h_flex()
                    .id(ix)
                    .w_full()
                    .h(px(ROW_HEIGHT))
                    .px_4()
                    .gap_3()
                    .text_sm()
                    .when(selected, |el| el.bg(theme.list_active))
                    .when(!selected, |el| el.hover(|style| style.bg(theme.list_hover)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus, cx);
                        this.select(ix, cx);
                    }))
                    .child(graph_cell(&row.graph, lanes, ring_fill))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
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
                            }))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .when(row.head, |el| el.font_weight(FontWeight::BOLD))
                                    .child(row.summary.clone()),
                            ),
                    )
                    .child(
                        div()
                            .w(px(160.))
                            .truncate()
                            .text_color(theme.muted_foreground)
                            .child(row.author.clone()),
                    )
                    .child(
                        div()
                            .w(px(72.))
                            .text_color(theme.muted_foreground)
                            .child(row.short_id.clone()),
                    )
                    .child(
                        div()
                            .w(px(120.))
                            .text_color(theme.muted_foreground)
                            .child(row.date.clone()),
                    )
                    .into_any_element()
            })
            .collect()
    }
}

impl Render for RepoView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_changes(window, cx);
        if self.tab == Tab::Changes
            && let Some(changes) = self.changes.clone()
        {
            return v_flex()
                .size_full()
                .child(self.render_header(cx))
                .children(self.render_notice(cx))
                .child(div().flex_1().min_h_0().child(changes))
                .into_any_element();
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
                self.commits.len(),
                cx.processor(|this, range, _, cx| this.render_rows(range, cx)),
            )
            .track_scroll(&self.scroll)
            .size_full()
            .into_any_element()
        };
        let list = v_flex()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .child(self.render_columns(cx))
            .child(div().flex_1().min_h_0().child(body));
        v_flex()
            .size_full()
            .child(self.render_header(cx))
            .children(self.render_notice(cx))
            .child(
                div().flex_1().min_h_0().child(
                    v_resizable("repo-split")
                        .child(
                            resizable_panel()
                                .size(px(380.))
                                .size_range(px(120.)..px(2000.))
                                .child(list),
                        )
                        .child(resizable_panel().child(self.panel.clone())),
                ),
            )
            .into_any_element()
    }
}

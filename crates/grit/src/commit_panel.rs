//! The panel under the commit list: the selected commit's message, the files
//! it changed, and the diff of the selected file.

use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::nav;
use crate::prefs;
use crate::zoom::upx;
use grit_core::diff::{self, ChangeKind, CommitDetails};
use grit_core::preview;

use crate::diff_view::{DiffView, PathLayout, PreviewFile, diff_title, file_row, tint_header};
use crate::file_menu::{DiffTool, file_items};

pub enum CommitPanelEvent {
    /// Show the commits that changed this file.
    ShowHistory(String),
    /// Compare these two versions in the user's diff tool.
    DiffTool(preview::Versions),
}

pub struct CommitPanel {
    /// The panel's frame in the repo view: the keys are somewhere in the
    /// panel while it holds them, and the panel's header is tinted.
    pub frame: FocusHandle,
    repo: PathBuf,
    details: Option<CommitDetails>,
    error: Option<SharedString>,
    selected_file: Option<usize>,
    /// The file to select when the commit loading now arrives, by path.
    want_file: Option<String>,
    diff: Entity<DiffView>,
    files_scroll: UniformListScrollHandle,
    /// The file list's focus: arrow keys move through the files while it has it.
    files_focus: FocusHandle,
    /// The latest load. Replacing it drops, and so cancels, the one before.
    _details_task: Option<Task<()>>,
    _diff_task: Option<Task<()>>,
}

impl EventEmitter<CommitPanelEvent> for CommitPanel {}

impl CommitPanel {
    pub fn new(repo: PathBuf, cx: &mut Context<Self>) -> Self {
        Self {
            repo,
            details: None,
            error: None,
            selected_file: None,
            want_file: None,
            diff: cx.new(DiffView::new),
            files_focus: cx.focus_handle(),
            frame: cx.focus_handle(),
            files_scroll: UniformListScrollHandle::new(),
            _details_task: None,
            _diff_task: None,
        }
    }

    /// Loads commit `id` off the UI thread, then shows its first file.
    pub fn show(&mut self, id: grit_core::ObjectId, cx: &mut Context<Self>) {
        if self.details.as_ref().is_some_and(|d| d.id == id) {
            return;
        }
        self.want_file = None;
        let repo = self.repo.clone();
        let task = cx.background_spawn(async move {
            diff::commit_details(&repo, id).map_err(|e| format!("{e:#}"))
        });
        self._details_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(details) => {
                        let has_files = !details.files.is_empty();
                        let wanted = this
                            .want_file
                            .take()
                            .and_then(|path| details.files.iter().position(|f| f.path == path));
                        this.details = Some(details);
                        this.error = None;
                        this.selected_file = None;
                        this.diff.update(cx, |d, cx| d.clear(cx));
                        if has_files {
                            let ix = wanted.unwrap_or(0);
                            this.files_scroll
                                .scroll_to_item(ix, ScrollStrategy::Nearest);
                            this.select_file(ix, cx);
                        }
                    }
                    Err(err) => this.error = Some(err.into()),
                }
                cx.notify();
            });
        }));
    }

    /// Shows commit id with the file at path selected, for a file's history.
    pub fn show_file(&mut self, id: grit_core::ObjectId, path: String, cx: &mut Context<Self>) {
        if self.details.as_ref().is_some_and(|d| d.id == id) {
            let ix = self
                .details
                .as_ref()
                .and_then(|d| d.files.iter().position(|f| f.path == path));
            if let Some(ix) = ix {
                self.files_scroll
                    .scroll_to_item(ix, ScrollStrategy::Nearest);
                self.select_file(ix, cx);
            }
            return;
        }
        self.show(id, cx);
        self.want_file = Some(path);
    }

    fn select_file(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(change) = self.details.as_ref().and_then(|d| d.files.get(ix)).cloned() else {
            return;
        };
        self.selected_file = Some(ix);
        let repo = self.repo.clone();
        let title = diff_title(&change.path, change.old_path.as_deref());
        let file = (!change.submodule).then(|| PreviewFile {
            repo: repo.clone(),
            path: change.path.clone(),
            versions: preview::commit_versions(&change),
        });
        let task = cx.background_spawn(async move {
            diff::file_diff(&repo, &change).map_err(|e| format!("{e:#}"))
        });
        self._diff_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.diff.update(cx, |d, cx| d.set(title, result, file, cx))
            });
        }));
        cx.notify();
    }

    fn render_header(&self, details: &CommitDetails, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let message = details.message.trim_end();
        let (subject, body) = message
            .split_once('\n')
            .map_or((message, ""), |(s, b)| (s, b.trim()));
        let parents = details
            .parents
            .iter()
            .map(|p| p.to_hex_with_len(8).to_string())
            .collect::<Vec<_>>()
            .join(", ");
        let meta = |label: &'static str, value: String| {
            h_flex()
                .gap_2()
                .child(
                    div()
                        .w(upx(70.))
                        .text_color(theme.muted_foreground)
                        .child(label),
                )
                .child(div().min_w_0().truncate().child(value))
        };
        v_flex()
            .flex_none()
            .gap_1()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .text_sm()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(subject.to_string()),
            )
            .when(!body.is_empty(), |el| {
                el.child(
                    div()
                        .id("commit-body")
                        .w_full()
                        .max_h(upx(96.))
                        .overflow_y_scroll()
                        .text_color(theme.muted_foreground)
                        .child(body.to_string()),
                )
            })
            .child(meta(
                "Author",
                format!("{}  {}", details.author, details.author_date),
            ))
            .when(details.committer != details.author, |el| {
                el.child(meta(
                    "Committer",
                    format!("{}  {}", details.committer, details.committer_date),
                ))
            })
            .child(meta("Commit", details.id.to_string()))
            .when(!parents.is_empty(), |el| el.child(meta("Parents", parents)))
    }

    fn on_files_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keys = &event.keystroke;
        if keys.key == "d"
            && (keys.modifiers.control || keys.modifiers.platform)
            && !keys.modifiers.alt
            && !keys.modifiers.shift
        {
            cx.stop_propagation();
            let file = self
                .selected_file
                .and_then(|ix| self.details.as_ref()?.files.get(ix))
                .filter(|file| !file.submodule);
            if let Some(file) = file {
                cx.emit(CommitPanelEvent::DiffTool(preview::commit_versions(file)));
            }
            return;
        }
        let len = self.details.as_ref().map_or(0, |d| d.files.len());
        let page = nav::page(&self.files_scroll, len);
        let Some(next) = nav::step(&event.keystroke.key, self.selected_file, len, page) else {
            return;
        };
        cx.stop_propagation();
        self.files_scroll
            .scroll_to_item(next, ScrollStrategy::Nearest);
        self.select_file(next, cx);
    }

    fn render_files(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let focused = self.files_focus.is_focused(window);
        let Some(details) = self.details.as_ref() else {
            return Vec::new();
        };
        let panel = cx.entity().downgrade();
        range
            .filter_map(|ix| details.files.get(ix).map(|f| (ix, f)))
            .map(|(ix, file)| {
                let color = match file.kind {
                    ChangeKind::Added => theme.success,
                    ChangeKind::Deleted => theme.danger,
                    ChangeKind::Modified => theme.warning,
                    ChangeKind::Renamed | ChangeKind::Copied => theme.info,
                };
                file_row(
                    ix,
                    file.kind.letter(),
                    color,
                    &file.path,
                    PathLayout::NameFirst,
                    self.selected_file == Some(ix),
                    focused,
                    &theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.select_file(ix, cx)))
                .context_menu({
                    let (repo, path, panel) = (self.repo.clone(), file.path.clone(), panel.clone());
                    let versions = preview::commit_versions(file);
                    let submodule = file.submodule;
                    move |menu, _, _| {
                        let (path, panel) = (path.clone(), panel.clone());
                        let diff_panel = panel.clone();
                        let diff_versions = versions.clone();
                        let diff: Option<DiffTool> = (!submodule).then(|| {
                            Rc::new(move |_: &mut Window, cx: &mut App| {
                                let versions = diff_versions.clone();
                                let _ = diff_panel.update(cx, |_, cx| {
                                    cx.emit(CommitPanelEvent::DiffTool(versions))
                                });
                            }) as DiffTool
                        });
                        file_items(
                            menu,
                            repo.clone(),
                            path.clone(),
                            versions.clone(),
                            move |_, cx| {
                                let path = path.clone();
                                let _ = panel.update(cx, |_, cx| {
                                    cx.emit(CommitPanelEvent::ShowHistory(path))
                                });
                            },
                            diff,
                        )
                    }
                })
                .into_any_element()
            })
            .collect()
    }
}

impl Render for CommitPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let focused = self.frame.contains_focused(window, cx);
        if let Some(err) = self.error.clone() {
            return div()
                .p_4()
                .text_sm()
                .text_color(theme.danger)
                .child(err)
                .into_any_element();
        }
        let Some(details) = self.details.clone() else {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child("Select a commit to see its changes.")
                .into_any_element();
        };
        let file_count = details.files.len();
        let files = uniform_list(
            "files",
            file_count,
            cx.processor(|this, range, window, cx| this.render_files(range, window, cx)),
        )
        .track_scroll(&self.files_scroll)
        .size_full();
        v_flex()
            .size_full()
            .child(self.render_header(&details, cx))
            .child(
                div().flex_1().min_h_0().child(
                    h_resizable("commit-split")
                        .on_resize(prefs::remember(&[("commit_files", 0)]))
                        .child(
                            resizable_panel()
                                .size(prefs::panel_size("commit_files", 320., cx))
                                .fixed()
                                .size_range(px(160.)..px(800.))
                                .child(
                                    v_flex()
                                        .size_full()
                                        .track_focus(&self.files_focus)
                                        .on_key_down(cx.listener(Self::on_files_key_down))
                                        .child(
                                            tint_header(div(), focused, &theme)
                                                .flex_none()
                                                .px_2()
                                                .py_1()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .border_b_1()
                                                .border_color(theme.border)
                                                .child(if file_count == 1 {
                                                    "1 file changed".to_string()
                                                } else {
                                                    format!("{file_count} files changed")
                                                }),
                                        )
                                        .child(div().flex_1().min_h_0().child(files)),
                                ),
                        )
                        .child(resizable_panel().child(self.diff.clone())),
                ),
            )
            .into_any_element()
    }
}

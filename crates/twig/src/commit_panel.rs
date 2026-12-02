//! The panel under the commit list: the selected commit's message, the files
//! it changed, and the diff of the selected file.

use std::ops::Range;
use std::path::PathBuf;

use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use twig_core::diff::{self, ChangeKind, CommitDetails, FileDiff, LineKind};

const ROW_HEIGHT: f32 = 24.;
const DIFF_ROW_HEIGHT: f32 = 20.;

pub struct CommitPanel {
    repo: PathBuf,
    details: Option<CommitDetails>,
    error: Option<SharedString>,
    selected_file: Option<usize>,
    diff: Option<FileDiff>,
    files_scroll: UniformListScrollHandle,
    diff_scroll: UniformListScrollHandle,
    /// The latest load. Replacing it drops, and so cancels, the one before.
    _details_task: Option<Task<()>>,
    _diff_task: Option<Task<()>>,
}

impl CommitPanel {
    pub fn new(repo: PathBuf) -> Self {
        Self {
            repo,
            details: None,
            error: None,
            selected_file: None,
            diff: None,
            files_scroll: UniformListScrollHandle::new(),
            diff_scroll: UniformListScrollHandle::new(),
            _details_task: None,
            _diff_task: None,
        }
    }

    /// Loads commit `id` off the UI thread, then shows its first file.
    pub fn show(&mut self, id: twig_core::ObjectId, cx: &mut Context<Self>) {
        if self.details.as_ref().is_some_and(|d| d.id == id) {
            return;
        }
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
                        this.details = Some(details);
                        this.error = None;
                        this.selected_file = None;
                        this.diff = None;
                        if has_files {
                            this.select_file(0, cx);
                        }
                    }
                    Err(err) => this.error = Some(err.into()),
                }
                cx.notify();
            });
        }));
    }

    fn select_file(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(change) = self.details.as_ref().and_then(|d| d.files.get(ix)).cloned() else {
            return;
        };
        self.selected_file = Some(ix);
        let repo = self.repo.clone();
        let task = cx.background_spawn(async move {
            diff::file_diff(&repo, &change).map_err(|e| format!("{e:#}"))
        });
        self._diff_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(diff) => {
                        this.diff = Some(diff);
                        this.diff_scroll.scroll_to_item(0, ScrollStrategy::Top);
                    }
                    Err(err) => this.error = Some(err.into()),
                }
                cx.notify();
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
                        .w(px(70.))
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
                        .max_h(px(96.))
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

    fn render_files(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let Some(details) = self.details.as_ref() else {
            return Vec::new();
        };
        range
            .filter_map(|ix| details.files.get(ix).map(|f| (ix, f)))
            .map(|(ix, file)| {
                let color = match file.kind {
                    ChangeKind::Added => theme.success,
                    ChangeKind::Deleted => theme.danger,
                    ChangeKind::Modified => theme.warning,
                    ChangeKind::Renamed | ChangeKind::Copied => theme.info,
                };
                let (dir, name) = file
                    .path
                    .rsplit_once('/')
                    .map_or(("", file.path.as_str()), |(d, n)| (d, n));
                let selected = self.selected_file == Some(ix);
                h_flex()
                    .id(ix)
                    .w_full()
                    .h(px(ROW_HEIGHT))
                    .px_2()
                    .gap_2()
                    .text_sm()
                    .when(selected, |el| el.bg(theme.list_active))
                    .when(!selected, |el| el.hover(|s| s.bg(theme.list_hover)))
                    .on_click(cx.listener(move |this, _, _, cx| this.select_file(ix, cx)))
                    .child(
                        div()
                            .flex_none()
                            .w(px(16.))
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(color)
                            .child(file.kind.letter()),
                    )
                    .child(div().flex_none().child(name.to_string()))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(dir.to_string()),
                    )
                    .into_any_element()
            })
            .collect()
    }

    fn render_diff_lines(
        &mut self,
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let Some(FileDiff::Text { lines, .. }) = self.diff.as_ref() else {
            return Vec::new();
        };
        let number = |n: Option<u32>| {
            div()
                .flex_none()
                .w(px(48.))
                .pr_2()
                .text_right()
                .text_color(theme.muted_foreground)
                .child(n.map(|n| n.to_string()).unwrap_or_default())
        };
        range
            .filter_map(|ix| lines.get(ix))
            .map(|line| {
                let (bg, fg) = match line.kind {
                    LineKind::Hunk => (Some(theme.info.opacity(0.08)), theme.info),
                    LineKind::Added => (Some(theme.success.opacity(0.14)), theme.foreground),
                    LineKind::Removed => (Some(theme.danger.opacity(0.14)), theme.foreground),
                    LineKind::Context => (None, theme.foreground),
                };
                let mark = match line.kind {
                    LineKind::Added => "+",
                    LineKind::Removed => "-",
                    _ => " ",
                };
                h_flex()
                    .w_full()
                    .h(px(DIFF_ROW_HEIGHT))
                    .when_some(bg, |el, bg| el.bg(bg))
                    .child(number(line.old_no))
                    .child(number(line.new_no))
                    .child(div().flex_none().w(px(14.)).text_color(fg).child(mark))
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_color(fg)
                            .child(line.text.replace('\t', "    ")),
                    )
                    .into_any_element()
            })
            .collect()
    }

    fn render_diff(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let note = |text: String| {
            div()
                .p_4()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(text)
                .into_any_element()
        };
        match &self.diff {
            None => note(String::new()),
            Some(FileDiff::Binary) => note("Binary file.".into()),
            Some(FileDiff::Submodule) => note("Submodule pointer changed.".into()),
            Some(FileDiff::TooLarge { lines }) => {
                note(format!("Too large to diff here: {lines} lines."))
            }
            Some(FileDiff::Text {
                lines,
                added,
                removed,
            }) => {
                let path = self
                    .selected_file
                    .and_then(|ix| self.details.as_ref()?.files.get(ix))
                    .map(|f| match &f.old_path {
                        Some(old) => format!("{old} → {}", f.path),
                        None => f.path.clone(),
                    })
                    .unwrap_or_default();
                let count = lines.len();
                let stats = format!("+{added}  −{removed}");
                v_flex()
                    .size_full()
                    .child(
                        h_flex()
                            .flex_none()
                            .px_3()
                            .py_1()
                            .gap_3()
                            .text_xs()
                            .border_b_1()
                            .border_color(theme.border)
                            .child(div().min_w_0().truncate().child(path))
                            .child(div().flex_1())
                            .child(div().text_color(theme.muted_foreground).child(stats)),
                    )
                    .child(
                        uniform_list(
                            "diff",
                            count,
                            cx.processor(|this, range, _, cx| this.render_diff_lines(range, cx)),
                        )
                        .track_scroll(&self.diff_scroll)
                        .flex_1()
                        .font_family(theme.mono_font_family.clone())
                        .text_xs(),
                    )
                    .into_any_element()
            }
        }
    }
}

impl Render for CommitPanel {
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
            cx.processor(|this, range, _, cx| this.render_files(range, cx)),
        )
        .track_scroll(&self.files_scroll)
        .size_full();
        let diff = self.render_diff(cx);
        v_flex()
            .size_full()
            .child(self.render_header(&details, cx))
            .child(
                div().flex_1().min_h_0().child(
                    h_resizable("commit-split")
                        .child(
                            resizable_panel()
                                .size(px(320.))
                                .size_range(px(160.)..px(800.))
                                .child(
                                    v_flex()
                                        .size_full()
                                        .child(
                                            div()
                                                .flex_none()
                                                .px_2()
                                                .py_1()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .border_b_1()
                                                .border_color(theme.border)
                                                .child(format!("{file_count} files changed")),
                                        )
                                        .child(div().flex_1().min_h_0().child(files)),
                                ),
                        )
                        .child(resizable_panel().child(diff)),
                ),
            )
            .into_any_element()
    }
}

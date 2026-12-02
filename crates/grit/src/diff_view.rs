//! Pieces shared by the commit details panel and the local changes panel:
//! the diff of one file, and a row in a file list.

use std::ops::Range;

use gpui_kit::component::{ActiveTheme as _, Theme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::zoom::upx;
use grit_core::diff::{FileDiff, LineKind};

const DIFF_ROW_HEIGHT: f32 = 20.;
pub const FILE_ROW_HEIGHT: f32 = 24.;

/// Shows one file's diff, or a note when there is no text to show.
pub struct DiffView {
    title: SharedString,
    diff: Option<FileDiff>,
    error: Option<SharedString>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
}

impl DiffView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            title: SharedString::default(),
            diff: None,
            error: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
        }
    }

    /// Arrow keys scroll the diff while it has the focus (after a click in it).
    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(FileDiff::Text { lines, .. }) = &self.diff else {
            return;
        };
        let last = lines.len().saturating_sub(1);
        let offset = self.scroll.0.borrow().base_handle.offset().y;
        let top = (f32::from(-offset) / f32::from(upx(DIFF_ROW_HEIGHT)))
            .round()
            .max(0.) as usize;
        let next = match event.keystroke.key.as_str() {
            "up" => top.saturating_sub(1),
            "down" => (top + 1).min(last),
            "pageup" => top.saturating_sub(20),
            "pagedown" => (top + 20).min(last),
            "home" => 0,
            "end" => last,
            _ => return,
        };
        cx.stop_propagation();
        self.scroll.scroll_to_item_strict(next, ScrollStrategy::Top);
        cx.notify();
    }

    pub fn set(
        &mut self,
        title: impl Into<SharedString>,
        diff: Result<FileDiff, String>,
        cx: &mut Context<Self>,
    ) {
        self.title = title.into();
        match diff {
            Ok(diff) => {
                self.diff = Some(diff);
                self.error = None;
            }
            Err(err) => {
                self.diff = None;
                self.error = Some(err.into());
            }
        }
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.title = SharedString::default();
        self.diff = None;
        self.error = None;
        cx.notify();
    }

    fn render_lines(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let Some(FileDiff::Text { lines, .. }) = self.diff.as_ref() else {
            return Vec::new();
        };
        let number = |n: Option<u32>| {
            div()
                .flex_none()
                .w(upx(48.))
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
                    .h(upx(DIFF_ROW_HEIGHT))
                    .when_some(bg, |el, bg| el.bg(bg))
                    .child(number(line.old_no))
                    .child(number(line.new_no))
                    .child(div().flex_none().w(upx(14.)).text_color(fg).child(mark))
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
}

impl Render for DiffView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let note = |text: String, color: Hsla| {
            div()
                .p_4()
                .text_sm()
                .text_color(color)
                .child(text)
                .into_any_element()
        };
        let body = match (&self.error, &self.diff) {
            (Some(err), _) => note(err.to_string(), theme.danger),
            (None, None) => note(String::new(), theme.muted_foreground),
            (None, Some(FileDiff::Binary)) => note("Binary file.".into(), theme.muted_foreground),
            (None, Some(FileDiff::Submodule)) => {
                note("Submodule or nested repo.".into(), theme.muted_foreground)
            }
            (None, Some(FileDiff::TooLarge { lines })) => note(
                format!("Too large to diff here: {lines} lines."),
                theme.muted_foreground,
            ),
            (None, Some(FileDiff::Text { lines, .. })) if lines.is_empty() => {
                note("No changes in the text.".into(), theme.muted_foreground)
            }
            (None, Some(FileDiff::Text { lines, .. })) => uniform_list(
                "diff",
                lines.len(),
                cx.processor(|this, range, _, cx| this.render_lines(range, cx)),
            )
            .track_scroll(&self.scroll)
            .flex_1()
            .font_family(theme.mono_font_family.clone())
            .text_xs()
            .into_any_element(),
        };
        let stats = match &self.diff {
            Some(FileDiff::Text { added, removed, .. }) => format!("+{added}  −{removed}"),
            _ => String::new(),
        };
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .when(!self.title.is_empty(), |el| {
                el.child(
                    h_flex()
                        .flex_none()
                        .px_3()
                        .py_1()
                        .gap_3()
                        .text_xs()
                        .border_b_1()
                        .border_color(theme.border)
                        .child(div().min_w_0().truncate().child(self.title.clone()))
                        .child(div().flex_1())
                        .child(div().text_color(theme.muted_foreground).child(stats)),
                )
            })
            .child(body)
    }
}

/// A file list row: a coloured state letter, the file name, then its folder in grey.
pub fn file_row(
    id: impl Into<ElementId>,
    letter: &'static str,
    color: Hsla,
    path: &str,
    selected: bool,
    focused: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let (dir, name) = path.rsplit_once('/').map_or(("", path), |(d, n)| (d, n));
    h_flex()
        .id(id)
        .w_full()
        .h(upx(FILE_ROW_HEIGHT))
        .px_2()
        .gap_2()
        .text_sm()
        .when(selected, |el| el.bg(selection_color(focused, theme)))
        .when(!selected, |el| el.hover(|s| s.bg(theme.list_hover)))
        .child(
            div()
                .flex_none()
                .w(upx(16.))
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(color)
                .child(letter),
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
}

/// A selected row: full colour in the list that has the keys, faint elsewhere.
pub fn selection_color(focused: bool, theme: &Theme) -> Hsla {
    if focused {
        theme.list_active
    } else {
        theme.list_active.opacity(0.45)
    }
}

/// The title over a diff: the path, with the old path first for a rename.
pub fn diff_title(path: &str, old_path: Option<&str>) -> String {
    match old_path {
        Some(old) => format!("{old} → {path}"),
        None => path.to_string(),
    }
}

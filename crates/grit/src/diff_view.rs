//! Pieces shared by the commit details panel and the local changes panel:
//! the diff of one file, or a preview of it, and a row in a file list.

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Selectable as _, Sizable as _, Theme, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::nav;
use crate::prefs;
use crate::zoom::upx;
use grit_core::diff::{FileDiff, LineKind};
use grit_core::inline_svg;
use grit_core::patch::PartAction;
use grit_core::preview::{self, Kind, Version, Versions};

const DIFF_ROW_HEIGHT: f32 = 20.;
pub const FILE_ROW_HEIGHT: f32 = 24.;
/// The long side of a system thumbnail, in pixels.
const THUMBNAIL_SIZE: u32 = 512;

/// A file the pane can preview: the repo it is in, its path, and where its
/// two versions are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewFile {
    pub repo: PathBuf,
    pub path: String,
    pub versions: Versions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Diff,
    Preview,
}

/// A loaded preview.
enum Preview {
    Loading,
    Failed(SharedString),
    /// Markdown or HTML, drawn as a page.
    Page {
        kind: Kind,
        text: SharedString,
        /// Said over the page, such as that the file was deleted.
        note: Option<SharedString>,
    },
    /// Images or thumbnails, the version before beside the one after.
    Sides {
        before: Option<Side>,
        after: Option<Side>,
    },
}

/// One version of a picture or other file.
struct Side {
    image: Option<Arc<Image>>,
    /// Dimensions, size and type, or why there is no picture.
    info: SharedString,
}

/// Which side of the local changes a diff shows, when its hunks and lines
/// can be staged, unstaged or discarded on their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parts {
    Unstaged,
    Staged,
}

pub enum DiffEvent {
    /// Stage, unstage or discard `lines` (indexes into the lines of `diff`,
    /// the diff they were picked from). `hunk` says they are a whole hunk.
    Apply {
        action: PartAction,
        diff: FileDiff,
        lines: BTreeSet<usize>,
        hunk: bool,
    },
}

/// Shows one file's diff, or a preview of it, or a note when there is no text to show.
pub struct DiffView {
    title: SharedString,
    diff: Option<FileDiff>,
    error: Option<SharedString>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    file: Option<PreviewFile>,
    kind: Kind,
    /// The Diff / Preview switch shows: the file is Markdown, HTML, an image,
    /// a document, or binary.
    can_preview: bool,
    mode: Mode,
    preview: Preview,
    _preview_task: Option<Task<()>>,
    /// Set when hunks and lines can be picked and staged on their own.
    parts: Option<Parts>,
    /// The picked lines: indexes of added and removed lines.
    picked: BTreeSet<usize>,
    /// Where a Shift-click range starts.
    anchor: Option<usize>,
}

impl EventEmitter<DiffEvent> for DiffView {}

impl DiffView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            title: SharedString::default(),
            diff: None,
            error: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            file: None,
            kind: Kind::Other,
            can_preview: false,
            mode: Mode::Diff,
            preview: Preview::Loading,
            _preview_task: None,
            parts: None,
            picked: BTreeSet::new(),
            anchor: None,
        }
    }

    /// Arrow keys scroll the diff while it has the focus (after a click in it).
    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.mode == Mode::Preview {
            return;
        }
        let Some(FileDiff::Text { lines, .. }) = &self.diff else {
            return;
        };
        if event.keystroke.key == "escape" && !self.picked.is_empty() {
            cx.stop_propagation();
            self.picked.clear();
            cx.notify();
            return;
        }
        let len = lines.len();
        let offset = self.scroll.0.borrow().base_handle.offset().y;
        let top = (f32::from(-offset) / f32::from(upx(DIFF_ROW_HEIGHT)))
            .round()
            .max(0.) as usize;
        let page = nav::page(&self.scroll, len);
        let Some(next) = nav::step(&event.keystroke.key, Some(top), len, page) else {
            return;
        };
        cx.stop_propagation();
        self.scroll.scroll_to_item_strict(next, ScrollStrategy::Top);
        cx.notify();
    }

    /// Shows `diff`, and offers a preview of `file` when it has one.
    pub fn set(
        &mut self,
        title: impl Into<SharedString>,
        diff: Result<FileDiff, String>,
        file: Option<PreviewFile>,
        cx: &mut Context<Self>,
    ) {
        let title = title.into();
        if file.is_some() && file == self.file && title == self.title {
            self.update(diff, cx);
            return;
        }
        // The same file again, such as after staging part of it: stay where the user was.
        let same_file = title == self.title;
        self.title = title;
        self.parts = None;
        self.picked.clear();
        self.anchor = None;
        let binary = matches!(diff, Ok(FileDiff::Binary));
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
        self.kind = file.as_ref().map_or(Kind::Other, |f| Kind::of(&f.path));
        self.can_preview = file.is_some() && (self.kind != Kind::Other || binary);
        self.file = file;
        self.preview = Preview::Loading;
        self._preview_task = None;
        self.mode = if self.can_preview && prefers_preview(self.kind, cx) {
            Mode::Preview
        } else {
            Mode::Diff
        };
        if self.mode == Mode::Preview {
            self.load_preview(cx);
        }
        if !same_file {
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        cx.notify();
    }

    /// Lets the hunks and lines of the diff just [`set`](Self::set) be
    /// staged, unstaged or discarded on their own.
    pub fn allow_parts(&mut self, parts: Option<Parts>, cx: &mut Context<Self>) {
        self.parts = parts;
        cx.notify();
    }

    /// A click on a line: picks it alone, adds or removes it with Ctrl or
    /// Cmd, or picks the changed lines from the last click with Shift. A
    /// click on a line that did not change drops the picks.
    fn click_line(&mut self, ix: usize, modifiers: Modifiers, cx: &mut Context<Self>) {
        let Some(FileDiff::Text { lines, .. }) = &self.diff else {
            return;
        };
        let changed = |i: usize| {
            lines
                .get(i)
                .is_some_and(|l| matches!(l.kind, LineKind::Added | LineKind::Removed))
        };
        if !changed(ix) {
            self.picked.clear();
            self.anchor = None;
        } else if modifiers.shift
            && let Some(anchor) = self.anchor
        {
            self.picked = (anchor.min(ix)..=anchor.max(ix))
                .filter(|&i| changed(i))
                .collect();
        } else if modifiers.control || modifiers.platform {
            if !self.picked.remove(&ix) {
                self.picked.insert(ix);
            }
            self.anchor = Some(ix);
        } else {
            if self.picked.len() == 1 && self.picked.contains(&ix) {
                self.picked.clear();
            } else {
                self.picked = BTreeSet::from([ix]);
            }
            self.anchor = Some(ix);
        }
        cx.notify();
    }

    /// The same file read again, as when it changed on disk: keep the scroll
    /// and the Diff / Preview choice, and redraw only when something changed.
    fn update(&mut self, diff: Result<FileDiff, String>, cx: &mut Context<Self>) {
        let (diff, error) = match diff {
            Ok(diff) => (Some(diff), None),
            Err(err) => (None, Some(SharedString::from(err))),
        };
        // A binary file's diff says nothing about its content.
        let binary = matches!(diff, Some(FileDiff::Binary));
        if diff == self.diff && error == self.error && !binary {
            return;
        }
        self.diff = diff;
        self.error = error;
        // The picked lines were rows of the old diff.
        self.picked.clear();
        self.anchor = None;
        if self.mode == Mode::Preview {
            // The old preview stays until the new one is ready.
            self.load_preview(cx);
        }
        cx.notify();
    }

    /// Asks for `action` on the picked lines, or on the hunk whose header is
    /// at `hunk`.
    fn apply(&mut self, action: PartAction, hunk: Option<usize>, cx: &mut Context<Self>) {
        let Some(diff @ FileDiff::Text { lines, .. }) = &self.diff else {
            return;
        };
        let picked: BTreeSet<usize> = match hunk {
            Some(header) => lines
                .iter()
                .enumerate()
                .skip(header + 1)
                .take_while(|(_, l)| l.kind != LineKind::Hunk)
                .filter(|(_, l)| matches!(l.kind, LineKind::Added | LineKind::Removed))
                .map(|(i, _)| i)
                .collect(),
            None => self.picked.clone(),
        };
        if picked.is_empty() {
            return;
        }
        cx.emit(DiffEvent::Apply {
            action,
            diff: diff.clone(),
            lines: picked,
            hunk: hunk.is_some(),
        });
    }

    /// The buttons for what can be done with a hunk or the picked lines.
    fn part_buttons(
        &self,
        id: impl Into<ElementId>,
        noun: &str,
        hunk: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<Button> {
        let id: ElementId = id.into();
        let actions: &[(PartAction, &str)] = match self.parts {
            Some(Parts::Unstaged) => &[
                (PartAction::Stage, "Stage"),
                (PartAction::Discard, "Discard"),
            ],
            Some(Parts::Staged) => &[(PartAction::Unstage, "Unstage")],
            None => &[],
        };
        actions
            .iter()
            .map(|&(action, verb)| {
                let button = Button::new(ElementId::NamedChild(
                    std::sync::Arc::new(id.clone()),
                    SharedString::from(verb),
                ))
                .label(format!("{verb} {noun}"))
                .xsmall()
                .on_click(cx.listener(move |this, _, _, cx| this.apply(action, hunk, cx)));
                if action == PartAction::Discard {
                    button.ghost()
                } else {
                    button.outline()
                }
            })
            .collect()
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.title = SharedString::default();
        self.diff = None;
        self.error = None;
        self.file = None;
        self.can_preview = false;
        self.mode = Mode::Diff;
        self.preview = Preview::Loading;
        self._preview_task = None;
        cx.notify();
    }

    /// Switches between the diff and the preview, and keeps the pick for
    /// files of this kind.
    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        let key = self.kind.key();
        let _ = prefs::update(cx, |s| {
            s.preview.insert(key.into(), mode == Mode::Preview);
        });
        if mode == Mode::Preview
            && matches!(self.preview, Preview::Loading)
            && self._preview_task.is_none()
        {
            self.load_preview(cx);
        }
        cx.notify();
    }

    /// Reads the versions the preview needs off the UI thread.
    fn load_preview(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.file.clone() else {
            return;
        };
        let kind = self.kind;
        let dark = cx.theme().is_dark();
        let task = cx.background_spawn(async move { load_preview(&file, kind, dark) });
        self._preview_task = Some(cx.spawn(async move |this, cx| {
            let preview = task.await;
            let _ = this.update(cx, |this, cx| {
                this.preview = preview;
                cx.notify();
            });
        }));
    }

    fn render_lines(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let Some(FileDiff::Text { lines, .. }) = self.diff.as_ref() else {
            return Vec::new();
        };
        let headers: Vec<usize> = range
            .clone()
            .filter(|&ix| lines.get(ix).is_some_and(|l| l.kind == LineKind::Hunk))
            .collect();
        let mut hunk_buttons: Vec<(usize, Vec<Button>)> = headers
            .into_iter()
            .map(|ix| (ix, self.part_buttons(("hunk", ix), "hunk", Some(ix), cx)))
            .collect();
        hunk_buttons.reverse();
        let Some(FileDiff::Text { lines, .. }) = self.diff.as_ref() else {
            return Vec::new();
        };
        let parts = self.parts.is_some();
        let picked = &self.picked;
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
            .filter_map(|ix| lines.get(ix).map(|line| (ix, line)))
            .map(|(ix, line)| {
                let (bg, fg) = match line.kind {
                    LineKind::Hunk => (Some(theme.info.opacity(0.08)), theme.info),
                    LineKind::Added => (Some(theme.success.opacity(0.14)), theme.foreground),
                    LineKind::Removed => (Some(theme.danger.opacity(0.14)), theme.foreground),
                    LineKind::Context => (None, theme.foreground),
                };
                let bg = if picked.contains(&ix) {
                    Some(selection_color(true, &theme))
                } else {
                    bg
                };
                let buttons = match hunk_buttons.last() {
                    Some((at, _)) if *at == ix => hunk_buttons.pop().map(|(_, b)| b),
                    _ => None,
                };
                let mark = match line.kind {
                    LineKind::Added => "+",
                    LineKind::Removed => "-",
                    _ => " ",
                };
                h_flex()
                    .id(("diff-line", ix))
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
                    .when_some(buttons, |el, buttons| {
                        el.child(div().flex_1())
                            .child(h_flex().flex_none().gap_1().px_2().children(buttons))
                    })
                    .when(parts && line.kind != LineKind::Hunk, |el| {
                        el.on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                            this.click_line(ix, event.modifiers(), cx)
                        }))
                    })
                    .into_any_element()
            })
            .collect()
    }

    fn render_diff(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        match (&self.error, &self.diff) {
            (Some(err), _) => note(err.to_string(), theme.danger),
            (None, None) => note(String::new(), theme.muted_foreground),
            (None, Some(FileDiff::Binary)) => note("Binary file.".into(), theme.muted_foreground),
            (None, Some(FileDiff::Submodule)) => {
                note("Submodule or nested repo.".into(), theme.muted_foreground)
            }
            (None, Some(FileDiff::TooLarge(size))) => note(
                format!("Too large to diff here: {size}."),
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
        }
    }

    fn render_preview(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        match &self.preview {
            Preview::Loading => note("Loading the preview…".into(), theme.muted_foreground),
            Preview::Failed(err) => note(err.to_string(), theme.danger),
            Preview::Page { kind, text, note } => {
                let id = SharedString::from(format!("preview-{}", self.title));
                let mut page = match kind {
                    Kind::Html => TextView::html(id, text.clone()),
                    _ => TextView::markdown(id, text.clone()),
                };
                // Pictures the page names by a relative path come from the
                // work folder, beside the file. A data URL keeps the default
                // handling, which a custom source would replace.
                if let Some(file) = &self.file
                    && !text.contains("data:image")
                {
                    let base = preview::work_file(
                        &file.repo,
                        file.path.rsplit_once('/').map_or("", |(dir, _)| dir),
                    );
                    page = page.image_source(move |uri| {
                        let url: &str = uri.as_ref();
                        if url.contains("://") {
                            ImageSource::from(uri.clone())
                        } else if Path::new(url).is_absolute() {
                            // An inline drawing, written out by `inline_svg`.
                            ImageSource::from(PathBuf::from(url))
                        } else {
                            ImageSource::from(preview::work_file(&base, url))
                        }
                    });
                }
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .when_some(note.clone(), |el, text| {
                        el.child(
                            div()
                                .flex_none()
                                .px_4()
                                .py_1()
                                .text_xs()
                                .bg(theme.danger.opacity(0.1))
                                .text_color(theme.danger)
                                .child(text),
                        )
                    })
                    .child(
                        div().flex_1().min_h_0().child(
                            page.selectable(true)
                                .scrollable(true)
                                .size_full()
                                .px_4()
                                .py_2(),
                        ),
                    )
                    .into_any_element()
            }
            Preview::Sides { before, after } => {
                let side = |label: &'static str, side: &Side, color: Hsla| {
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .gap_1()
                        .p_2()
                        .child(
                            h_flex()
                                .flex_none()
                                .gap_2()
                                .text_xs()
                                .child(
                                    div()
                                        .px_1p5()
                                        .rounded_sm()
                                        .bg(color.opacity(0.15))
                                        .text_color(color)
                                        .child(label),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(theme.muted_foreground)
                                        .child(side.info.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_md()
                                .border_1()
                                .border_color(theme.border)
                                .bg(theme.muted.opacity(0.4))
                                .p_2()
                                .child(match &side.image {
                                    Some(image) => img(image.clone())
                                        .size_full()
                                        .object_fit(ObjectFit::ScaleDown)
                                        .into_any_element(),
                                    None => div()
                                        .text_sm()
                                        .text_color(theme.muted_foreground)
                                        .child("No preview")
                                        .into_any_element(),
                                }),
                        )
                };
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .when_some(before.as_ref(), |el, s| {
                        el.child(side("Before", s, theme.danger))
                    })
                    .when_some(after.as_ref(), |el, s| {
                        el.child(side("After", s, theme.success))
                    })
                    .into_any_element()
            }
        }
    }
}

impl Render for DiffView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let body = match self.mode {
            Mode::Diff => self.render_diff(cx),
            Mode::Preview => self.render_preview(cx),
        };
        let stats = match (&self.diff, self.mode) {
            // A whole file, as the Files tab shows it: how long it is.
            (Some(FileDiff::Text { lines, .. }), Mode::Diff)
                if !lines.is_empty() && lines.iter().all(|l| l.kind == LineKind::Context) =>
            {
                match lines.len() {
                    1 => "1 line".to_string(),
                    n => format!("{n} lines"),
                }
            }
            (Some(FileDiff::Text { added, removed, .. }), Mode::Diff) => {
                format!("+{added}  −{removed}")
            }
            _ => String::new(),
        };
        let switch = self.can_preview.then(|| {
            ButtonGroup::new("diff-mode")
                .outline()
                .small()
                .child(
                    Button::new("mode-diff")
                        .label("Diff")
                        .selected(self.mode == Mode::Diff),
                )
                .child(
                    Button::new("mode-preview")
                        .label("Preview")
                        .selected(self.mode == Mode::Preview),
                )
                .on_click(cx.listener(|this, clicks: &Vec<usize>, _, cx| {
                    let mode = if clicks.contains(&1) {
                        Mode::Preview
                    } else {
                        Mode::Diff
                    };
                    this.set_mode(mode, cx);
                }))
        });
        let picked = self.picked.len();
        let line_buttons = if picked > 0 && self.mode == Mode::Diff {
            let noun = if picked == 1 {
                "line".to_string()
            } else {
                format!("{picked} lines")
            };
            self.part_buttons("lines", &noun, None, cx)
        } else {
            Vec::new()
        };
        let open = self.file.clone().map(|file| {
            Button::new("open-file")
                .icon(Icon::empty().path("icons/external-link.svg"))
                .ghost()
                .small()
                .tooltip("Open in its app")
                .on_click(move |_, _, cx| open_file(file.repo.clone(), file.versions.clone(), cx))
        });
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
                        .children(line_buttons)
                        .child(div().text_color(theme.muted_foreground).child(stats))
                        .children(switch)
                        .children(open),
                )
            })
            .child(body)
    }
}

fn note(text: String, color: Hsla) -> AnyElement {
    div()
        .p_4()
        .text_sm()
        .text_color(color)
        .child(text)
        .into_any_element()
}

/// Whether files of `kind` open on Preview: as the user last picked, else
/// Preview for pictures and binary files and Diff for pages.
fn prefers_preview(kind: Kind, cx: &App) -> bool {
    prefs::get(cx)
        .preview
        .get(kind.key())
        .copied()
        .unwrap_or(!matches!(kind, Kind::Markdown | Kind::Html))
}

/// Reads what the preview of `file` shows. Runs off the UI thread. `dark`
/// picks the colours of an HTML page's drawings.
fn load_preview(file: &PreviewFile, kind: Kind, dark: bool) -> Preview {
    let repo = file.repo.as_path();
    let Versions { before, after } = &file.versions;
    match kind {
        Kind::Markdown | Kind::Html => {
            let (version, note) = match (after, before) {
                (Some(after), _) => (after, None),
                (None, Some(before)) => {
                    (before, Some("Deleted. This is the version before.".into()))
                }
                (None, None) => return Preview::Failed("Nothing to preview.".into()),
            };
            match preview::read(repo, version) {
                Ok(data) => {
                    let mut text = String::from_utf8_lossy(&data).into_owned();
                    // The page view draws pictures only from <img>. A page
                    // with data URLs keeps the default image handling (see
                    // `render_preview`), which cannot load these files.
                    if kind == Kind::Html && !text.contains("data:image") {
                        text = inline_svg::lift(&text, dark);
                    }
                    Preview::Page {
                        kind,
                        text: text.into(),
                        note,
                    }
                }
                Err(err) => Preview::Failed(format!("{err:#}").into()),
            }
        }
        Kind::Image => Preview::Sides {
            before: before.as_ref().map(|v| picture(repo, v)),
            after: after.as_ref().map(|v| picture(repo, v)),
        },
        Kind::Document | Kind::Other => Preview::Sides {
            before: before.as_ref().map(|v| thumbnail(repo, v)),
            after: after.as_ref().map(|v| thumbnail(repo, v)),
        },
    }
}

/// An image file, with its dimensions and size.
fn picture(repo: &Path, version: &Version) -> Side {
    let data = match preview::read(repo, version) {
        Ok(data) => data,
        Err(err) => return failed_side(err),
    };
    let size = preview::human_size(data.len() as u64);
    let ext = extension(version.path());
    let info = if ext == "svg" {
        format!("SVG · {size}")
    } else {
        match image::ImageReader::new(std::io::Cursor::new(&data))
            .with_guessed_format()
            .ok()
            .and_then(|r| r.into_dimensions().ok())
        {
            Some((w, h)) => format!("{w} × {h} · {size}"),
            None => size,
        }
    };
    let format = match ext.as_str() {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "gif" => ImageFormat::Gif,
        "webp" => ImageFormat::Webp,
        "bmp" => ImageFormat::Bmp,
        "svg" => ImageFormat::Svg,
        "tif" | "tiff" => ImageFormat::Tiff,
        _ => ImageFormat::Ico,
    };
    Side {
        image: Some(Arc::new(Image::from_bytes(format, data))),
        info: info.into(),
    }
}

/// The system's thumbnail of any other file, with its size and type.
fn thumbnail(repo: &Path, version: &Version) -> Side {
    let file = match preview::on_disk(repo, version) {
        Ok(file) => file,
        Err(err) => return failed_side(err),
    };
    let size = std::fs::metadata(&file).map_or(0, |m| m.len());
    let ext = extension(version.path());
    let kind = if ext.is_empty() {
        "File".to_string()
    } else {
        format!("{} file", ext.to_uppercase())
    };
    let info = format!("{kind} · {}", preview::human_size(size));
    match preview::thumbnail(&file, THUMBNAIL_SIZE) {
        Ok(Some(thumb)) => Side {
            image: Some(Arc::new(Image::from_bytes(ImageFormat::Png, thumb.png))),
            info: if thumb.icon {
                format!("{info} · no thumbnail").into()
            } else {
                info.into()
            },
        },
        _ => Side {
            image: None,
            info: info.into(),
        },
    }
}

fn failed_side(err: anyhow::Error) -> Side {
    Side {
        image: None,
        info: format!("{err:#}").into(),
    }
}

fn extension(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default()
}

/// Opens a file in the app the system picks for it. A file in the work
/// folder opens there; an older version opens from a copy in the temp folder.
pub fn open_file(repo: PathBuf, versions: Versions, cx: &mut App) {
    let task = cx.background_spawn(async move {
        let version = versions.after.or(versions.before)?;
        if let Version::Index(path) = &version {
            let file = preview::work_file(&repo, path);
            if file.exists() {
                return Some(file);
            }
        }
        preview::on_disk(&repo, &version).ok()
    });
    cx.spawn(async move |cx| {
        if let Some(file) = task.await {
            cx.update(|cx| cx.open_with_system(&file));
        }
    })
    .detach();
}

/// How a [`file_row`] shows the file's path.
#[derive(Clone, Copy, PartialEq)]
pub enum PathLayout {
    /// The file name, then its folder in grey.
    NameFirst,
    /// The whole path as it reads. A path too long for the row loses its
    /// start, so the name shows.
    Whole,
}

/// A file list row: a coloured state letter, then the path in `layout`.
#[allow(clippy::too_many_arguments)]
pub fn file_row(
    id: impl Into<ElementId>,
    letter: &'static str,
    color: Hsla,
    path: &str,
    layout: PathLayout,
    selected: bool,
    focused: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let (dir, name) = path.rsplit_once('/').map_or(("", path), |(d, n)| (d, n));
    let row = h_flex()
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
        );
    match layout {
        PathLayout::NameFirst => row.child(div().flex_none().child(name.to_string())).child(
            div()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(dir.to_string()),
        ),
        PathLayout::Whole => row.child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis_start()
                .child(path.to_string()),
        ),
    }
}

/// A selected row: blue in the list that has the keys, grey elsewhere, as
/// Finder, Fork and VS Code show which list has them. The theme's blue, not
/// its selection colour, which some themes make too pale to tell apart.
pub fn selection_color(focused: bool, theme: &Theme) -> Hsla {
    if focused {
        theme.blue.opacity(0.28)
    } else {
        theme.muted
    }
}

/// Tints a panel's header, and darkens its text, while the panel has the keys.
pub fn tint_header<E: Styled>(el: E, focused: bool, theme: &Theme) -> E {
    if focused {
        el.bg(theme.blue.opacity(0.12)).text_color(theme.foreground)
    } else {
        el
    }
}

/// A tree row's selection in the colours of [`selection_color`]. The tree
/// paints its own selection one way whatever has the keys, so this covers
/// it. Goes first among the row's children, so the row's content draws over it.
///
/// The row's children sit inside its padding, so this reaches out past it to
/// the row's edges: `indent` on the left, and the row's own padding (`px_3`
/// and `py_1`) on the other sides.
pub fn tree_selection(selected: bool, focused: bool, indent: Pixels, theme: &Theme) -> Option<Div> {
    selected.then(|| {
        div()
            .absolute()
            .left(-indent)
            .right(rems(-0.75))
            .top(rems(-0.25))
            .bottom(rems(-0.25))
            .bg(theme.background)
            .child(div().size_full().bg(selection_color(focused, theme)))
    })
}

/// The title over a diff: the path, with the old path first for a rename.
pub fn diff_title(path: &str, old_path: Option<&str>) -> String {
    match old_path {
        Some(old) => format!("{old} → {path}"),
        None => path.to_string(),
    }
}

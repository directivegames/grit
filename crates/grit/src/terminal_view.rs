//! A terminal in the repo's folder, under the repo view: the user's shell on
//! a pseudo-terminal (ConPTY on Windows), drawn as rows of monospace cells.

use std::cell::Cell as Shared;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions as _, Scroll};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Rgb};
use futures::StreamExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::*;

use dg_ui::zoom::upx;

const FONT_SIZE: f32 = 13.;
const LINE_HEIGHT: f32 = 18.;
const PADDING: f32 = 6.;

pub enum TerminalEvent {
    /// The close button: hide the terminal.
    Close,
}

/// Forwards the terminal's events to the UI thread.
#[derive(Clone)]
struct Listener(futures::channel::mpsc::UnboundedSender<TermEvent>);

impl EventListener for Listener {
    fn send_event(&self, event: TermEvent) {
        let _ = self.0.unbounded_send(event);
    }
}

/// A running shell.
struct Session {
    term: Arc<FairMutex<Term<Listener>>>,
    sender: EventLoopSender,
    /// Columns and lines the shell was last told about.
    size: Rc<Shared<(u16, u16)>>,
    _events: Task<()>,
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.sender.send(Msg::Shutdown);
    }
}

pub struct TerminalView {
    /// The panel's frame in the repo view: the keys are somewhere in the
    /// panel while it holds them, and the panel's header is tinted.
    pub frame: FocusHandle,
    dir: PathBuf,
    session: Option<Session>,
    error: Option<SharedString>,
    exited: bool,
    focus: FocusHandle,
    /// Text an input method is composing, not yet sent.
    marked: Option<String>,
    /// Width of one cell at the last draw, for placing the input method's window.
    cell_width: Pixels,
}

impl EventEmitter<TerminalEvent> for TerminalView {}

impl TerminalView {
    pub fn new(dir: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            dir,
            session: None,
            error: None,
            exited: false,
            focus: cx.focus_handle(),
            frame: cx.focus_handle(),
            marked: None,
            cell_width: px(8.),
        };
        this.start(cx);
        this
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    /// Starts the shell, or starts it again after it exited.
    fn start(&mut self, cx: &mut Context<Self>) {
        self.session = None;
        self.exited = false;
        match self.spawn(cx) {
            Ok(session) => {
                self.session = Some(session);
                self.error = None;
            }
            Err(err) => self.error = Some(format!("Cannot start the shell: {err:#}").into()),
        }
        cx.notify();
    }

    fn spawn(&mut self, cx: &mut Context<Self>) -> anyhow::Result<Session> {
        let (cols, lines) = (80u16, 24u16);
        let options = tty::Options {
            shell: shell(),
            working_directory: Some(self.dir.clone()),
            drain_on_exit: false,
            env: [
                ("TERM".to_string(), "xterm-256color".to_string()),
                ("COLORTERM".to_string(), "truecolor".to_string()),
            ]
            .into(),
            #[cfg(windows)]
            escape_args: true,
        };
        let pty = tty::new(&options, window_size(cols, lines), 0)?;
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        let listener = Listener(tx);
        let config = Config {
            scrolling_history: 10_000,
            ..Config::default()
        };
        let term = Arc::new(FairMutex::new(Term::new(
            config,
            &TermSize::new(cols as usize, lines as usize),
            listener.clone(),
        )));
        let event_loop = EventLoop::new(term.clone(), listener, pty, false, false)?;
        let sender = event_loop.channel();
        event_loop.spawn();

        let reply = sender.clone();
        let reply_term = term.clone();
        let events = cx.spawn(async move |this, cx| {
            let mut batches = rx.by_ref().ready_chunks(64);
            while let Some(batch) = batches.next().await {
                let alive = this.update(cx, |this, cx| {
                    for event in batch {
                        match event {
                            TermEvent::PtyWrite(text) => {
                                let _ = reply.send(Msg::Input(text.into_bytes().into()));
                            }
                            TermEvent::ClipboardStore(_, text) => {
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                            }
                            TermEvent::ClipboardLoad(_, format) => {
                                let text = cx
                                    .read_from_clipboard()
                                    .and_then(|item| item.text())
                                    .unwrap_or_default();
                                let _ = reply.send(Msg::Input(format(&text).into_bytes().into()));
                            }
                            TermEvent::TextAreaSizeRequest(format) => {
                                let (cols, lines) = {
                                    let term = reply_term.lock();
                                    (term.columns() as u16, term.screen_lines() as u16)
                                };
                                let text = format(window_size(cols, lines));
                                let _ = reply.send(Msg::Input(text.into_bytes().into()));
                            }
                            TermEvent::ColorRequest(index, format) => {
                                let rgb = reply_term.lock().colors()[index]
                                    .unwrap_or_else(|| default_rgb(index, cx.theme().is_dark()));
                                let _ = reply.send(Msg::Input(format(rgb).into_bytes().into()));
                            }
                            TermEvent::Exit | TermEvent::ChildExit(_) => this.exited = true,
                            _ => {}
                        }
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
            }
        });
        Ok(Session {
            term,
            sender,
            size: Rc::new(Shared::new((cols, lines))),
            _events: events,
        })
    }

    fn write(&self, bytes: Vec<u8>) {
        if let Some(session) = &self.session {
            let _ = session.sender.send(Msg::Input(bytes.into()));
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keys = &event.keystroke;
        // Typed text arrives through the input handler, input methods included.
        // Leave those keys alone: on Windows a key whose event is stopped never
        // becomes a character, so the shell would get nothing.
        if is_typed_text(keys) && !self.exited {
            return;
        }
        cx.stop_propagation();
        if self.exited {
            if keys.key == "enter" {
                self.start(cx);
            }
            return;
        }
        let Some(session) = &self.session else { return };
        let mode = *session.term.lock().mode();
        let paste = (keys.key == "v" && keys.modifiers.control && keys.modifiers.shift)
            || (keys.key == "insert" && keys.modifiers.shift)
            || (keys.key == "v" && keys.modifiers.platform);
        if paste {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                self.paste_text(&text, mode);
            }
            return;
        }
        if let Some(bytes) = key_bytes(keys, mode.contains(TermMode::APP_CURSOR)) {
            // Typing goes back to the bottom, as in other terminals.
            session.term.lock().scroll_display(Scroll::Bottom);
            self.write(bytes);
        }
    }

    /// Sends typed text, scrolled back to the bottom as other terminals do.
    fn type_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.marked = None;
        if self.exited || text.is_empty() {
            return;
        }
        if let Some(session) = &self.session {
            session.term.lock().scroll_display(Scroll::Bottom);
        }
        self.write(text.as_bytes().to_vec());
        cx.notify();
    }

    fn paste_text(&self, text: &str, mode: TermMode) {
        // A shell reads a newline in a paste as Enter: send CR, as typing would.
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        let mut bytes = Vec::new();
        if mode.contains(TermMode::BRACKETED_PASTE) {
            bytes.extend_from_slice(b"\x1b[200~");
            bytes.extend_from_slice(text.replace('\x1b', "").as_bytes());
            bytes.extend_from_slice(b"\x1b[201~");
        } else {
            bytes.extend_from_slice(text.as_bytes());
        }
        self.write(bytes);
    }

    fn on_wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.session else { return };
        let line_height = upx(LINE_HEIGHT);
        let lines = (event.delta.pixel_delta(line_height).y / line_height).round() as i32;
        if lines == 0 {
            return;
        }
        let mode = *session.term.lock().mode();
        if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            // Full-screen programs such as less scroll by arrow keys.
            let key: &[u8] = match (lines > 0, mode.contains(TermMode::APP_CURSOR)) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            self.write(key.repeat(lines.unsigned_abs() as usize));
        } else {
            session.term.lock().scroll_display(Scroll::Delta(lines));
        }
        cx.notify();
    }

    fn render_header(&self, focused: bool, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        crate::diff_view::tint_header(h_flex(), focused, theme)
            .flex_none()
            .gap_2()
            .px_2()
            .py_0p5()
            .text_xs()
            .text_color(theme.muted_foreground)
            .border_b_1()
            .border_color(theme.border)
            .child(Icon::empty().path("icons/square-terminal.svg").xsmall())
            .child("Terminal")
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(self.dir.display().to_string()),
            )
            .child(div().flex_1())
            .child(
                Button::new("terminal-restart")
                    .icon(Icon::empty().path("icons/rotate-ccw.svg"))
                    .ghost()
                    .small()
                    .tooltip("Restart the shell")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.start(cx);
                        this.focus(window, cx);
                    })),
            )
            .child(
                Button::new("terminal-close")
                    .icon(Icon::empty().path("icons/x.svg"))
                    .ghost()
                    .small()
                    .tooltip("Hide the terminal")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(TerminalEvent::Close))),
            )
    }

    /// The visible rows as text with colour runs, and the size the grid needs.
    fn render_rows(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Pixels) {
        let Some(session) = &self.session else {
            return (Vec::new(), px(8.));
        };
        let theme = cx.theme();
        let dark = theme.is_dark();
        let fg_default = theme.foreground;
        let bg_default = theme.background;
        let base = Font {
            family: theme.mono_font_family.clone(),
            ..font(theme.mono_font_family.clone())
        };
        let font_id = window.text_system().resolve_font(&base);
        let cell_width = window
            .text_system()
            .advance(font_id, upx(FONT_SIZE), 'm')
            .map_or(px(8.), |size| size.width);
        let focused = self.focus.is_focused(window);

        let term = session.term.lock();
        let content = term.renderable_content();
        let colors = content.colors;
        let offset = content.display_offset as i32;
        let cursor = content.cursor;
        let lines = term.screen_lines();
        let mut rows: Vec<(String, Vec<TextRun>)> = vec![(String::new(), Vec::new()); lines];
        for cell in content.display_iter {
            let row = (cell.point.line.0 + offset) as usize;
            let Some((text, runs)) = rows.get_mut(row) else {
                continue;
            };
            let flags = cell.flags;
            if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let mut fg = to_hsla(cell.fg, colors, dark, fg_default, bg_default);
            let mut bg = match cell.bg {
                Color::Named(NamedColor::Background) => None,
                other => Some(to_hsla(other, colors, dark, fg_default, bg_default)),
            };
            if flags.contains(Flags::INVERSE) {
                let back = bg.unwrap_or(bg_default);
                bg = Some(fg);
                fg = back;
            }
            if flags.contains(Flags::DIM) {
                fg = fg.opacity(0.7);
            }
            if flags.contains(Flags::HIDDEN) {
                fg = bg.unwrap_or(bg_default);
            }
            let at_cursor =
                cursor.shape != CursorShape::Hidden && cell.point == cursor.point && offset == 0;
            if at_cursor {
                if focused {
                    let back = bg.unwrap_or(bg_default);
                    bg = Some(fg);
                    fg = back;
                } else {
                    bg = Some(fg.opacity(0.25));
                }
            }
            let ch = if cell.c == '\0' { ' ' } else { cell.c };
            let start = text.len();
            text.push(ch);
            let len = text.len() - start;
            let run = TextRun {
                len,
                font: Font {
                    weight: if flags.contains(Flags::BOLD) {
                        FontWeight::BOLD
                    } else {
                        FontWeight::NORMAL
                    },
                    style: if flags.contains(Flags::ITALIC) {
                        FontStyle::Italic
                    } else {
                        FontStyle::Normal
                    },
                    ..base.clone()
                },
                color: fg,
                background_color: bg,
                underline: flags.contains(Flags::UNDERLINE).then(|| UnderlineStyle {
                    thickness: px(1.),
                    color: Some(fg),
                    wavy: false,
                }),
                strikethrough: flags
                    .contains(Flags::STRIKEOUT)
                    .then(|| StrikethroughStyle {
                        thickness: px(1.),
                        color: Some(fg),
                    }),
            };
            match runs.last_mut() {
                Some(last) if same_style(last, &run) => last.len += len,
                _ => runs.push(run),
            }
        }
        drop(term);
        let line_height = upx(LINE_HEIGHT);
        let elements = rows
            .into_iter()
            .map(|(text, runs)| {
                let row = div().h(line_height).whitespace_nowrap();
                if text.is_empty() {
                    row.into_any_element()
                } else {
                    row.child(StyledText::new(text).with_runs(runs))
                        .into_any_element()
                }
            })
            .collect();
        (elements, cell_width)
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = self.render_header(self.frame.contains_focused(window, cx), cx);
        let (rows, cell_width) = self.render_rows(window, cx);
        self.cell_width = cell_width;
        let entity = cx.entity();
        let focus = self.focus.clone();
        let theme = cx.theme().clone();
        let body = if let Some(err) = self.error.clone() {
            div()
                .p_2()
                .text_sm()
                .text_color(theme.danger)
                .child(err)
                .into_any_element()
        } else {
            // Tell the shell how many cells fit, whenever the pane's size changes.
            let resize = self
                .session
                .as_ref()
                .map(|s| (s.term.clone(), s.sender.clone(), s.size.clone()));
            let measure = canvas(
                move |bounds, window, _| {
                    let Some((term, sender, size)) = resize else {
                        return;
                    };
                    let cols = ((bounds.size.width - upx(2. * PADDING)) / cell_width)
                        .floor()
                        .max(2.) as u16;
                    let lines = ((bounds.size.height - upx(2. * PADDING)) / upx(LINE_HEIGHT))
                        .floor()
                        .max(1.) as u16;
                    if size.get() != (cols, lines) {
                        size.set((cols, lines));
                        term.lock()
                            .resize(TermSize::new(cols as usize, lines as usize));
                        let _ = sender.send(Msg::Resize(window_size(cols, lines)));
                        window.refresh();
                    }
                },
                move |bounds, _, window, cx| {
                    window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx);
                },
            )
            .absolute()
            .size_full();
            div()
                .relative()
                .size_full()
                .overflow_hidden()
                .p(upx(PADDING))
                .font_family(theme.mono_font_family.clone())
                .text_size(upx(FONT_SIZE))
                .line_height(upx(LINE_HEIGHT))
                .child(measure)
                .child(v_flex().children(rows))
                .when(self.exited, |el| {
                    el.child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child("The shell exited. Press Enter to start it again."),
                    )
                })
                .into_any_element()
        };
        v_flex()
            .size_full()
            .bg(theme.background)
            .child(header)
            .child(
                div()
                    .id("terminal-body")
                    .flex_1()
                    .min_h_0()
                    .key_context("Terminal")
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key_down))
                    .on_scroll(cx.listener(Self::on_wheel))
                    .child(body),
            )
    }
}

use gpui_kit::prelude::FluentBuilder as _;

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked
            .as_ref()
            .map(|text| 0..text.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.type_text(text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = (!text.is_empty()).then(|| text.to_string());
        cx.notify();
    }

    /// Where the cursor is, so an input method opens its window there.
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let session = self.session.as_ref()?;
        let point = session.term.lock().grid().cursor.point;
        let origin = element_bounds.origin
            + gpui_kit::point(
                upx(PADDING) + self.cell_width * point.column.0 as f32,
                upx(PADDING) + upx(LINE_HEIGHT) * point.line.0.max(0) as f32,
            );
        Some(Bounds::new(origin, size(self.cell_width, upx(LINE_HEIGHT))))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

/// PowerShell on Windows (pwsh when installed); the login shell elsewhere.
fn shell() -> Option<tty::Shell> {
    if cfg!(windows) {
        let pwsh = std::env::var_os("PATH").is_some_and(|path| {
            std::env::split_paths(&path).any(|dir| dir.join("pwsh.exe").is_file())
        });
        let program = if pwsh { "pwsh.exe" } else { "powershell.exe" };
        Some(tty::Shell::new(program.into(), vec!["-NoLogo".into()]))
    } else {
        None
    }
}

/// Whether a key types text, which then comes through the input handler.
/// Enter and Tab carry `\n` and `\t` on macOS, but macOS hands them to the
/// input handler as commands, not text, so they are keys to send here.
fn is_typed_text(keys: &Keystroke) -> bool {
    let m = &keys.modifiers;
    keys.key_char
        .as_ref()
        .is_some_and(|text| !text.chars().any(char::is_control))
        && !m.control
        && !m.platform
        && !(m.alt && cfg!(windows))
}

fn window_size(cols: u16, lines: u16) -> WindowSize {
    WindowSize {
        num_lines: lines,
        num_cols: cols,
        cell_width: 8,
        cell_height: LINE_HEIGHT as u16,
    }
}

fn same_style(a: &TextRun, b: &TextRun) -> bool {
    a.font == b.font
        && a.color == b.color
        && a.background_color == b.background_color
        && a.underline == b.underline
        && a.strikethrough == b.strikethrough
}

/// The bytes a terminal sends for a key, as xterm does.
fn key_bytes(keys: &Keystroke, app_cursor: bool) -> Option<Vec<u8>> {
    let m = &keys.modifiers;
    // xterm's modifier code: 1 + shift + 2·alt + 4·ctrl.
    let code = 1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.control);
    let cursor = |end: char| -> Vec<u8> {
        if code > 1 {
            format!("\x1b[1;{code}{end}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{end}").into_bytes()
        } else {
            format!("\x1b[{end}").into_bytes()
        }
    };
    let tilde = |n: u8| -> Vec<u8> {
        if code > 1 {
            format!("\x1b[{n};{code}~").into_bytes()
        } else {
            format!("\x1b[{n}~").into_bytes()
        }
    };
    let bytes = match keys.key.as_str() {
        "enter" => b"\r".to_vec(),
        "tab" if m.shift => b"\x1b[Z".to_vec(),
        "tab" => b"\t".to_vec(),
        "escape" => b"\x1b".to_vec(),
        "backspace" if m.control => b"\x08".to_vec(),
        "backspace" if m.alt => b"\x1b\x7f".to_vec(),
        "backspace" => b"\x7f".to_vec(),
        "up" => cursor('A'),
        "down" => cursor('B'),
        "right" => cursor('C'),
        "left" => cursor('D'),
        "home" => cursor('H'),
        "end" => cursor('F'),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "f1" => b"\x1bOP".to_vec(),
        "f2" => b"\x1bOQ".to_vec(),
        "f3" => b"\x1bOR".to_vec(),
        "f4" => b"\x1bOS".to_vec(),
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        "space" if m.control => vec![0],
        key if m.control && !m.platform => {
            let ch = key.chars().next()?;
            if key.chars().count() != 1 {
                return None;
            }
            let byte = match ch.to_ascii_lowercase() {
                c @ 'a'..='z' => c as u8 - b'a' + 1,
                '[' => 0x1b,
                '\\' => 0x1c,
                ']' => 0x1d,
                '^' | '6' => 0x1e,
                '_' | '-' => 0x1f,
                '@' | '2' => 0,
                _ => return None,
            };
            if m.alt { vec![0x1b, byte] } else { vec![byte] }
        }
        _ if m.platform => return None,
        _ => {
            let text = keys
                .key_char
                .clone()
                .or_else(|| (keys.key == "space").then(|| " ".to_string()))?;
            if m.alt && !cfg!(target_os = "macos") {
                let mut bytes = vec![0x1b];
                bytes.extend_from_slice(text.as_bytes());
                bytes
            } else {
                text.into_bytes()
            }
        }
    };
    Some(bytes)
}

fn to_hsla(color: Color, colors: &Colors, dark: bool, fg: Hsla, bg: Hsla) -> Hsla {
    let rgb = match color {
        Color::Spec(rgb) => rgb,
        Color::Indexed(index) => {
            colors[index as usize].unwrap_or_else(|| default_rgb(index as usize, dark))
        }
        Color::Named(name) => {
            if let Some(rgb) = colors[name] {
                rgb
            } else {
                match name {
                    NamedColor::Foreground | NamedColor::BrightForeground | NamedColor::Cursor => {
                        return fg;
                    }
                    NamedColor::DimForeground => return fg.opacity(0.7),
                    NamedColor::Background => return bg,
                    name => {
                        let index = name as usize;
                        if index < 16 {
                            default_rgb(index, dark)
                        } else {
                            // DimBlack .. DimWhite follow Cursor.
                            let base = index.saturating_sub(NamedColor::DimBlack as usize) % 8;
                            return rgb_to_hsla(default_rgb(base, dark)).opacity(0.7);
                        }
                    }
                }
            }
        }
    };
    rgb_to_hsla(rgb)
}

fn rgb_to_hsla(rgb: Rgb) -> Hsla {
    Rgba {
        r: f32::from(rgb.r) / 255.,
        g: f32::from(rgb.g) / 255.,
        b: f32::from(rgb.b) / 255.,
        a: 1.,
    }
    .into()
}

/// The 256-colour palette: 16 named colours readable on the theme's
/// background, then xterm's colour cube and grey ramp.
fn default_rgb(index: usize, dark: bool) -> Rgb {
    const LIGHT: [u32; 16] = [
        0x000000, 0xc91b00, 0x00a600, 0x9e7c00, 0x0451c4, 0xb000b0, 0x00868b, 0x6e6e6e, //
        0x686868, 0xe0473a, 0x2fb12f, 0xb8920f, 0x3b7bea, 0xd23ad2, 0x13a3a8, 0x1f1f1f,
    ];
    const DARK: [u32; 16] = [
        0x000000, 0xf14c4c, 0x23d18b, 0xf5f543, 0x3b8eea, 0xd670d6, 0x29b8db, 0xcccccc, //
        0x666666, 0xf14c4c, 0x23d18b, 0xf5f543, 0x3b8eea, 0xd670d6, 0x29b8db, 0xe5e5e5,
    ];
    let hex = |v: u32| Rgb {
        r: (v >> 16) as u8,
        g: (v >> 8) as u8,
        b: v as u8,
    };
    match index {
        0..16 => hex(if dark { DARK[index] } else { LIGHT[index] }),
        16..232 => {
            let i = index - 16;
            let level = |n: usize| if n == 0 { 0 } else { (55 + n * 40) as u8 };
            Rgb {
                r: level(i / 36),
                g: level((i / 6) % 6),
                b: level(i % 6),
            }
        }
        232..256 => {
            let v = (8 + (index - 232) * 10) as u8;
            Rgb { r: v, g: v, b: v }
        }
        _ => hex(if dark { 0xcccccc } else { 0x1f1f1f }),
    }
}

#[cfg(test)]
mod tests {
    use super::{default_rgb, is_typed_text, key_bytes};
    use gpui_kit::Keystroke;

    fn key(text: &'static str) -> Keystroke {
        Keystroke::parse(text).unwrap()
    }

    #[test]
    fn enter_and_tab_are_keys_even_when_they_carry_a_character() {
        let with_char = |text: &'static str, ch: &str| Keystroke {
            key_char: Some(ch.into()),
            ..key(text)
        };
        assert!(!is_typed_text(&with_char("enter", "\n")));
        assert!(!is_typed_text(&with_char("tab", "\t")));
        assert!(is_typed_text(&with_char("space", " ")));
        assert!(is_typed_text(&with_char("a", "a")));
        assert!(!is_typed_text(&with_char("ctrl-c", "c")));
    }

    #[test]
    fn keys_become_xterm_bytes() {
        assert_eq!(key_bytes(&key("enter"), false).unwrap(), b"\r");
        assert_eq!(key_bytes(&key("up"), false).unwrap(), b"\x1b[A");
        assert_eq!(key_bytes(&key("up"), true).unwrap(), b"\x1bOA");
        assert_eq!(key_bytes(&key("ctrl-left"), false).unwrap(), b"\x1b[1;5D");
        assert_eq!(key_bytes(&key("ctrl-c"), false).unwrap(), [3]);
        assert_eq!(key_bytes(&key("delete"), false).unwrap(), b"\x1b[3~");
        assert_eq!(key_bytes(&key("shift-tab"), false).unwrap(), b"\x1b[Z");
    }

    #[test]
    fn palette_has_the_xterm_cube_and_greys() {
        let c = default_rgb(16 + 36 * 5 + 6 * 5 + 5, false);
        assert_eq!((c.r, c.g, c.b), (255, 255, 255));
        let g = default_rgb(232, false);
        assert_eq!((g.r, g.g, g.b), (8, 8, 8));
    }
}

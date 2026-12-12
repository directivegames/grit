//! Clean up merged branches: a dialog that lists a remote's branches, and
//! local branches that are not on it, that are fully merged into another
//! branch, such as `origin/main`, with when and where each was merged. The
//! user unticks the ones to keep and deletes the rest, and if they like, the
//! local copies of the remote ones.

use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use grit_core::cleanup::{self, Merged};
use grit_core::refs::Refs;

use crate::diff_view::selection_color;
use crate::nav;
use crate::prefs;
use crate::zoom::{self, upx};

/// Rows shown before the list scrolls.
const VISIBLE_ROWS: usize = 12;
const ROW_HEIGHT: f32 = 28.;
const DEFAULT_WIDTH: f32 = 720.;
const MIN_WIDTH: f32 = 560.;
/// Where the dragged size is kept, unscaled, among the panel sizes.
const WIDTH_KEY: &str = "cleanup-width";
const HEIGHT_KEY: &str = "cleanup-height";

/// Dragging the dialog's corner.
#[derive(Clone)]
struct CornerDrag;

impl Render for CornerDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

type Picker = Entity<SelectState<Vec<String>>>;

/// What the user asked to delete: the remote, its branches, and the local
/// branches to delete with them.
/// It returns false when it cannot start, as when another git command runs,
/// and otherwise calls the `Done` it gets once git is done.
pub type OnDelete = dyn Fn(String, Vec<String>, Vec<String>, Done, &mut App) -> bool;

/// Called when the deletion is over, with git's error if it failed.
pub type Done = Box<dyn FnOnce(Option<String>, &mut App)>;

pub struct CleanupDialog {
    path: PathBuf,
    remotes: Vec<String>,
    /// The remote to delete from, once known.
    from: Option<String>,
    /// The branch to compare against, such as `origin/main`.
    into: Option<String>,
    /// Only with more than one remote.
    from_picker: Option<Picker>,
    into_picker: Picker,
    /// `None` while reading.
    found: Option<Result<Vec<Merged>, String>>,
    /// Names left unticked; every branch starts ticked.
    unpicked: HashSet<String>,
    also_local: bool,
    /// The list's keys: Up, Down, Page Up, Page Down, Home and End move the
    /// cursor, and Enter (the dialog's OK) or Space ticks or unticks its branch.
    focus: FocusHandle,
    cursor: usize,
    scroll: UniformListScrollHandle,
    /// The deletion is running: the dialog stays open and takes no changes.
    deleting: bool,
    /// Why the last deletion failed.
    error: Option<String>,
    now: i64,
    /// The dialog's width and the list's height, once dragged or saved.
    size: Option<(Pixels, Pixels)>,
    /// Where a drag of the corner started, and the size then.
    drag_from: Option<(Point<Pixels>, Pixels, Pixels)>,
    /// Saves the dragged size a moment after the drag stops.
    _save: Option<Task<()>>,
    _task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl CleanupDialog {
    fn new(
        path: PathBuf,
        refs: &Refs,
        from: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let remotes: Vec<String> = refs.remotes.iter().map(|r| r.name.clone()).collect();
        let branches: Vec<String> = refs
            .remotes
            .iter()
            .flat_map(|r| {
                r.branches
                    .iter()
                    .map(move |b| format!("{}/{}", r.name, b.name))
            })
            .collect();
        let mut subscriptions = Vec::new();
        let from_picker = (remotes.len() > 1).then(|| {
            let picker = cx.new(|cx| SelectState::new(remotes.clone(), None, window, cx));
            subscriptions.push(cx.subscribe_in(
                &picker,
                window,
                |this, _, event: &SelectEvent<Vec<String>>, window, cx| {
                    let SelectEvent::Confirm(Some(remote)) = event else {
                        return;
                    };
                    if this.from.as_ref() != Some(remote) {
                        this.from = Some(remote.clone());
                        this.load(window, cx);
                    }
                },
            ));
            picker
        });
        let into_picker =
            cx.new(|cx| SelectState::new(branches, None, window, cx).searchable(true));
        subscriptions.push(cx.subscribe_in(
            &into_picker,
            window,
            |this, _, event: &SelectEvent<Vec<String>>, window, cx| {
                let SelectEvent::Confirm(Some(into)) = event else {
                    return;
                };
                if this.into.as_ref() != Some(into) {
                    this.into = Some(into.clone());
                    this.load(window, cx);
                }
            },
        ));
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let mut this = Self {
            path,
            remotes,
            from,
            into: None,
            from_picker,
            into_picker,
            found: None,
            unpicked: HashSet::new(),
            also_local: false,
            focus: cx.focus_handle(),
            cursor: 0,
            scroll: UniformListScrollHandle::new(),
            deleting: false,
            error: None,
            now,
            size: saved_size(cx),
            drag_from: None,
            _save: None,
            _task: None,
            _subscriptions: subscriptions,
        };
        this.start(window, cx);
        this
    }

    /// Works out the remote and the branch to compare against, then reads
    /// the merged branches.
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (path, remotes, from) = (self.path.clone(), self.remotes.clone(), self.from.clone());
        let task = cx.background_spawn(async move {
            let from = from
                .or_else(|| grit_core::remote::default_remote(&path))
                .or_else(|| remotes.first().cloned());
            let Some(from) = from else {
                return (None, None, Err("This repo has no remotes".to_string()));
            };
            let into = match cleanup::default_target(&path, &remotes, &from) {
                Ok(into) => into,
                Err(err) => return (Some(from), None, Err(format!("{err:#}"))),
            };
            let found = match &into {
                Some(into) => cleanup::merged(&path, &from, into).map_err(|err| format!("{err:#}")),
                None => Err(format!(
                    "{from} has no default branch. Pick the branch to compare against."
                )),
            };
            (Some(from), into, found.map(|c| c.branches))
        });
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let (from, into, found) = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let (Some(picker), Some(from)) = (&this.from_picker, &from) {
                    picker.update(cx, |p, cx| p.set_selected_value(from, window, cx));
                }
                if let Some(into) = &into {
                    this.into_picker
                        .update(cx, |p, cx| p.set_selected_value(into, window, cx));
                }
                this.from = from;
                this.into = into;
                this.show(found, window, cx);
            });
        }));
    }

    /// Reads the merged branches again, after a picker changed.
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(from), Some(into)) = (self.from.clone(), self.into.clone()) else {
            return;
        };
        self.found = None;
        cx.notify();
        let path = self.path.clone();
        let task = cx.background_spawn(async move {
            cleanup::merged(&path, &from, &into)
                .map(|c| c.branches)
                .map_err(|err| format!("{err:#}"))
        });
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let found = task.await;
            let _ = this.update_in(cx, |this, window, cx| this.show(found, window, cx));
        }));
    }

    /// Shows what was read, with the keys on the list so arrows and Enter
    /// work at once.
    fn show(
        &mut self,
        found: Result<Vec<Merged>, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.unpicked.clear();
        self.found = Some(found);
        self.cursor = 0;
        if !self.branches().is_empty() {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    /// Ticks the branch on row `ix` if it was unticked, and the other way.
    fn toggle(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(name) = self.branches().get(ix).map(|m| m.name.clone()) else {
            return;
        };
        if !self.unpicked.remove(&name) {
            self.unpicked.insert(name);
        }
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keys = &event.keystroke;
        if self.deleting || keys.modifiers.control || keys.modifiers.platform || keys.modifiers.alt
        {
            return;
        }
        let len = self.branches().len();
        match keys.key.as_str() {
            "space" => {
                cx.stop_propagation();
                self.toggle(self.cursor, cx);
            }
            key => {
                let page = nav::page(&self.scroll, len);
                if let Some(next) = nav::step(key, Some(self.cursor), len, page) {
                    cx.stop_propagation();
                    self.cursor = next;
                    self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
                    cx.notify();
                }
            }
        }
    }

    fn width(&self) -> Pixels {
        self.size.map_or(upx(DEFAULT_WIDTH), |(w, _)| w)
    }

    /// The list's height: as dragged, else room for its rows up to a dozen.
    fn list_height(&self, count: usize) -> Pixels {
        self.size
            .map_or(upx(ROW_HEIGHT * count.min(VISIBLE_ROWS) as f32), |(_, h)| h)
    }

    fn start_resize(&mut self, at: Point<Pixels>) {
        let count = self.branches().len();
        self.drag_from = Some((at, self.width(), self.list_height(count)));
    }

    /// Follows the corner as it is dragged. The dialog stays centred, so it
    /// grows on both sides: twice as much as the mouse moves.
    fn resize_to(&mut self, at: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let Some((from, width, height)) = self.drag_from else {
            return;
        };
        let room = window.viewport_size();
        let (min_w, min_h) = (upx(MIN_WIDTH), upx(ROW_HEIGHT * 3.));
        let width = (width + (at.x - from.x) * 2.).clamp(min_w, (room.width - px(32.)).max(min_w));
        let height = (height + (at.y - from.y)).clamp(min_h, (room.height - upx(340.)).max(min_h));
        self.size = Some((width, height));
        self._save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(400))
                .await;
            let _ = this.update(cx, |this, cx| this.save_size(cx));
        }));
        cx.notify();
    }

    /// Keeps a dragged size for the next time the dialog opens.
    fn save_size(&mut self, cx: &mut App) {
        let Some((width, height)) = self.size else {
            return;
        };
        let scale = zoom::scale();
        let _ = prefs::update(cx, |s| {
            s.panels.insert(WIDTH_KEY.into(), f32::from(width) / scale);
            s.panels
                .insert(HEIGHT_KEY.into(), f32::from(height) / scale);
        });
    }

    /// The deletion is over: close on success, else show the error and
    /// read the list again, as some branches may be gone.
    fn deleted(&mut self, error: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.deleting = false;
        match error {
            None => window.close_dialog(cx),
            Some(error) => {
                self.error = Some(error);
                self.load(window, cx);
            }
        }
        cx.notify();
    }

    fn branches(&self) -> &[Merged] {
        match &self.found {
            Some(Ok(list)) => list,
            _ => &[],
        }
    }

    fn picked(&self) -> impl Iterator<Item = &Merged> {
        self.branches()
            .iter()
            .filter(|m| !self.unpicked.contains(&m.name))
    }

    fn picked_count(&self) -> usize {
        self.picked().count()
    }

    /// Some remote branch has a local copy that the checkbox can delete too.
    fn any_local(&self) -> bool {
        self.branches().iter().any(|m| m.remote && m.local)
    }

    /// How many picked branches are on the remote, and how many are local only.
    fn picked_counts(&self) -> (usize, usize) {
        let remote = self.picked().filter(|m| m.remote).count();
        (remote, self.picked_count() - remote)
    }

    fn title(&self) -> SharedString {
        match &self.from {
            Some(from) => format!("Clean up merged branches on {from}").into(),
            None => "Clean up merged branches".into(),
        }
    }

    fn delete_label(&self) -> SharedString {
        let from = self.from.as_deref().unwrap_or("the remote");
        if self.deleting {
            return "Deleting…".into();
        }
        match self.picked_counts() {
            (0, 0) => "Delete".into(),
            (n, 0) => format!("Delete {n} from {from}").into(),
            (0, l) => format!("Delete {l} local").into(),
            (n, l) => format!("Delete {n} from {from} and {l} local").into(),
        }
    }

    /// The remote, its picked branches, and the local branches to go: the
    /// picked local-only ones, and the local copies of the picked remote
    /// ones if the user asked.
    fn request(&self) -> Option<(String, Vec<String>, Vec<String>)> {
        let from = self.from.clone()?;
        let names: Vec<String> = self
            .picked()
            .filter(|m| m.remote)
            .map(|m| m.name.clone())
            .collect();
        let locals: Vec<String> = self
            .picked()
            .filter(|m| m.local && (!m.remote || self.also_local))
            .map(|m| m.name.clone())
            .collect();
        if names.is_empty() && locals.is_empty() {
            return None;
        }
        Some((from, names, locals))
    }

    fn set_all(&mut self, on: bool, cx: &mut Context<Self>) {
        self.unpicked = if on {
            HashSet::new()
        } else {
            self.branches().iter().map(|m| m.name.clone()).collect()
        };
        cx.notify();
    }

    fn render_rows(
        &mut self,
        range: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let theme = cx.theme();
        let cursor_bg = selection_color(self.focus.is_focused(window), theme);
        let (muted, accent, tag_bg) = (theme.muted_foreground, theme.blue, theme.muted);
        let tag = |text: &'static str| {
            div()
                .flex_none()
                .px_1()
                .rounded_sm()
                .bg(tag_bg)
                .text_xs()
                .text_color(muted)
                .child(text)
        };
        range
            .filter_map(|ix| {
                let m = self.branches().get(ix)?.clone();
                let on = !self.unpicked.contains(&m.name);
                let name = m.name.clone();
                let date: SharedString = m.date.clone().into();
                Some(
                    h_flex()
                        .id(("cleanup-row", ix))
                        .w_full()
                        .when(ix == self.cursor, |el| el.bg(cursor_bg))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.cursor = ix;
                            this.focus.focus(window, cx);
                            cx.notify();
                        }))
                        .h(upx(ROW_HEIGHT))
                        .px_2()
                        .gap_2()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .text_sm()
                        .child(
                            Checkbox::new(("cleanup-pick", ix))
                                .checked(on)
                                .disabled(self.deleting)
                                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                    if *on {
                                        this.unpicked.remove(&name);
                                    } else {
                                        this.unpicked.insert(name.clone());
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(
                            h_flex()
                                .w(upx(220.))
                                .flex_none()
                                .gap_1()
                                .overflow_hidden()
                                .child(div().min_w_0().truncate().child(m.name.clone()))
                                .when(m.fast_forward, |el| el.child(tag("fast-forward")))
                                .when(m.remote && m.local, |el| el.child(tag("local")))
                                .when(!m.remote, |el| el.child(tag("local only"))),
                        )
                        .child(
                            div()
                                .id(("cleanup-when", ix))
                                .w(upx(100.))
                                .flex_none()
                                .text_color(muted)
                                .child(cleanup::ago(m.time, self.now))
                                .tooltip(move |window, cx| {
                                    Tooltip::new(date.clone()).build(window, cx)
                                }),
                        )
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_none()
                                        .font_family("monospace")
                                        .text_color(accent)
                                        .child(m.merge.to_hex_with_len(8).to_string()),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(muted)
                                        .child(m.summary.clone()),
                                ),
                        ),
                )
            })
            .collect()
    }
}

impl Render for CleanupDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let border = theme.border;
        let label = |text: &'static str| {
            div()
                .flex_none()
                .w(upx(90.))
                .text_sm()
                .text_color(muted)
                .child(text)
        };
        let from_row =
            h_flex()
                .gap_2()
                .child(label("Delete from"))
                .child(match &self.from_picker {
                    Some(picker) => div().w(upx(200.)).child(
                        Select::new(picker)
                            .small()
                            .placeholder("Remote")
                            .disabled(self.deleting),
                    ),
                    None => div().text_sm().child(self.from.clone().unwrap_or_default()),
                });
        let into_row = h_flex().gap_2().child(label("Merged into")).child(
            div().w(upx(260.)).child(
                Select::new(&self.into_picker)
                    .small()
                    .disabled(self.deleting)
                    .placeholder("Pick a branch")
                    .search_placeholder("Find a branch")
                    .menu_width(upx(320.)),
            ),
        );

        let count = self.branches().len();
        let body: AnyElement = match &self.found {
            None => h_flex()
                .gap_2()
                .py_4()
                .justify_center()
                .text_sm()
                .text_color(muted)
                .child(Spinner::new().small())
                .child("Finding merged branches…")
                .into_any_element(),
            Some(Err(err)) => div()
                .py_2()
                .text_sm()
                .text_color(theme.danger)
                .child(err.clone())
                .into_any_element(),
            Some(Ok(_)) if count == 0 => div()
                .py_4()
                .text_sm()
                .text_color(muted)
                .child(format!(
                    "No branches on {} or here are merged into {}.",
                    self.from.as_deref().unwrap_or("the remote"),
                    self.into.as_deref().unwrap_or("it"),
                ))
                .into_any_element(),
            Some(Ok(_)) => {
                let picked = self.picked_count();
                let all = picked == count;
                let header = h_flex()
                    .h(upx(ROW_HEIGHT))
                    .px_2()
                    .gap_2()
                    .text_xs()
                    .text_color(muted)
                    .child(
                        Checkbox::new("cleanup-all")
                            .checked(all)
                            .disabled(self.deleting)
                            .on_click(cx.listener(|this, on: &bool, _, cx| this.set_all(*on, cx))),
                    )
                    .child(div().w(upx(220.)).flex_none().child("Branch"))
                    .child(div().w(upx(100.)).flex_none().child("Merged"))
                    .child(div().child("Merge commit"));
                let rows = uniform_list(
                    "cleanup-rows",
                    count,
                    cx.processor(|this, range, window, cx| this.render_rows(range, window, cx)),
                )
                .track_scroll(&self.scroll)
                .h(self.list_height(count));
                v_flex()
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key_down))
                    .border_1()
                    .border_color(border)
                    .rounded_md()
                    .overflow_hidden()
                    .child(header)
                    .child(rows)
                    .into_any_element()
            }
        };
        let note = match (&self.found, &self.into) {
            (Some(Ok(list)), Some(into)) if !list.is_empty() => {
                let remote = list.iter().filter(|m| m.remote).count();
                let local = list.len() - remote;
                let branches = |n: usize| format!("{n} branch{}", if n == 1 { "" } else { "es" });
                let on = self.from.as_deref().unwrap_or("the remote");
                let what = match (remote, local) {
                    (n, 0) => format!("{} on {on}", branches(n)),
                    (0, l) => format!("{} only here", branches(l)),
                    (n, l) => format!("{} on {on} and {} only here", branches(n), branches(l)),
                };
                let verb = if list.len() == 1 { "is" } else { "are" };
                Some(format!(
                    "{what} {verb} fully merged into {into}, as of the last fetch."
                ))
            }
            _ => None,
        };
        v_flex()
            .gap_2()
            .child(from_row)
            .child(into_row)
            .when_some(note, |el, note| {
                el.child(div().pt_1().text_sm().text_color(muted).child(note))
            })
            .when_some(self.error.clone(), |el, error| {
                el.child(div().text_sm().text_color(cx.theme().danger).child(error))
            })
            .child(body)
    }
}

/// The size dragged last time, if any.
fn saved_size(cx: &App) -> Option<(Pixels, Pixels)> {
    let panels = &prefs::get(cx).panels;
    let (width, height) = (*panels.get(WIDTH_KEY)?, *panels.get(HEIGHT_KEY)?);
    (width.is_finite() && height.is_finite() && width > 0. && height > 0.)
        .then(|| (upx(width), upx(height)))
}

/// Opens Clean up merged branches for the repo at `path`, whose refs are
/// `refs`. `from` is the remote to start on; without it, the remote of the
/// checked-out branch. `on_delete` gets what the user picked.
pub fn open_cleanup(
    path: PathBuf,
    refs: &Refs,
    from: Option<String>,
    window: &mut Window,
    cx: &mut App,
    on_delete: impl Fn(String, Vec<String>, Vec<String>, Done, &mut App) -> bool + 'static,
) {
    let view = cx.new(|cx| CleanupDialog::new(path, refs, from, window, cx));
    let on_delete: Rc<OnDelete> = Rc::new(on_delete);
    window.open_dialog(cx, move |dialog, _, cx| {
        let state = view.read(cx);
        let deleting = state.deleting;
        let (width, title, ready, any_local, also_local, delete_label) = (
            state.width(),
            state.title(),
            state.picked_count() > 0,
            state.any_local(),
            state.also_local,
            state.delete_label(),
        );
        let (for_check, for_ok, on_delete) = (view.clone(), view.clone(), on_delete.clone());
        let (for_grip, for_move, for_enter) = (view.clone(), view.clone(), view.clone());
        let muted = cx.theme().muted_foreground;
        // The corner of the dialog, past the footer's padding: drag it to
        // resize the dialog.
        let grip = div()
            .id("cleanup-resize")
            .absolute()
            .right(px(-13.))
            .bottom(px(-13.))
            .size(px(12.))
            .cursor(CursorStyle::ResizeUpLeftDownRight)
            .child(
                svg()
                    .path("icons/resize-corner.svg")
                    .size(px(12.))
                    .text_color(muted),
            )
            .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                for_grip.update(cx, |this, _| this.start_resize(event.position));
            })
            .on_drag(CornerDrag, |drag, _, _, cx| cx.new(|_| drag.clone()));
        dialog
            .title(title)
            .w(width)
            .child(view.clone())
            // Nothing closes it while git deletes, so the user sees how it ends.
            .close_button(!deleting)
            .overlay_closable(!deleting)
            .keyboard(!deleting)
            // Enter is the dialog's OK. It ticks or unticks the branch under the
            // cursor while the list has the keys, and never closes the dialog.
            .on_ok(move |_, window, cx| {
                for_enter.update(cx, |this, cx| {
                    if this.focus.is_focused(window) && !this.deleting {
                        this.toggle(this.cursor, cx);
                    }
                });
                false
            })
            .footer(
                h_flex()
                    .relative()
                    .w_full()
                    .gap_2()
                    .on_drag_move(move |event: &DragMoveEvent<CornerDrag>, window, cx| {
                        let at = event.event.position;
                        for_move.update(cx, |this, cx| this.resize_to(at, window, cx));
                    })
                    .child(grip)
                    .child(div().flex_1().when(any_local, |el| {
                        el.child(
                            Checkbox::new("cleanup-local")
                                .label("Also delete my local branches with these names")
                                .checked(also_local)
                                .disabled(deleting)
                                .on_click(move |on: &bool, _, cx| {
                                    let on = *on;
                                    for_check.update(cx, |this, cx| {
                                        this.also_local = on;
                                        cx.notify();
                                    });
                                }),
                        )
                    }))
                    .child(
                        Button::new("cleanup-cancel")
                            .label("Cancel")
                            .disabled(deleting)
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("cleanup-delete")
                            .label(delete_label)
                            .danger()
                            .loading(deleting)
                            .disabled(!ready || deleting)
                            .on_click(move |_, window, cx| {
                                let Some((from, names, locals)) = for_ok.read(cx).request() else {
                                    return;
                                };
                                let (handle, target) = (window.window_handle(), for_ok.clone());
                                let done: Done = Box::new(move |error, cx| {
                                    let _ = handle.update(cx, |_, window, cx| {
                                        target
                                            .update(cx, |this, cx| this.deleted(error, window, cx));
                                    });
                                });
                                for_ok.update(cx, |this, cx| {
                                    this.deleting = true;
                                    this.error = None;
                                    cx.notify();
                                });
                                if !on_delete(from, names, locals, done, cx) {
                                    for_ok.update(cx, |this, cx| {
                                        this.deleting = false;
                                        this.error = Some(
                                        "Another git command is running. Try again when it is done."
                                            .into(),
                                    );
                                        cx.notify();
                                    });
                                }
                            }),
                    ),
            )
    });
}

//! The list under the theme button: every light and dark theme by name.
//! Moving through it with the keys shows each theme; Enter or a click keeps
//! one, and Escape goes back to the theme saved before. Skins are listed
//! after the themes; right-click one to open its folder. When the list is
//! taller than the window it goes into columns side by side.

use std::ops::Range;

use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::theme::ThemeRegistry;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use grit_core::settings::{Settings, ThemeChoice};

use crate::nav;
use crate::prefs;
use crate::skin;
use crate::zoom::{self, upx};

/// A theme choice: a theme's name and whether it is dark.
pub type Pick = (SharedString, bool);

/// Changes `settings` to show `pick`.
pub fn apply_pick(settings: &mut Settings, pick: &Pick) {
    let (name, dark) = pick;
    if *dark {
        settings.dark_theme = Some(name.to_string());
        settings.theme = ThemeChoice::Dark;
    } else {
        settings.light_theme = Some(name.to_string());
        settings.theme = ThemeChoice::Light;
    }
}

pub enum ThemePickerEvent {
    /// Keep this theme.
    Picked(Pick),
    /// Close the list and go back to the saved theme.
    Dismissed,
}

enum Row {
    Heading(&'static str),
    Choice {
        label: SharedString,
        pick: Pick,
        /// The theme on screen, ticked.
        checked: bool,
    },
}

pub struct ThemePicker {
    focus: FocusHandle,
    rows: Vec<Row>,
    /// The row the keys are on: always a choice, never a heading.
    cursor: usize,
    /// The rows in each column, set when drawn.
    columns: Vec<Range<usize>>,
    /// One per column, to find where its rows are on screen.
    column_scrolls: Vec<ScrollHandle>,
    /// The list scrolls when even its columns do not fit in the window.
    scroll: ScrollHandle,
    /// Scroll the cursor into view once the list is drawn.
    reveal_after_draw: bool,
}

impl EventEmitter<ThemePickerEvent> for ThemePicker {}

impl Focusable for ThemePicker {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ThemePicker {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            rows: Vec::new(),
            cursor: 0,
            columns: Vec::new(),
            column_scrolls: Vec::new(),
            scroll: ScrollHandle::new(),
            reveal_after_draw: false,
        }
    }

    /// Lists the themes again, with the keys on the theme on screen.
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        let current = cx.theme().theme_name().clone();
        let themes: Vec<(SharedString, bool)> = ThemeRegistry::global(cx)
            .sorted_themes()
            .iter()
            .map(|theme| (theme.name.clone(), theme.mode.is_dark()))
            .collect();
        let mut rows = Vec::new();
        let mut cursor = 0;
        // Skins come last, under their own heading, whatever their mode.
        let sections = [
            ("Light", Some(false), false),
            ("Dark", Some(true), false),
            ("Skins", None, true),
        ];
        for (heading, dark, skins) in sections {
            let in_section: Vec<&(SharedString, bool)> = themes
                .iter()
                .filter(|(name, is_dark)| {
                    skin::is_skin(name, cx) == skins && dark.is_none_or(|d| d == *is_dark)
                })
                .collect();
            if in_section.is_empty() {
                continue;
            }
            rows.push(Row::Heading(heading));
            for (name, dark) in in_section {
                let on_screen = *name == current;
                if on_screen {
                    cursor = rows.len();
                }
                rows.push(Row::Choice {
                    label: name.clone(),
                    pick: (name.clone(), *dark),
                    checked: on_screen,
                });
            }
        }
        self.rows = rows;
        self.cursor = cursor;
        self.scroll.set_offset(Point::default());
        // Where the rows are is known only once they are drawn.
        self.reveal_after_draw = true;
        cx.notify();
    }

    fn pick_at(&self, ix: usize) -> Option<Pick> {
        match self.rows.get(ix)? {
            Row::Choice { pick, .. } => Some(pick.clone()),
            Row::Heading(_) => None,
        }
    }

    /// The rows the keys stop at.
    fn stops(&self) -> Vec<usize> {
        (0..self.rows.len())
            .filter(|ix| self.pick_at(*ix).is_some())
            .collect()
    }

    /// Moves the keys to row `ix` and shows its theme, without saving it.
    fn preview(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pick) = self.pick_at(ix) else {
            return;
        };
        self.cursor = ix;
        self.reveal();
        let mut settings = prefs::get(cx).clone();
        apply_pick(&mut settings, &pick);
        zoom::set_theme(&settings, window, cx);
        cx.notify();
    }

    /// Scrolls the list so the row the keys are on is in view. It goes by
    /// where the rows were last drawn.
    fn reveal(&self) {
        let Some(col) = self.columns.iter().position(|c| c.contains(&self.cursor)) else {
            return;
        };
        let Some(row) = self
            .column_scrolls
            .get(col)
            .and_then(|handle| handle.bounds_for_item(self.cursor - self.columns[col].start))
        else {
            return;
        };
        let view = self.scroll.bounds();
        let mut offset = self.scroll.offset();
        if row.top() < view.top() {
            offset.y += view.top() - row.top();
        } else if row.bottom() > view.bottom() {
            offset.y -= row.bottom() - view.bottom();
        }
        self.scroll.set_offset(offset);
    }

    /// The choice in the column left or right of the cursor, on the row
    /// nearest to it.
    fn beside(&self, right: bool) -> Option<usize> {
        let col = self.columns.iter().position(|c| c.contains(&self.cursor))?;
        let other = if right { col + 1 } else { col.checked_sub(1)? };
        let target = self.columns.get(other)?;
        let want = target.start + (self.cursor - self.columns[col].start);
        target
            .clone()
            .filter(|ix| self.pick_at(*ix).is_some())
            .min_by_key(|ix| ix.abs_diff(want))
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        match key {
            "enter" => {
                if let Some(pick) = self.pick_at(self.cursor) {
                    cx.emit(ThemePickerEvent::Picked(pick));
                }
            }
            "escape" => cx.emit(ThemePickerEvent::Dismissed),
            "left" | "right" => {
                if let Some(ix) = self.beside(key == "right") {
                    self.preview(ix, window, cx);
                }
            }
            _ => {
                let stops = self.stops();
                let at = stops.iter().position(|ix| *ix == self.cursor);
                let Some(next) = nav::step(key, at, stops.len(), stops.len()) else {
                    return;
                };
                if Some(next) != at {
                    self.preview(stops[next], window, cx);
                }
            }
        }
        cx.stop_propagation();
    }

    fn render_row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        match &self.rows[ix] {
            Row::Heading(text) => div()
                .px_2()
                .pt_2()
                .pb_1()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(*text)
                .into_any_element(),
            Row::Choice {
                label,
                pick,
                checked,
            } => {
                let pick = pick.clone();
                let folder = skin::folder(label, cx);
                let row = h_flex()
                    .id(ix)
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded(theme.radius)
                    .text_sm()
                    .when(ix == self.cursor, |el| el.bg(theme.accent))
                    .when(ix != self.cursor, |el| el.hover(|s| s.bg(theme.accent)))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(ThemePickerEvent::Picked(pick.clone()));
                    }))
                    .child(div().flex_none().w(upx(14.)).when(*checked, |el| {
                        el.child(Icon::empty().path("icons/check.svg").xsmall())
                    }))
                    .child(label.clone());
                match folder {
                    // A skin's folder, to change it or add pictures.
                    Some(folder) => row
                        .context_menu(move |menu, _, _| {
                            let folder = folder.clone();
                            menu.item(PopupMenuItem::new(crate::app::REVEAL).on_click(
                                move |_, _, cx| {
                                    cx.open_with_system(&folder);
                                },
                            ))
                        })
                        .into_any_element(),
                    None => row.into_any_element(),
                }
            }
        }
    }
}

/// Splits rows into columns of at most `per` rows. `headings` says which
/// rows are headings. A column never ends on a heading, and a section that
/// does not fit in what is left of a column starts the next one.
fn split(headings: &[bool], per: usize) -> Vec<Range<usize>> {
    let per = per.max(2);
    let len = headings.len();
    let mut columns = Vec::new();
    let mut start = 0;
    while start < len {
        let mut end = (start + per).min(len);
        if end < len && !headings[end] {
            // The last section to begin in this column is cut off: start it
            // in the next column instead, unless it is the column's first.
            if let Some(h) = (start + 1..end).rev().find(|ix| headings[*ix]) {
                end = h;
            }
        }
        if end < len && end - start > 1 && headings[end - 1] {
            end -= 1;
        }
        columns.push(start..end);
        start = end;
    }
    columns
}

/// Splits rows into columns of at most `per` rows, but no more than
/// `max_columns` of them: past that the columns grow taller instead.
fn fit(headings: &[bool], per: usize, max_columns: usize) -> Vec<Range<usize>> {
    let mut per = per.max(2);
    loop {
        let columns = split(headings, per);
        if columns.len() <= max_columns.max(1) || per >= headings.len() {
            return columns;
        }
        per += 1;
    }
}

impl Render for ThemePicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Keep the list inside the window, below the button it hangs from.
        let viewport = window.viewport_size();
        let room = (viewport.height - upx(90.)).max(upx(160.));
        // Rows are about two rems tall; columns about 190 pixels wide.
        let row_height = window.rem_size() * 1.95;
        let column_width = upx(190.);
        let per = (room / row_height).floor().max(2.) as usize;
        let max_columns = ((viewport.width - upx(40.)) / column_width).floor().max(1.) as usize;
        let headings: Vec<bool> = self
            .rows
            .iter()
            .map(|row| matches!(row, Row::Heading(_)))
            .collect();
        self.columns = fit(&headings, per, max_columns);
        while self.column_scrolls.len() < self.columns.len() {
            self.column_scrolls.push(ScrollHandle::new());
        }
        if std::mem::take(&mut self.reveal_after_draw) {
            cx.on_next_frame(window, |this, _, cx| {
                this.reveal();
                cx.notify();
            });
        }
        let columns: Vec<AnyElement> = self
            .columns
            .iter()
            .zip(&self.column_scrolls)
            .enumerate()
            .map(|(i, (rows, handle))| {
                v_flex()
                    .id(("theme-column", i))
                    .track_scroll(handle)
                    .min_w(upx(180.))
                    .children(rows.clone().map(|ix| self.render_row(ix, cx)))
                    .into_any_element()
            })
            .collect();
        div()
            .id("theme-rows")
            .track_focus(&self.focus)
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .on_key_down(cx.listener(Self::on_key_down))
            .max_h(room)
            .child(h_flex().items_start().gap_2().children(columns))
    }
}

#[cfg(test)]
mod tests {
    use super::{fit, split};

    /// Light with 8 themes, Dark with 18, Skins with 2, as grit lists them.
    fn rows() -> Vec<bool> {
        let mut rows = Vec::new();
        for count in [8, 18, 2] {
            rows.push(true);
            rows.extend(std::iter::repeat_n(false, count));
        }
        rows
    }

    #[test]
    fn rows_that_fit_stay_in_one_column() {
        assert_eq!(split(&rows(), 40), vec![0..31]);
    }

    #[test]
    fn a_section_that_does_not_fit_starts_the_next_column() {
        // Dark does not fit under Light, and Skins does not fit under Dark.
        assert_eq!(split(&rows(), 20), vec![0..9, 9..28, 28..31]);
    }

    #[test]
    fn a_long_section_is_split_without_a_heading_at_a_column_end() {
        let rows = rows();
        for per in 2..rows.len() {
            let columns = split(&rows, per);
            assert_eq!(columns.first().map(|c| c.start), Some(0));
            assert_eq!(columns.last().map(|c| c.end), Some(rows.len()));
            for column in columns {
                assert!(column.len() <= per);
                assert!(column.len() == 1 || !rows[column.end - 1]);
            }
        }
    }

    #[test]
    fn columns_grow_taller_when_too_few_fit_across() {
        let columns = fit(&rows(), 4, 3);
        assert!(columns.len() <= 3);
        assert_eq!(columns.first().map(|c| c.start), Some(0));
        assert_eq!(columns.last().map(|c| c.end), Some(31));
    }
}

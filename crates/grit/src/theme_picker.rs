//! The list under the theme button: every light and dark theme by name.
//! Moving through it with the keys shows each theme; Enter or a click keeps
//! one, and Escape goes back to the theme saved before. Skins are listed
//! after the themes.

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
        let mut settings = prefs::get(cx).clone();
        apply_pick(&mut settings, &pick);
        zoom::set_theme(&settings, window, cx);
        cx.notify();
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
}

impl Render for ThemePicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let rows = self.rows.iter().enumerate().map(|(ix, row)| match row {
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
                h_flex()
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
                    .child(label.clone())
                    .into_any_element()
            }
        });
        v_flex()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .min_w(upx(200.))
            .children(rows)
    }
}

//! A yes-or-no question before a change that is hard to undo.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::h_flex;
use gpui_kit::*;

/// What the dialog says and what its OK button does.
pub struct Question {
    pub title: SharedString,
    pub body: SharedString,
    /// The OK button's label, a verb such as "Discard".
    pub ok: SharedString,
    /// Whether the OK button is red: the change throws something away.
    pub danger: bool,
}

/// Asks `question`; runs `on_ok` only if the user agrees.
pub fn confirm(
    question: Question,
    window: &mut Window,
    cx: &mut App,
    on_ok: impl Fn(&mut Window, &mut App) + 'static,
) {
    let on_ok = Rc::new(on_ok);
    let Question {
        title,
        body,
        ok,
        danger,
    } = question;
    // Enter always answers OK, so OK starts with the focus: its ring shows
    // what Enter does. The builder runs on every frame; focus it only once.
    let ok_focus = cx.focus_handle();
    let first = Cell::new(true);
    window.open_alert_dialog(cx, move |alert, window, cx| {
        if first.replace(false) {
            ok_focus.focus(window, cx);
        }
        let (on_enter, on_click) = (on_ok.clone(), on_ok.clone());
        let variant = if danger {
            ButtonVariant::Danger
        } else {
            ButtonVariant::Primary
        };
        alert
            .title(title.clone())
            .description(body.clone())
            .footer(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("confirm-cancel")
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("confirm-ok")
                            .label(ok.clone())
                            .with_variant(variant)
                            .track_focus(&ok_focus)
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                on_click(window, cx);
                            }),
                    ),
            )
            .on_ok(move |_, window, cx| {
                on_enter(window, cx);
                true
            })
    });
}

/// `a.txt`, or `a.txt and 2 more files`, for a dialog's text.
pub fn describe_files(paths: &[String]) -> String {
    match paths {
        [] => "no files".into(),
        [one] => one.clone(),
        [first, rest @ ..] => format!(
            "{first} and {} more file{}",
            rest.len(),
            if rest.len() == 1 { "" } else { "s" }
        ),
    }
}

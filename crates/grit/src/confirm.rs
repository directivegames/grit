//! A yes-or-no question before a change that is hard to undo.

use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariant;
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
    window.open_alert_dialog(cx, move |alert, _, _| {
        let on_ok = on_ok.clone();
        alert
            .confirm()
            .title(title.clone())
            .description(body.clone())
            .ok_text(ok.clone())
            .ok_variant(if danger {
                ButtonVariant::Danger
            } else {
                ButtonVariant::Primary
            })
            .on_ok(move |_, window, cx| {
                on_ok(window, cx);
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

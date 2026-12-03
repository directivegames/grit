//! A dialog that asks for a line or two of text, such as a branch name, with
//! an optional checkbox under them.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::zoom::upx;

pub struct Form {
    pub title: SharedString,
    /// A line under the title, such as where a new branch starts.
    pub note: Option<SharedString>,
    /// Each text box: its placeholder and the text it starts with.
    pub fields: Vec<(SharedString, String)>,
    /// A checkbox under the text boxes, and whether it starts ticked.
    pub check: Option<(SharedString, bool)>,
    /// The OK button's label, a verb such as "Create branch".
    pub ok: SharedString,
}

/// Opens `form`. `on_ok` gets the texts, trimmed, and whether the checkbox is
/// ticked. It returns false to keep the dialog open, as when a text it needs
/// is empty.
pub fn open_form(
    form: Form,
    window: &mut Window,
    cx: &mut App,
    on_ok: impl Fn(Vec<String>, bool, &mut App) -> bool + 'static,
) {
    let Form {
        title,
        note,
        fields,
        check,
        ok,
    } = form;
    let inputs: Vec<Entity<InputState>> = fields
        .into_iter()
        .map(|(placeholder, value)| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(value)
            })
        })
        .collect();
    let checked = Rc::new(Cell::new(check.as_ref().is_some_and(|(_, on)| *on)));
    let submit: Rc<dyn Fn(&mut App) -> bool> = {
        let (inputs, checked) = (inputs.clone(), checked.clone());
        Rc::new(move |cx: &mut App| {
            let values = inputs
                .iter()
                .map(|input| input.read(cx).value().trim().to_string())
                .collect();
            on_ok(values, checked.get(), cx)
        })
    };
    // The builder runs on every frame; focus the first box only once.
    let first = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false)
            && let Some(input) = inputs.first()
        {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        let muted = cx.theme().muted_foreground;
        let (on_ok, on_click) = (submit.clone(), submit.clone());
        let body = v_flex()
            .gap_2()
            .when_some(note.clone(), |el, note| {
                el.child(div().text_sm().text_color(muted).child(note))
            })
            .children(inputs.iter().map(Input::new))
            .when_some(check.clone(), |el, (label, _)| {
                let checked = checked.clone();
                el.child(
                    Checkbox::new("form-check")
                        .label(label)
                        .checked(checked.get())
                        .on_click(move |on: &bool, window, _| {
                            checked.set(*on);
                            window.refresh();
                        }),
                )
            });
        dialog
            .title(title.clone())
            .w(upx(440.))
            .child(body)
            .on_ok(move |_, _, cx| on_ok(cx))
            .footer(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("form-cancel")
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(Button::new("form-ok").label(ok.clone()).primary().on_click(
                        move |_, window, cx| {
                            if on_click(cx) {
                                window.close_dialog(cx);
                            }
                        },
                    )),
            )
    });
}

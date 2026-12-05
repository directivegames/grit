//! The Website tab: the remote's web page in a browser view inside grit.
//!
//! The browser is the system's own (WebView2 on Windows, WKWebView on
//! macOS), through wry. It is a native view laid over grit's window, so grit
//! cannot draw over it: it hides while a dialog is open, and while its tab
//! or its repo is not on show. Sign-ins are kept in a `webview` folder next
//! to the repo list, apart from the user's own browser.

use std::path::PathBuf;

use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use wry::dpi::{LogicalPosition, LogicalSize};
use wry::{NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder};

use crate::zoom::upx;

/// What the browser tells grit, from its own callbacks.
enum Event {
    /// A page finished loading, or its title changed (as when a site moves
    /// to another page without loading one): read the address again.
    Moved,
    /// A link asked for a new window: open it here instead.
    Open(String),
}

pub struct WebPage {
    /// The repo's page on its remote's website.
    home: Option<String>,
    /// The address shown over the page.
    url: Option<SharedString>,
    /// The address box, made on first draw as it needs the window. It shows
    /// `url` unless the user is typing in it.
    address: Option<(Entity<InputState>, Subscription)>,
    /// A page asked for before the browser started, to open in place of home.
    first_url: Option<String>,
    view: Option<WebView>,
    /// Kept for as long as the view, which was made with it.
    _context: Option<WebContext>,
    /// Why the browser could not start.
    error: Option<SharedString>,
    /// The tab and its repo are on show.
    shown: bool,
    events: UnboundedSender<Event>,
    _events: Task<()>,
}

impl WebPage {
    pub fn new(home: Option<String>, cx: &mut Context<Self>) -> Self {
        let (events, mut incoming) = unbounded();
        let task = cx.spawn(async move |this, cx| {
            while let Some(event) = incoming.next().await {
                if this
                    .update(cx, |this, cx| this.on_event(event, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            url: home.clone().map(Into::into),
            home,
            address: None,
            first_url: None,
            view: None,
            _context: None,
            error: None,
            shown: false,
            events,
            _events: task,
        }
    }

    /// The repo's web page changed, as when its remote was edited.
    pub fn set_home(&mut self, home: Option<String>, cx: &mut Context<Self>) {
        if home == self.home {
            return;
        }
        self.home = home;
        match (&self.view, &self.home) {
            (Some(view), Some(home)) => {
                let _ = view.load_url(home);
            }
            (Some(_), None) => {
                self.hide();
                self.view = None;
            }
            _ => {}
        }
        self.url = self.home.clone().map(Into::into);
        cx.notify();
    }

    /// Opens `url` in the browser, such as a CI check's page.
    pub fn open(&mut self, url: String, cx: &mut Context<Self>) {
        match &self.view {
            Some(view) => {
                let _ = view.load_url(&url);
            }
            None => self.first_url = Some(url.clone()),
        }
        self.url = Some(url.into());
        cx.notify();
    }

    /// Whether the tab and its repo are on show. The browser hides at once
    /// when not, as grit may not draw this page again to move it away.
    pub fn set_shown(&mut self, shown: bool) {
        if shown != self.shown {
            self.shown = shown;
            if !shown {
                self.hide();
            }
        }
    }

    fn hide(&self) {
        if let Some(view) = &self.view {
            let _ = view.set_visible(false);
            let _ = view.focus_parent();
        }
    }

    fn on_event(&mut self, event: Event, cx: &mut Context<Self>) {
        let Some(view) = &self.view else {
            return;
        };
        match event {
            Event::Moved => {
                if let Ok(url) = view.url() {
                    self.url = Some(url.into());
                    cx.notify();
                }
            }
            Event::Open(url) => {
                let _ = view.load_url(&url);
            }
        }
    }

    /// Lays the browser over `bounds`, making it the first time. Runs each
    /// time the page is drawn.
    fn place(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let covered = window.has_active_dialog(cx);
        if !self.shown || covered || bounds.size.width <= px(0.) {
            self.hide();
            return;
        }
        if self.view.is_none() && self.error.is_none() {
            self.start(bounds, window, cx);
        }
        if let Some(view) = &self.view {
            let _ = view.set_bounds(rect(bounds));
            let _ = view.set_visible(true);
        }
    }

    fn start(&mut self, bounds: Bounds<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let Some(home) = self.home.clone() else {
            return;
        };
        let home = self.first_url.take().unwrap_or(home);
        let mut context = WebContext::new(data_folder());
        let (moved, titled, opened) = (
            self.events.clone(),
            self.events.clone(),
            self.events.clone(),
        );
        let built = WebViewBuilder::new_with_web_context(&mut context)
            .with_url(home)
            .with_bounds(rect(bounds))
            // The page gets the keys when clicked, so Tab still switches
            // the repo's tabs after opening this one.
            .with_focused(false)
            .with_on_page_load_handler(move |event, _| {
                if matches!(event, PageLoadEvent::Finished) {
                    let _ = moved.unbounded_send(Event::Moved);
                }
            })
            .with_document_title_changed_handler(move |_| {
                let _ = titled.unbounded_send(Event::Moved);
            })
            .with_new_window_req_handler(move |url, _| {
                let _ = opened.unbounded_send(Event::Open(url));
                NewWindowResponse::Deny
            })
            .build_as_child(window);
        match built {
            Ok(view) => {
                self.view = Some(view);
                self._context = Some(context);
            }
            Err(err) => {
                self.error = Some(
                    format!(
                        "Cannot start the browser: {err}. On Windows it needs the Microsoft Edge WebView2 Runtime."
                    )
                    .into(),
                );
                cx.notify();
            }
        }
    }

    fn back(&mut self, _: &ClickEvent, _: &mut Window, _: &mut Context<Self>) {
        if let Some(view) = &self.view {
            let _ = view.evaluate_script("history.back()");
        }
    }

    fn forward(&mut self, _: &ClickEvent, _: &mut Window, _: &mut Context<Self>) {
        if let Some(view) = &self.view {
            let _ = view.evaluate_script("history.forward()");
        }
    }

    fn reload(&mut self, _: &ClickEvent, _: &mut Window, _: &mut Context<Self>) {
        if let Some(view) = &self.view {
            let _ = view.reload();
        }
    }

    fn go_home(&mut self, _: &ClickEvent, _: &mut Window, _: &mut Context<Self>) {
        if let (Some(view), Some(home)) = (&self.view, &self.home) {
            let _ = view.load_url(home);
        }
    }

    /// Opens what the user typed in the address box.
    fn go(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(url) = address(text) else {
            return;
        };
        self.open(url, cx);
        if let Some(view) = &self.view {
            let _ = view.focus();
        }
    }

    /// Makes the address box, and puts `url` in it while the user is not
    /// typing there.
    fn sync_address(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if self.address.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Address"));
            let subscription = cx.subscribe_in(
                &input,
                window,
                |this, input, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => {
                        let text = input.read(cx).value();
                        this.go(&text, cx);
                        // Show where the page went, even if it is the same address.
                        let url = this.url.clone().unwrap_or_default();
                        input.update(cx, |input, cx| input.set_value(url, window, cx));
                    }
                    // Typing that was not opened is dropped.
                    InputEvent::Blur => cx.notify(),
                    _ => {}
                },
            );
            self.address = Some((input, subscription));
        }
        let input = self
            .address
            .as_ref()
            .map(|(input, _)| input.clone())
            .unwrap();
        let url = self.url.clone().unwrap_or_default();
        let typing = input.focus_handle(cx).is_focused(window);
        if !typing && input.read(cx).value() != url {
            input.update(cx, |input, cx| input.set_value(url, window, cx));
        }
        input
    }

    fn open_outside(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(url) = self.url.clone().or(self.home.clone().map(Into::into)) {
            cx.open_url(&url);
        }
    }

    fn render_toolbar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let ready = self.view.is_some();
        let input = self.home.is_some().then(|| self.sync_address(window, cx));
        let button = |id: &'static str, icon: &'static str, tooltip: &'static str| {
            Button::new(id)
                .icon(Icon::empty().path(icon))
                .ghost()
                .small()
                .tooltip(tooltip)
        };
        h_flex()
            .flex_none()
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                button("web-back", "icons/arrow-left.svg", "Back")
                    .disabled(!ready)
                    .on_click(cx.listener(Self::back)),
            )
            .child(
                button("web-forward", "icons/arrow-right.svg", "Forward")
                    .disabled(!ready)
                    .on_click(cx.listener(Self::forward)),
            )
            .child(
                button("web-reload", "icons/rotate-cw.svg", "Reload")
                    .disabled(!ready)
                    .on_click(cx.listener(Self::reload)),
            )
            .child(
                button("web-home", "icons/house.svg", "Back to the repo's page")
                    .disabled(!ready)
                    .on_click(cx.listener(Self::go_home)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .children(input.map(|input| Input::new(&input).small())),
            )
            .child(
                button(
                    "web-outside",
                    "icons/external-link.svg",
                    "Open in your browser",
                )
                .disabled(self.home.is_none())
                .on_click(cx.listener(Self::open_outside)),
            )
    }
}

/// The page to open for what was typed in the address box: as typed when it
/// has a scheme, else over https.
fn address(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        None
    } else if text.contains("://") || text.starts_with("about:") {
        Some(text.to_string())
    } else {
        Some(format!("https://{text}"))
    }
}

/// Where the browser keeps its sign-ins and cache: beside the repo list, so
/// `GRIT_LIBRARY` moves it too, and never next to grit's own program.
fn data_folder() -> Option<PathBuf> {
    crate::app::library_file()
        .parent()
        .map(|dir| dir.join("webview"))
}

fn rect(bounds: Bounds<Pixels>) -> Rect {
    let (x, y) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    Rect {
        position: LogicalPosition::new(x as f64, y as f64).into(),
        size: LogicalSize::new(w.max(0.) as f64, h.max(0.) as f64).into(),
    }
}

impl Render for WebPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let message = match (&self.home, &self.error) {
            (None, _) => Some(SharedString::from(
                "This repo has no remote with a web page.",
            )),
            (_, Some(error)) => Some(error.clone()),
            _ => None,
        };
        let (page, clicked) = (cx.entity(), cx.entity());
        let body = match message {
            Some(message) => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p(upx(24.))
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(message)
                .into_any_element(),
            // The browser covers this space; the canvas reports where it is.
            None => canvas(
                move |bounds, window, cx| {
                    page.update(cx, |page, cx| page.place(bounds, window, cx));
                },
                // grit gets no clicks on the browser itself, so a click
                // grit gets is outside it: give the keys back to grit.
                move |_, _, window, _| {
                    window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture
                            && let Some(view) = &clicked.read(cx).view
                        {
                            let _ = view.focus_parent();
                        }
                    });
                },
            )
            .size_full()
            .into_any_element(),
        };
        v_flex()
            .size_full()
            .child(self.render_toolbar(window, cx))
            .child(div().flex_1().min_h_0().child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::address;

    #[test]
    fn a_typed_address_without_a_scheme_opens_over_https() {
        assert_eq!(
            address("  github.com/me/grit "),
            Some("https://github.com/me/grit".into())
        );
        assert_eq!(
            address("http://localhost:3000"),
            Some("http://localhost:3000".into())
        );
        assert_eq!(address("about:blank"), Some("about:blank".into()));
        assert_eq!(address("   "), None);
    }
}

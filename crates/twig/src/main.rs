//! twig: a git GUI that shows every tracked repo and the selected one side by side.

mod app;
mod changes_panel;
mod commit_panel;
mod diff_view;
mod graph_view;
mod repo_view;

use gpui_kit::*;

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let bounds = Bounds::centered(None, size(px(1400.), px(900.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("twig".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| app::TwigApp::new(window, cx))
            })
            .expect("cannot open the twig window");
        });
}

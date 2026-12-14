//! grit: a git GUI that shows every tracked repo and the selected one side by side.

// A release build is a GUI program: no console window on Windows. Output
// still reaches a pipe or file the caller redirects, as for `--version`.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod assets;
mod changes_panel;
mod ci;
mod cleanup_dialog;
mod commit_panel;
mod confirm;
mod diff_view;
mod file_menu;
mod files_panel;
mod form;
mod graph_view;
mod nav;
mod page_tabs;
mod prefs;
mod refs_panel;
mod repo_view;
mod shortcuts;
mod skin;
mod stats_panel;
mod terminal_view;
mod worktree_form;

use gpui_kit::component::TitleBar;
use gpui_kit::*;
use grit_core::settings::Settings;

actions!(grit, [Quit]);

/// The app menu, on macOS: Check for Updates… and Quit (Command+Q). Windows
/// has no app menu; the status bar's button checks, and closing the window
/// quits.
fn add_menu(cx: &mut App) {
    if !cfg!(target_os = "macos") {
        return;
    }
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
    cx.set_menus([Menu {
        name: "Grit".into(),
        items: vec![
            MenuItem::action("Check for Updates…", dg_ui::update::CheckForUpdates),
            MenuItem::separator(),
            MenuItem::action("Quit Grit", Quit),
        ],
        disabled: false,
    }]);
}

/// Grit as the updater knows it (`app-spec.rs`, shared with `cargo xtask
/// dist`).
pub const SPEC: dg_update::AppSpec = include!("../../../app-spec.rs");

const USAGE: &str = "Usage: grit [<folder>...]

Opens Grit. Each folder is added like a dropped one: a repo, a linked
worktree (adds its repo), or a folder that is scanned for repos.

  -V, --version  print the version
  --update       install the latest release, if newer, and exit
  -h, --help     print this help

GRIT_LIBRARY names the repo list file to use instead of the default.";

fn main() {
    if let Some(arg) = std::env::args().nth(1) {
        if arg.starts_with('-') {
            attach_console();
        }
        match arg.as_str() {
            "-V" | "--version" => {
                println!("grit {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--update" => {
                if let Err(err) = dg_update::update_cli(&SPEC) {
                    eprintln!("grit: {err}");
                    std::process::exit(1);
                }
                return;
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return;
            }
            _ => {}
        }
    }
    gpui_kit::application()
        .with_assets(assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            app::bind_keys(cx);
            add_menu(cx);
            let settings_file = Settings::file_for(&app::library_file());
            prefs::init(settings_file.clone(), cx);
            // The theme, kept by dg-ui; grit 0.8 kept it in settings.json.
            dg_ui::theme::init(
                settings_file.with_file_name(dg_ui::theme::FILE),
                || legacy_theme(&settings_file),
                cx,
            );
            // The UI size, kept by dg-ui; grit 0.8 kept it in settings.json.
            let legacy_scale = prefs::get(cx).ui_scale;
            dg_ui::zoom::init(
                settings_file.with_file_name(dg_ui::zoom::FILE),
                || Some(legacy_scale),
                cx,
            );
            // Where the window was, kept by dg-ui; grit 0.8 kept it in
            // settings.json.
            let legacy_window = prefs::legacy_window(cx);
            let bounds = dg_ui::window::bounds(
                &prefs::window_file(cx),
                size(px(1400.), px(900.)),
                || legacy_window,
                cx,
            );
            // grit draws its own title bar (see `app.rs`), so the system's
            // takes no room. The title still names the window in the taskbar.
            let options = WindowOptions {
                window_bounds: Some(bounds),
                titlebar: Some(TitlebarOptions {
                    title: Some("Grit".into()),
                    ..TitleBar::title_bar_options()
                }),
                ..TitleBar::window_options()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| app::GritApp::new(window, cx))
            })
            .detach_and_log_err(cx);
        });
}

/// The theme choice grit 0.8 and before kept in `settings.json`.
fn legacy_theme(settings_file: &std::path::Path) -> Option<dg_ui::theme::Themes> {
    let legacy = grit_core::settings::LegacyTheme::load(settings_file)?;
    Some(dg_ui::theme::Themes {
        appearance: legacy
            .theme
            .as_deref()
            .and_then(dg_ui::theme::Appearance::parse)
            .unwrap_or_default(),
        light: legacy.light_theme,
        dark: legacy.dark_theme,
    })
}

/// Release builds have no console of their own. In a command-line mode,
/// write to the console of the terminal that started the program, if any
/// (output that is redirected to a file or pipe is left alone).
fn attach_console() {
    #[cfg(all(windows, not(debug_assertions)))]
    {
        unsafe extern "system" {
            fn GetStdHandle(which: u32) -> isize;
            fn AttachConsole(process: u32) -> i32;
        }
        const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
        const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
        // SAFETY: plain Win32 calls with constant arguments.
        unsafe {
            let handle = GetStdHandle(STD_OUTPUT_HANDLE);
            if handle == 0 || handle == -1 {
                AttachConsole(ATTACH_PARENT_PROCESS);
            }
        }
    }
}

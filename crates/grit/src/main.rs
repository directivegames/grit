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
mod theme_picker;
mod updater;
mod web_page;
mod worktree_form;
mod zoom;

use gpui_kit::component::TitleBar;
use gpui_kit::*;
use grit_core::settings::Settings;

const USAGE: &str = "Usage: grit [<folder>...]

Opens grit. Each folder is added like a dropped one: a repo, a linked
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
                if let Err(err) = grit_core::update::update_cli() {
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
            prefs::init(Settings::file_for(&app::library_file()), cx);
            // grit draws its own title bar (see `app.rs`), so the system's
            // takes no room. The title still names the window in the taskbar.
            let options = WindowOptions {
                window_bounds: Some(prefs::window_bounds(cx)),
                titlebar: Some(TitlebarOptions {
                    title: Some(format!("grit {}", env!("CARGO_PKG_VERSION")).into()),
                    ..TitleBar::title_bar_options()
                }),
                ..TitleBar::window_options()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| app::GritApp::new(window, cx))
            })
            .expect("cannot open the grit window");
        });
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

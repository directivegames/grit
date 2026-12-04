//! The settings every view shares: theme, UI scale, panel and window sizes. One copy
//! lives in a GPUI global, so a change from one view never overwrites a
//! change from another, and each change is saved at once.

use std::path::{Path, PathBuf};

use anyhow::Result;
use gpui_kit::component::resizable::ResizableState;
use gpui_kit::*;
use grit_core::repo::Scope;
use grit_core::settings::{Settings, WindowPlace};

struct Store {
    settings: Settings,
    file: PathBuf,
}

impl Global for Store {}

/// Reads the settings from `file`, where changes are saved too.
pub fn init(file: PathBuf, cx: &mut App) {
    let settings = Settings::load(&file);
    cx.set_global(Store { settings, file });
}

pub fn get(cx: &App) -> &Settings {
    &cx.global::<Store>().settings
}

/// Changes the settings and saves them.
pub fn update(cx: &mut App, change: impl FnOnce(&mut Settings)) -> Result<()> {
    let store = cx.global_mut::<Store>();
    change(&mut store.settings);
    store.settings.save(&store.file)
}

/// Which branches the commit list of the work folder at `path` shows.
pub fn commit_scope(path: &Path, cx: &App) -> Scope {
    cx.try_global::<Store>()
        .map(|store| store.settings.commit_scope(path))
        .unwrap_or_default()
}

/// Whether the repo list shows the submodule at `path`.
pub fn submodule_shown(path: &Path, cx: &App) -> bool {
    cx.try_global::<Store>()
        .is_some_and(|store| store.settings.submodule_shown(path))
}

/// The size of panel `key`: as the user last dragged it, else `default`.
pub fn panel_size(key: &str, default: f32, cx: &App) -> Pixels {
    let saved = cx
        .try_global::<Store>()
        .and_then(|store| store.settings.panels.get(key).copied())
        .filter(|size| size.is_finite() && *size > 0.);
    px(saved.unwrap_or(default))
}

/// Saves the sizes of a group's panels when a drag ends: each `(key, index)`
/// names a panel by its place in the group. The next start, and every repo
/// opened after, uses them.
pub fn remember(
    panels: &'static [(&'static str, usize)],
) -> impl Fn(&Entity<ResizableState>, &mut Window, &mut App) + 'static {
    move |state, _, cx| {
        let sizes = state.read(cx).sizes().clone();
        // A failed save only loses the size; the next drag tries again.
        let _ = update(cx, |settings| {
            for (key, ix) in panels {
                if let Some(size) = sizes.get(*ix) {
                    settings.panels.insert((*key).into(), f32::from(*size));
                }
            }
        });
    }
}

/// Where the window opens: where it was when grit last closed, or in the
/// middle of the main screen. A place on a screen that is gone moves back
/// to the middle of the main screen.
pub fn window_bounds(cx: &App) -> WindowBounds {
    let saved = get(cx).window.filter(|place| {
        [place.x, place.y, place.width, place.height]
            .iter()
            .all(|n| n.is_finite())
    });
    let Some(place) = saved else {
        return WindowBounds::Windowed(Bounds::centered(None, size(px(1400.), px(900.)), cx));
    };
    let mut bounds = Bounds::new(
        point(px(place.x), px(place.y)),
        size(px(place.width.max(480.)), px(place.height.max(320.))),
    );
    if !cx
        .displays()
        .iter()
        .any(|display| display.bounds().intersects(&bounds))
    {
        bounds = Bounds::centered(None, bounds.size, cx);
    }
    if place.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    }
}

/// Where the window is now, for [`window_bounds`] to open it there again.
/// `None` while it is minimized, which has no place worth keeping.
pub fn window_place(window: &Window) -> Option<WindowPlace> {
    if window.viewport_size().width <= px(0.) {
        return None;
    }
    let (bounds, maximized) = match window.window_bounds() {
        WindowBounds::Windowed(bounds) => (bounds, false),
        WindowBounds::Maximized(bounds) | WindowBounds::Fullscreen(bounds) => (bounds, true),
    };
    Some(WindowPlace {
        x: f32::from(bounds.origin.x),
        y: f32::from(bounds.origin.y),
        width: f32::from(bounds.size.width),
        height: f32::from(bounds.size.height),
        maximized,
    })
}

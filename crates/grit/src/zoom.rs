//! The UI scale (Ctrl or Cmd with plus, minus and zero) and the colour theme.
//!
//! Text and GPUI Kit's controls are sized in rems, so the scale sets the rem
//! size through the theme's font size. grit's own fixed sizes, such as row
//! heights and column widths, go through [`upx`] so they grow with it.

use std::sync::atomic::{AtomicU32, Ordering};

use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::*;
use grit_core::settings::{ThemeChoice, clamp_scale};

/// The scale as `f32` bits. The UI thread is the only writer.
static SCALE: AtomicU32 = AtomicU32::new(0x3f80_0000); // 1.0
/// The theme's font sizes before scaling: (text, mono).
static BASE: AtomicU32 = AtomicU32::new(0);
static BASE_MONO: AtomicU32 = AtomicU32::new(0);

pub fn scale() -> f32 {
    f32::from_bits(SCALE.load(Ordering::Relaxed))
}

/// `v` pixels at the normal size, scaled.
pub fn upx(v: f32) -> Pixels {
    px(v * scale())
}

/// Sets the scale and redraws every window.
pub fn set_scale(scale: f32, cx: &mut App) {
    SCALE.store(clamp_scale(scale).to_bits(), Ordering::Relaxed);
    apply_font_size(cx);
    cx.refresh_windows();
}

/// Switches the theme, keeping the scale.
pub fn set_theme(choice: ThemeChoice, window: &mut Window, cx: &mut App) {
    let mode = match choice {
        ThemeChoice::Light => ThemeMode::Light,
        ThemeChoice::Dark => ThemeMode::Dark,
        ThemeChoice::System => match window.appearance() {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => ThemeMode::Dark,
            _ => ThemeMode::Light,
        },
    };
    // The first call learns the unscaled sizes; a mode change puts them back.
    remember_base(cx);
    Theme::change(mode, Some(window), cx);
    apply_font_size(cx);
}

fn remember_base(cx: &App) {
    if BASE.load(Ordering::Relaxed) == 0 {
        let theme = Theme::global(cx);
        BASE.store(f32::from(theme.font_size).to_bits(), Ordering::Relaxed);
        BASE_MONO.store(f32::from(theme.mono_font_size).to_bits(), Ordering::Relaxed);
    }
}

fn apply_font_size(cx: &mut App) {
    remember_base(cx);
    let base = f32::from_bits(BASE.load(Ordering::Relaxed));
    let mono = f32::from_bits(BASE_MONO.load(Ordering::Relaxed));
    let scale = scale();
    let theme = Theme::global_mut(cx);
    theme.font_size = px(base * scale);
    theme.mono_font_size = px(mono * scale);
}

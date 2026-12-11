//! The UI scale (Ctrl or Cmd with plus, minus and zero) and the colour theme.
//!
//! Text and GPUI Kit's controls are sized in rems, so the scale sets the rem
//! size through the theme's font size. grit's own fixed sizes, such as row
//! heights and column widths, go through [`upx`] so they grow with it.

use std::sync::atomic::{AtomicU32, Ordering};

use dg_ui::theme::Appearance;
use gpui_kit::component::theme::Theme;
use gpui_kit::*;
use grit_core::settings::{Settings, ThemeChoice, clamp_scale};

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

/// Adds the apps' shared themes (dg-ui's) to the ones the theme menu
/// offers.
pub fn load_themes(cx: &mut App) {
    dg_ui::theme::register(cx);
}

/// Shows the light or dark theme the settings pick, keeping the scale.
pub fn set_theme(settings: &Settings, window: &mut Window, cx: &mut App) {
    let appearance = match settings.theme {
        ThemeChoice::Light => Appearance::Light,
        ThemeChoice::Dark => Appearance::Dark,
        ThemeChoice::System => Appearance::System,
    };
    // The first call learns the unscaled sizes; a mode change puts them back.
    remember_base(cx);
    dg_ui::theme::apply(
        appearance,
        settings.light_theme.as_deref(),
        settings.dark_theme.as_deref(),
        window,
        cx,
    );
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

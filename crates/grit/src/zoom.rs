//! The UI scale (Ctrl or Cmd with plus, minus and zero) and the colour theme.
//!
//! Text and GPUI Kit's controls are sized in rems, so the scale sets the rem
//! size through the theme's font size. grit's own fixed sizes, such as row
//! heights and column widths, go through [`upx`] so they grow with it.

use std::sync::atomic::{AtomicU32, Ordering};

use gpui_kit::component::theme::{Theme, ThemeMode, ThemeRegistry};
use gpui_kit::*;
use grit_core::settings::{Settings, ThemeChoice, clamp_scale};

/// grit's own themes, on top of GPUI Kit's default light and dark ones.
const THEMES: &str = include_str!("../resources/themes.json");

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

/// Adds grit's own themes to the ones the theme menu offers.
pub fn load_themes(cx: &mut App) {
    // The file ships inside grit; a test checks that it parses.
    let _ = ThemeRegistry::global_mut(cx).load_themes_from_str(THEMES);
}

/// Shows the light or dark theme the settings pick, keeping the scale.
pub fn set_theme(settings: &Settings, window: &mut Window, cx: &mut App) {
    let registry = ThemeRegistry::global(cx);
    let pick = |name: Option<&str>, mode: ThemeMode| {
        name.and_then(|name| registry.themes().get(name))
            .filter(|theme| theme.mode == mode)
            .cloned()
            .unwrap_or_else(|| registry.default_themes()[&mode].clone())
    };
    let light = pick(settings.light_theme.as_deref(), ThemeMode::Light);
    let dark = pick(settings.dark_theme.as_deref(), ThemeMode::Dark);
    let mode = match settings.theme {
        ThemeChoice::Light => ThemeMode::Light,
        ThemeChoice::Dark => ThemeMode::Dark,
        ThemeChoice::System => match window.appearance() {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => ThemeMode::Dark,
            _ => ThemeMode::Light,
        },
    };
    // The first call learns the unscaled sizes; a mode change puts them back.
    remember_base(cx);
    let theme = Theme::global_mut(cx);
    theme.light_theme = light;
    theme.dark_theme = dark;
    // Changing to the mode loads its theme, even when the mode is the same.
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

#[cfg(test)]
mod tests {
    use gpui_kit::component::theme::{ThemeMode, ThemeSet};

    #[test]
    fn bundled_themes_parse_with_both_modes() {
        let set: ThemeSet = serde_json::from_str(super::THEMES).unwrap();
        assert!(set.themes.len() >= 10);
        assert!(set.themes.iter().any(|t| t.mode == ThemeMode::Light));
        assert!(set.themes.iter().any(|t| t.mode == ThemeMode::Dark));
    }
}

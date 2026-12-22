//! The user's choices that outlive a run: the UI scale, the sizes of the
//! panels and more. Saved as `settings.json` next to the repo list. The
//! colour theme is kept by dg-ui, in `theme.json` beside it; [`LegacyTheme`]
//! reads the one grit 0.8 and before kept here.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::repo::Scope;

/// Smallest and largest UI scale, and the step of one Ctrl+plus or Ctrl+minus.
pub const MIN_SCALE: f32 = 0.6;
pub const MAX_SCALE: f32 = 2.0;
pub const SCALE_STEP: f32 = 0.1;

/// The theme choice grit 0.8 and before saved in `settings.json`, before
/// dg-ui kept it in `theme.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct LegacyTheme {
    /// `system`, `light` or `dark`.
    pub theme: Option<String>,
    pub light_theme: Option<String>,
    pub dark_theme: Option<String>,
}

impl LegacyTheme {
    /// The choice in the settings file `file`, if it has one.
    pub fn load(file: &Path) -> Option<Self> {
        let text = fs::read_to_string(file).ok()?;
        let legacy: Self = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
        (legacy != Self::default()).then_some(legacy)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The UI size grit 0.8 kept here; 1.0 is the normal size. dg-ui keeps
    /// it in `zoom.json` now, and reads this once to carry it over.
    pub ui_scale: f32,
    /// Panel sizes in pixels, by panel name, as the user dragged them. A split
    /// that keeps its proportions has a share from 0 to 1 instead.
    pub panels: BTreeMap<String, f32>,
    /// Whether a file kind (`markdown`, `html`, `image`) opens on Preview rather than Diff, as last picked.
    pub preview: BTreeMap<String, bool>,
    /// The repo list shows the Pinned tab rather than every repo.
    pub pinned_tab: bool,
    /// The submodules the repo list shows, by path. The others show only
    /// while the filter finds them.
    pub shown_submodules: BTreeSet<String>,
    /// The repo list on the left is hidden, so the open repo has the whole window.
    pub hide_sidebar: bool,
    /// The work folder open last, so the next start opens it again.
    pub last_open: Option<PathBuf>,
    /// Where the window was in grit 0.8. Read once, to carry it over to
    /// dg-ui's `window.json`, which keeps it since.
    pub window: Option<WindowPlace>,
    /// The commit list's branch filter, by work folder. A folder that is
    /// not here shows every branch.
    pub commit_scopes: BTreeMap<String, Scope>,
}

/// The window's place in logical pixels. When it is maximized, the rest is
/// where it goes back to on restore.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowPlace {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ui_scale: 1.0,
            panels: BTreeMap::new(),
            preview: BTreeMap::new(),
            pinned_tab: false,
            shown_submodules: BTreeSet::new(),
            hide_sidebar: false,
            last_open: None,
            window: None,
            commit_scopes: BTreeMap::new(),
        }
    }
}

impl Settings {
    /// The share of a split its first panel takes: as last dragged, else half.
    pub fn panel_share(&self, key: &str) -> f32 {
        self.panels
            .get(key)
            .copied()
            .filter(|share| *share > 0. && *share < 1.)
            .unwrap_or(0.5)
    }

    /// Keeps the share the first of two panels takes, from their sizes.
    /// Sizes that give no real share, as before the first layout, are not kept.
    pub fn set_panel_share(&mut self, key: &str, first: f32, second: f32) {
        let share = first / (first + second);
        if share > 0. && share < 1. {
            self.panels.insert(key.into(), share);
        }
    }

    /// Which commits the commit list of the work folder at `path` shows.
    pub fn commit_scope(&self, path: &Path) -> Scope {
        self.commit_scopes
            .get(&folder_key(path))
            .cloned()
            .unwrap_or_default()
    }

    /// Keeps `scope` for the work folder at `path`. Every branch, the
    /// default, is not kept.
    pub fn set_commit_scope(&mut self, path: &Path, scope: Scope) {
        let key = folder_key(path);
        if scope == Scope::All {
            self.commit_scopes.remove(&key);
        } else {
            self.commit_scopes.insert(key, scope);
        }
    }

    /// Whether the repo list shows the submodule at `path`.
    pub fn submodule_shown(&self, path: &Path) -> bool {
        self.shown_submodules.contains(&folder_key(path))
    }

    /// Puts the submodule at `path` in the repo list.
    pub fn show_submodule(&mut self, path: &Path) {
        self.shown_submodules.insert(folder_key(path));
    }

    /// Takes the submodule at `path` off the repo list, with the submodules
    /// inside it, as their rows hang under its row.
    pub fn hide_submodule(&mut self, path: &Path) {
        let key = folder_key(path);
        self.shown_submodules
            .retain(|shown| !Path::new(shown).starts_with(&key));
    }

    /// The settings file that goes with the repo list in `library_file`.
    pub fn file_for(library_file: &Path) -> PathBuf {
        library_file.with_file_name("settings.json")
    }

    /// Reads the settings. A missing or unreadable file gives the defaults,
    /// since a bad settings file should never keep grit from starting.
    pub fn load(file: &Path) -> Self {
        let mut settings: Settings = fs::read_to_string(file)
            .ok()
            // Notepad and PowerShell on Windows start UTF-8 files with a BOM.
            .and_then(|text| serde_json::from_str(text.trim_start_matches('\u{feff}')).ok())
            .unwrap_or_default();
        settings.ui_scale = clamp_scale(settings.ui_scale);
        settings
    }

    /// Writes the settings through a temp file, as the repo list is written.
    pub fn save(&self, file: &Path) -> Result<()> {
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = file.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        fs::rename(&tmp, file).with_context(|| format!("cannot write {}", file.display()))
    }
}

/// Keeps a scale in range and on a step, so repeated steps land on round numbers.
pub fn clamp_scale(scale: f32) -> f32 {
    if !scale.is_finite() {
        return 1.0;
    }
    let stepped = (scale / SCALE_STEP).round() * SCALE_STEP;
    stepped.clamp(MIN_SCALE, MAX_SCALE)
}

/// A work folder's key in the settings: its path, in lower case on Windows,
/// where paths ignore case.
pub fn folder_key(path: &Path) -> String {
    let text = crate::scan::normalize(path).to_string_lossy().into_owned();
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_load_and_defaults() {
        let tmp = tempfile::tempdir().unwrap();
        let file = Settings::file_for(&tmp.path().join("library.json"));
        assert_eq!(file, tmp.path().join("settings.json"));
        assert_eq!(Settings::load(&file), Settings::default());

        let settings = Settings {
            ui_scale: 1.2,
            panels: BTreeMap::from([("sidebar".to_string(), 250.)]),
            preview: BTreeMap::from([("markdown".to_string(), true)]),
            pinned_tab: true,
            shown_submodules: BTreeSet::from(["atlas".to_string()]),
            hide_sidebar: true,
            last_open: Some(tmp.path().join("atlas")),
            window: Some(WindowPlace {
                x: 40.,
                y: 30.,
                width: 1200.,
                height: 800.,
                maximized: true,
            }),
            commit_scopes: BTreeMap::from([("atlas".to_string(), Scope::Head)]),
        };
        settings.save(&file).unwrap();
        assert_eq!(Settings::load(&file), settings);

        fs::write(&file, "\u{feff}{\"ui_scale\": 1.5}").unwrap();
        assert_eq!(Settings::load(&file).ui_scale, 1.5);
        fs::write(&file, "{ not json").unwrap();
        assert_eq!(Settings::load(&file), Settings::default());
        fs::write(&file, r#"{"ui_scale": 9}"#).unwrap();
        assert_eq!(Settings::load(&file).ui_scale, MAX_SCALE);
    }

    #[test]
    fn the_theme_grit_0_8_saved_is_read_once_for_dg_ui() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("settings.json");
        assert_eq!(LegacyTheme::load(&file), None);
        fs::write(&file, r#"{"ui_scale": 1.2}"#).unwrap();
        assert_eq!(LegacyTheme::load(&file), None);
        fs::write(
            &file,
            "\u{feff}{\"theme\": \"dark\", \"dark_theme\": \"Nord\", \"ui_scale\": 1.2}",
        )
        .unwrap();
        let legacy = LegacyTheme::load(&file).unwrap();
        assert_eq!(legacy.theme.as_deref(), Some("dark"));
        assert_eq!(legacy.light_theme, None);
        assert_eq!(legacy.dark_theme.as_deref(), Some("Nord"));
        // Settings ignores the old fields, and drops them at the next save.
        assert_eq!(Settings::load(&file).ui_scale, 1.2);
    }

    #[test]
    fn commit_scope_is_kept_per_folder_and_every_branch_is_not_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = (tmp.path().join("a"), tmp.path().join("b"));
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        let mut settings = Settings::default();
        assert_eq!(settings.commit_scope(&a), Scope::All);
        settings.set_commit_scope(&a, Scope::branch("main", false));
        settings.set_commit_scope(&b, Scope::Head);
        assert_eq!(settings.commit_scope(&a), Scope::branch("main", false));
        assert_eq!(settings.commit_scope(&b), Scope::Head);
        if cfg!(windows) {
            let upper = PathBuf::from(a.to_string_lossy().to_uppercase());
            assert_eq!(settings.commit_scope(&upper), Scope::branch("main", false));
        }
        settings.set_commit_scope(&a, Scope::All);
        assert_eq!(settings.commit_scopes.len(), 1);
    }

    #[test]
    fn a_shown_submodule_is_kept_and_hiding_it_hides_the_ones_inside_it() {
        let tmp = tempfile::tempdir().unwrap();
        let outer = tmp.path().join("app").join("libs");
        let inner = outer.join("deep");
        let other = tmp.path().join("app").join("libs-two");
        for dir in [&inner, &other] {
            fs::create_dir_all(dir).unwrap();
        }
        let mut settings = Settings::default();
        assert!(!settings.submodule_shown(&outer));
        settings.show_submodule(&outer);
        settings.show_submodule(&inner);
        settings.show_submodule(&other);
        assert!(settings.submodule_shown(&inner));
        if cfg!(windows) {
            let upper = PathBuf::from(outer.to_string_lossy().to_uppercase());
            assert!(settings.submodule_shown(&upper));
        }
        settings.hide_submodule(&outer);
        assert!(!settings.submodule_shown(&outer));
        assert!(!settings.submodule_shown(&inner));
        // A folder whose name only starts the same stays.
        assert!(settings.submodule_shown(&other));
    }

    #[test]
    fn a_split_keeps_its_share_and_starts_in_half() {
        let mut settings = Settings::default();
        assert_eq!(settings.panel_share("unstaged_share"), 0.5);
        settings.set_panel_share("unstaged_share", 300., 100.);
        assert_eq!(settings.panel_share("unstaged_share"), 0.75);
        for (first, second) in [(0., 0.), (0., 100.), (100., 0.), (f32::NAN, 1.)] {
            settings.set_panel_share("unstaged_share", first, second);
            assert_eq!(settings.panel_share("unstaged_share"), 0.75);
        }
        // A hand-edited file may hold anything.
        for bad in [-1., 0., 1., 300., f32::NAN] {
            settings.panels.insert("unstaged_share".into(), bad);
            assert_eq!(settings.panel_share("unstaged_share"), 0.5);
        }
    }

    #[test]
    fn scale_steps_stay_round() {
        let mut scale = 1.0;
        for _ in 0..3 {
            scale = clamp_scale(scale + SCALE_STEP);
        }
        assert!((scale - 1.3).abs() < 1e-6, "{scale}");
        assert_eq!(clamp_scale(0.1), MIN_SCALE);
        assert_eq!(clamp_scale(f32::NAN), 1.0);
    }
}

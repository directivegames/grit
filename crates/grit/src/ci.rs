//! The CI status of every work folder, shared by the repo list and the repo
//! views. The reads run off the UI thread; see `grit_core::ci`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use gpui_kit::component::Sizable as _;
use gpui_kit::*;
use grit_core::ci::{self, State, Status, Target};

pub struct Ci {
    statuses: HashMap<PathBuf, (Target, Status)>,
    /// Each GitHub host's token, found once and kept in memory only.
    tokens: Arc<Mutex<HashMap<String, String>>>,
    /// Folders asked about while a check was running, checked after it.
    again: Vec<PathBuf>,
    _check: Option<Task<()>>,
}

struct Shared(Entity<Ci>);

impl Global for Shared {}

/// The one CI store, made the first time it is needed.
pub fn store(cx: &mut App) -> Entity<Ci> {
    if let Some(shared) = cx.try_global::<Shared>() {
        return shared.0.clone();
    }
    let ci = cx.new(|_| Ci {
        statuses: HashMap::new(),
        tokens: Arc::default(),
        again: Vec::new(),
        _check: None,
    });
    cx.set_global(Shared(ci.clone()));
    ci
}

impl Ci {
    /// The last status read for the work folder at `path`.
    pub fn status(&self, path: &Path) -> Option<&(Target, Status)> {
        self.statuses.get(path)
    }

    /// The overall state of each folder that has CI, for the repo list.
    pub fn states(&self) -> HashMap<PathBuf, State> {
        self.statuses
            .iter()
            .map(|(path, (_, status))| (path.clone(), status.state))
            .collect()
    }

    /// Reads the CI status of `folders` again, in the background. Errors
    /// stay quiet, as for the background fetch: a folder with no status
    /// just shows no mark.
    pub fn check(&mut self, folders: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self._check.is_some() {
            for folder in folders {
                if !self.again.contains(&folder) {
                    self.again.push(folder);
                }
            }
            return;
        }
        if folders.is_empty() {
            return;
        }
        let tokens = self.tokens.clone();
        let asked = folders.clone();
        let task = cx.background_spawn(async move {
            let mut known = tokens.lock().map(|t| t.clone()).unwrap_or_default();
            let (found, _errors) = ci::check_all(&folders, &mut known);
            if let Ok(mut t) = tokens.lock() {
                *t = known;
            }
            found
        });
        self._check = Some(cx.spawn(async move |this, cx| {
            let mut found = task.await;
            let _ = this.update(cx, |this, cx| {
                this._check = None;
                let mut changed = false;
                for folder in asked {
                    let new = found.remove(&folder);
                    if this.statuses.get(&folder) != new.as_ref() {
                        changed = true;
                        match new {
                            Some(status) => this.statuses.insert(folder, status),
                            None => this.statuses.remove(&folder),
                        };
                    }
                }
                if changed {
                    cx.notify();
                }
                let again = std::mem::take(&mut this.again);
                this.check(again, cx);
            });
        }));
    }
}

/// The icon for a state: a tick, a cross, or a dot while it runs.
pub fn icon(state: State) -> &'static str {
    match state {
        State::Passed => "icons/check.svg",
        State::Failed => "icons/x.svg",
        State::Running => "icons/circle-dot.svg",
    }
}

pub fn color(state: State, theme: &gpui_kit::component::Theme) -> Hsla {
    match state {
        State::Passed => theme.success,
        State::Failed => theme.danger,
        State::Running => theme.warning,
    }
}

/// The mark after a work folder's name in the repo list.
pub fn mark(state: State, theme: &gpui_kit::component::Theme) -> impl IntoElement {
    gpui_kit::component::Icon::empty()
        .path(icon(state))
        .xsmall()
        .text_color(color(state, theme))
}

/// A few words on how the checks went, such as `1 of 6 failed`.
pub fn summary(status: &Status) -> String {
    let total = status.total.max(status.checks.len());
    match status.state {
        // Skipped checks did not run, so they are not counted as passed.
        State::Passed => match status.count(State::Passed) {
            0 | 1 => "passed".into(),
            n => format!("{n} passed"),
        },
        State::Failed => format!("{} of {total} failed", status.count(State::Failed).max(1)),
        State::Running => format!("{} of {total} running", status.count(State::Running).max(1)),
    }
}

//! The Files tab's tree: every file and folder in the work folder, as on
//! disk. Folders are read when they are opened, off the UI thread, so a
//! huge folder nobody opens costs nothing. Files git ignores are dimmed and
//! changed files carry their status letter. The picked file's text shows in
//! the tab's other pane. The search box over the tree finds files by name in
//! the whole work folder.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState, MoveDown};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use grit_core::files::{self, FolderEntry};
use grit_core::preview::{Version, Versions};
use grit_core::status::{FileState, Status};

use crate::diff_view::{DiffView, FILE_ROW_HEIGHT, PreviewFile, selection_color, tint_header};
use crate::file_menu::file_items;
use crate::nav;
use crate::zoom::upx;

pub enum FilesEvent {
    /// Show the commits that changed this file.
    ShowHistory(String),
    /// Show the commits that changed any file in this folder.
    ShowFolderHistory(String),
}

/// The most search results shown.
const MAX_RESULTS: usize = 2000;

/// A row on screen: an entry of an open folder, at its depth, or a search
/// result.
struct Row {
    entry: FolderEntry,
    depth: usize,
}

pub struct FilesPanel {
    /// The panel's frame in the repo view, for the tinted header.
    pub frame: FocusHandle,
    repo: PathBuf,
    /// The folders read so far, by path ("" is the top).
    folders: HashMap<String, Vec<FolderEntry>>,
    /// The folders shown open.
    open: HashSet<String>,
    /// The rows of the open folders, top to bottom.
    rows: Vec<Row>,
    /// The picked row, by path, so it stays picked when rows come and go.
    selected: Option<String>,
    /// Local changes by path, and the folders that hold any.
    changed: HashMap<String, FileState>,
    changed_dirs: HashSet<String>,
    error: Option<SharedString>,
    diff: Entity<DiffView>,
    scroll: UniformListScrollHandle,
    list_focus: FocusHandle,
    /// Reads of folders under way; dropping one stops it.
    _reads: HashMap<String, Task<()>>,
    _file_task: Option<Task<()>>,
    search_box: Entity<InputState>,
    /// What the search found, shown in place of the tree; `None` without a
    /// search.
    results: Option<Vec<Row>>,
    /// Every file's path, read once per search and kept until files change.
    all_files: Option<Arc<Vec<String>>>,
    /// Under the search box: still searching, or how many were found.
    search_note: Option<SharedString>,
    /// Scroll the picked row into view once the folders above it are read.
    reveal: bool,
    _search_task: Option<Task<()>>,
    _subscription: Subscription,
}

impl EventEmitter<FilesEvent> for FilesPanel {}

impl FilesPanel {
    pub fn new(repo: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_box = cx.new(|cx| InputState::new(window, cx).placeholder("Search files"));
        let subscription = cx.subscribe(&search_box, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.start_search(cx);
            }
        });
        Self {
            frame: cx.focus_handle(),
            repo,
            folders: HashMap::new(),
            open: HashSet::new(),
            rows: Vec::new(),
            selected: None,
            changed: HashMap::new(),
            changed_dirs: HashSet::new(),
            error: None,
            diff: cx.new(DiffView::new),
            scroll: UniformListScrollHandle::new(),
            list_focus: cx.focus_handle(),
            _reads: HashMap::new(),
            _file_task: None,
            search_box,
            results: None,
            all_files: None,
            search_note: None,
            reveal: false,
            _search_task: None,
            _subscription: subscription,
        }
    }

    /// The rows on screen: the search results while searching, else the tree.
    fn shown(&self) -> &[Row] {
        self.results.as_deref().unwrap_or(&self.rows)
    }

    /// The search box over the tree, for Ctrl+F.
    pub fn search_box(&self) -> Entity<InputState> {
        self.search_box.clone()
    }

    /// Puts the keys in `search_box`, with its text picked.
    pub fn focus_search(search_box: &Entity<InputState>, window: &mut Window, cx: &mut App) {
        search_box.update(cx, |b, cx| {
            b.focus(window, cx);
            b.select_all(window, cx);
        });
    }

    /// Searches the file names for the search box's text, off the UI
    /// thread, a moment after the last key so typing stays smooth.
    fn start_search(&mut self, cx: &mut Context<Self>) {
        let query = self.search_box.read(cx).value().trim().to_string();
        if query.is_empty() {
            self._search_task = None;
            self.results = None;
            self.search_note = None;
            self.reveal = true;
            self.reveal_selected(cx);
            cx.notify();
            return;
        }
        if self.results.is_none() {
            self.search_note = Some("Searching…".into());
        }
        let repo = self.repo.clone();
        let cached = self.all_files.clone();
        self._search_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            let task = cx.background_spawn(async move {
                let all = match cached {
                    Some(all) => all,
                    None => Arc::new(files::all(&repo)?),
                };
                let found = files::search(&all, &query, MAX_RESULTS + 1);
                anyhow::Ok((all, found))
            });
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok((all, found)) => {
                        this.all_files = Some(all);
                        this.search_note = Some(match found.len() {
                            0 => "No files match".into(),
                            1 => "1 file".into(),
                            n if n > MAX_RESULTS => format!("First {MAX_RESULTS} files").into(),
                            n => format!("{n} files").into(),
                        });
                        this.results = Some(
                            found
                                .into_iter()
                                .take(MAX_RESULTS)
                                .map(|path| Row {
                                    entry: FolderEntry {
                                        name: path.rsplit('/').next().unwrap_or(&path).to_string(),
                                        path,
                                        is_dir: false,
                                        ignored: false,
                                    },
                                    depth: 0,
                                })
                                .collect(),
                        );
                        this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    }
                    Err(err) => {
                        this.results = Some(Vec::new());
                        this.search_note = Some(format!("{err:#}").into());
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Empties the search box, which shows the tree again, opened to the
    /// file picked in the results.
    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_box
            .update(cx, |b, cx| b.set_value("", window, cx));
        self.start_search(cx);
    }

    /// Opens the folders above the picked file, reading those not read yet,
    /// and scrolls to it once its row is there.
    fn reveal_selected(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.selected.clone() else {
            return;
        };
        let mut folder = path.as_str();
        while let Some((parent, _)) = folder.rsplit_once('/') {
            self.open.insert(parent.to_string());
            if !self.folders.contains_key(parent) && !self._reads.contains_key(parent) {
                self.read_folder(parent.to_string(), cx);
            }
            folder = parent;
        }
        self.rebuild_rows();
    }

    pub fn diff(&self) -> Entity<DiffView> {
        self.diff.clone()
    }

    pub fn list_focus(&self) -> FocusHandle {
        self.list_focus.clone()
    }

    /// Whether a file is picked, so its text shows.
    pub fn has_file(&self) -> bool {
        self.selected_row().is_some_and(|r| !r.entry.is_dir)
    }

    /// Reads the top folder the first time the tab shows.
    pub fn activate(&mut self, cx: &mut Context<Self>) {
        if !self.folders.contains_key("") && !self._reads.contains_key("") {
            self.read_folder(String::new(), cx);
        }
    }

    /// Reads every folder read so far again, and the picked file, as after
    /// F5 or a change in the work folder.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.all_files = None;
        if self.results.is_some() {
            self.start_search(cx);
        }
        let folders: Vec<String> = self.folders.keys().cloned().collect();
        for folder in folders {
            self.read_folder(folder, cx);
        }
        if self.has_file() {
            self.show_selected(cx);
        }
    }

    /// Takes the local changes from the status, to mark files and the
    /// folders above them. A change in them means files changed on disk:
    /// read the open folders again.
    pub fn set_status(&mut self, status: &Status, cx: &mut Context<Self>) {
        let mut changed = HashMap::new();
        for entry in status.unstaged.iter().chain(&status.staged) {
            changed.entry(entry.path.clone()).or_insert(entry.state);
        }
        if changed == self.changed {
            return;
        }
        self.changed_dirs = changed
            .keys()
            .flat_map(|path| {
                let mut dirs = Vec::new();
                let mut rest = path.as_str();
                while let Some((dir, _)) = rest.rsplit_once('/') {
                    dirs.push(dir.to_string());
                    rest = dir;
                }
                dirs
            })
            .collect();
        self.changed = changed;
        if !self.folders.is_empty() {
            self.refresh(cx);
        }
        cx.notify();
    }

    fn read_folder(&mut self, folder: String, cx: &mut Context<Self>) {
        let repo = self.repo.clone();
        let path = folder.clone();
        let task = cx.background_spawn(async move { files::list(&repo, &path) });
        let key = folder.clone();
        let slot = folder.clone();
        let read = cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this._reads.remove(&key);
                match result {
                    Ok(entries) => {
                        this.folders.insert(key, entries);
                        if folder.is_empty() {
                            this.error = None;
                        }
                    }
                    // A folder deleted since: forget it and what was under it.
                    Err(err) => {
                        if folder.is_empty() {
                            this.error = Some(format!("{err:#}").into());
                        }
                        let prefix = format!("{folder}/");
                        this.folders
                            .retain(|f, _| f != &folder && !f.starts_with(&prefix));
                        this.open
                            .retain(|f| f != &folder && !f.starts_with(&prefix));
                    }
                }
                this.rebuild_rows();
                cx.notify();
            });
        });
        self._reads.insert(slot, read);
    }

    /// Lays out the rows of the open folders, depth first.
    fn rebuild_rows(&mut self) {
        fn add(panel: &FilesPanel, folder: &str, depth: usize, rows: &mut Vec<Row>) {
            let Some(entries) = panel.folders.get(folder) else {
                return;
            };
            for entry in entries {
                rows.push(Row {
                    entry: entry.clone(),
                    depth,
                });
                if entry.is_dir && panel.open.contains(&entry.path) {
                    add(panel, &entry.path, depth + 1, rows);
                }
            }
        }
        let mut rows = Vec::new();
        add(self, "", 0, &mut rows);
        self.rows = rows;
        if self.reveal
            && self.results.is_none()
            && let Some(ix) = self.selected_ix()
        {
            self.reveal = false;
            self.scroll.scroll_to_item(ix, ScrollStrategy::Center);
        }
    }

    fn selected_ix(&self) -> Option<usize> {
        let path = self.selected.as_ref()?;
        self.shown().iter().position(|r| &r.entry.path == path)
    }

    fn selected_row(&self) -> Option<&Row> {
        self.selected_ix().and_then(|ix| self.shown().get(ix))
    }

    /// Opens or closes a folder.
    fn toggle(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.open.remove(path) {
            self.open.insert(path.to_string());
            if !self.folders.contains_key(path) {
                self.read_folder(path.to_string(), cx);
            }
        }
        self.rebuild_rows();
        cx.notify();
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some((path, is_dir)) = self
            .shown()
            .get(ix)
            .map(|row| (row.entry.path.clone(), row.entry.is_dir))
        else {
            return;
        };
        self.selected = Some(path);
        self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        if is_dir {
            self._file_task = None;
            self.diff.update(cx, |d, cx| d.clear(cx));
        } else {
            self.show_selected(cx);
        }
        cx.notify();
    }

    /// Reads the picked file off the UI thread and shows it.
    fn show_selected(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.selected.clone() else {
            return;
        };
        let repo = self.repo.clone();
        let file = PreviewFile {
            repo: repo.clone(),
            path: path.clone(),
            versions: work_version(&path),
        };
        let read_path = path.clone();
        let task = cx.background_spawn(async move {
            files::read(&repo, &read_path).map_err(|e| format!("{e:#}"))
        });
        self._file_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.diff
                    .update(cx, |d, cx| d.set(path, result, Some(file), cx));
            });
        }));
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        // Escape leaves the results for the tree, at the file picked.
        if key == "escape" && self.results.is_some() {
            cx.stop_propagation();
            self.clear_search(window, cx);
            return;
        }
        let current = self.selected_ix();
        match (key, current.and_then(|ix| self.shown().get(ix))) {
            // Right opens a folder, then goes into it; Left closes it, then
            // goes up to the folder it is in.
            ("right", Some(row)) if row.entry.is_dir => {
                cx.stop_propagation();
                let path = row.entry.path.clone();
                if self.open.contains(&path) {
                    if let Some(ix) = current {
                        self.select(ix + 1, cx);
                    }
                } else {
                    self.toggle(&path, cx);
                }
                return;
            }
            ("left", Some(row)) => {
                cx.stop_propagation();
                let path = row.entry.path.clone();
                if row.entry.is_dir && self.open.contains(&path) {
                    self.toggle(&path, cx);
                } else if let Some((parent, _)) = path.rsplit_once('/')
                    && let Some(ix) = self.shown().iter().position(|r| r.entry.path == parent)
                {
                    self.select(ix, cx);
                }
                return;
            }
            ("enter", Some(row)) if row.entry.is_dir => {
                cx.stop_propagation();
                let path = row.entry.path.clone();
                self.toggle(&path, cx);
                return;
            }
            _ => {}
        }
        let len = self.shown().len();
        let page = nav::page(&self.scroll, len);
        let Some(next) = nav::step(key, current, len, page) else {
            return;
        };
        cx.stop_propagation();
        self.select(next, cx);
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let focused = self.list_focus.is_focused(window);
        let selected = self.selected_ix();
        let panel = cx.entity().downgrade();
        let searching = self.results.is_some();
        range
            .filter_map(|ix| self.shown().get(ix).map(|row| (ix, row)))
            .map(|(ix, row)| {
                let entry = &row.entry;
                let state = self.changed.get(&entry.path).copied();
                let dir_changed = entry.is_dir && self.changed_dirs.contains(&entry.path);
                let (letter, color) = match state {
                    Some(state) => (state.letter(), state_color(state, &theme)),
                    None => ("", theme.foreground),
                };
                let name_color = if state.is_some() {
                    color
                } else if dir_changed {
                    theme.warning
                } else {
                    theme.foreground
                };
                let indent = upx(8. + 14. * row.depth as f32);
                let (chevron, icon, icon_color) = if entry.is_dir {
                    let chevron = if self.open.contains(&entry.path) {
                        "icons/chevron-down.svg"
                    } else {
                        "icons/chevron-right.svg"
                    };
                    (Some(chevron), "icons/folder-solid.svg", folder_color())
                } else {
                    (None, "icons/file.svg", theme.muted_foreground)
                };
                let is_selected = selected == Some(ix);
                let path = entry.path.clone();
                let is_dir = entry.is_dir;
                h_flex()
                    .id(ix)
                    .w_full()
                    .h(upx(FILE_ROW_HEIGHT))
                    .pl(indent)
                    .pr_2()
                    .gap_1p5()
                    .text_sm()
                    .when(is_selected, |el| el.bg(selection_color(focused, &theme)))
                    .when(!is_selected, |el| el.hover(|s| s.bg(theme.list_hover)))
                    .child(match chevron {
                        Some(chevron) => Icon::empty()
                            .path(chevron)
                            .xsmall()
                            .text_color(theme.muted_foreground)
                            .into_any_element(),
                        None => div().flex_none().w(upx(12.)).into_any_element(),
                    })
                    .child(Icon::empty().path(icon).small().text_color(icon_color))
                    .child(
                        div()
                            .flex_none()
                            .when(!searching, |el| el.flex_shrink_1().min_w_0().truncate())
                            .text_color(name_color)
                            .child(entry.name.clone()),
                    )
                    .when(searching, |el| {
                        let folder = entry.path.rsplit_once('/').map_or("", |(d, _)| d);
                        el.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(folder.to_string()),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(color)
                            .child(letter),
                    )
                    .when(entry.ignored, |el| el.opacity(0.5))
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        this.select(ix, cx);
                        // A click opens or closes a folder; the second
                        // click of a double-click is not another one.
                        if is_dir && event.click_count() == 1 {
                            let path = path.clone();
                            this.toggle(&path, cx);
                        }
                    }))
                    .context_menu({
                        let (repo, path, panel) =
                            (self.repo.clone(), entry.path.clone(), panel.clone());
                        move |menu, _, _| {
                            if is_dir {
                                let (folder, panel) = (path.clone(), panel.clone());
                                return folder_items(menu, repo.join(&path), move |_, cx| {
                                    let folder = folder.clone();
                                    let _ = panel.update(cx, |_, cx| {
                                        cx.emit(FilesEvent::ShowFolderHistory(folder))
                                    });
                                });
                            }
                            let (path, panel) = (path.clone(), panel.clone());
                            file_items(
                                menu,
                                repo.clone(),
                                path.clone(),
                                work_version(&path),
                                move |_, cx| {
                                    let path = path.clone();
                                    let _ = panel
                                        .update(cx, |_, cx| cx.emit(FilesEvent::ShowHistory(path)));
                                },
                                None,
                            )
                        }
                    })
                    .into_any_element()
            })
            .collect()
    }
}

impl FilesPanel {
    /// The search box, which hands Down and Enter to the results and clears
    /// itself on Escape, and what the search found.
    fn render_search_bar(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let input = div()
            .flex_1()
            .min_w_0()
            .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
                cx.stop_propagation();
                this.enter_list(window, cx);
            }))
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                cx.stop_propagation();
                this.enter_list(window, cx);
            }))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                cx.stop_propagation();
                this.clear_search(window, cx);
                window.focus(&this.list_focus, cx);
            }))
            .child(
                Input::new(&self.search_box).small().cleanable(true).prefix(
                    Icon::empty()
                        .path("icons/search.svg")
                        .small()
                        .text_color(theme.muted_foreground),
                ),
            );
        h_flex()
            .flex_none()
            .gap_2()
            .px_2()
            .py_1()
            .text_xs()
            .text_color(theme.muted_foreground)
            .border_b_1()
            .border_color(theme.border)
            .child(input)
            .children(
                self.search_note
                    .clone()
                    .map(|note| div().flex_none().child(note)),
            )
    }

    /// Gives the list the keys, picking its first row if none is.
    fn enter_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.list_focus, cx);
        if self.selected_ix().is_none() && !self.shown().is_empty() {
            self.select(0, cx);
        }
    }
}

/// Only the work folder's copy, for the preview and Open.
fn work_version(path: &str) -> Versions {
    Versions {
        before: None,
        after: Some(Version::WorkFolder(path.to_string())),
    }
}

/// Show in Explorer (Finder) and Copy path, for a folder.
fn folder_items(
    menu: gpui_kit::component::menu::PopupMenu,
    folder: PathBuf,
    show_history: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui_kit::component::menu::PopupMenu {
    let reveal = if cfg!(target_os = "macos") {
        "Show in Finder"
    } else {
        "Show in Explorer"
    };
    let copy = folder.clone();
    menu.item(
        PopupMenuItem::new("Show history").on_click(move |_, window, cx| show_history(window, cx)),
    )
    .separator()
    .item(PopupMenuItem::new(reveal).on_click(move |_, _, cx| {
        cx.open_with_system(&folder);
    }))
    .item(PopupMenuItem::new("Copy path").on_click(move |_, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(copy.display().to_string()));
    }))
}

fn state_color(state: FileState, theme: &gpui_kit::component::Theme) -> Hsla {
    match state {
        FileState::Untracked | FileState::Added => theme.success,
        FileState::Deleted | FileState::Conflicted => theme.danger,
        FileState::Renamed => theme.info,
        _ => theme.warning,
    }
}

/// The repo list's folder yellow.
fn folder_color() -> Hsla {
    hsla(42. / 360., 0.92, 0.62, 1.)
}

impl Render for FilesPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let focused = self.frame.contains_focused(window, cx);
        let name = self.repo.file_name().map_or_else(
            || self.repo.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let body = if let Some(err) = self.error.clone() {
            div()
                .p_4()
                .text_sm()
                .text_color(theme.danger)
                .child(err)
                .into_any_element()
        } else if self.shown().is_empty() {
            let text = if self.results.is_some() {
                ""
            } else if self.folders.contains_key("") {
                "The folder is empty."
            } else {
                "Reading the folder…"
            };
            div()
                .p_4()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(text)
                .into_any_element()
        } else {
            uniform_list(
                "files-tree",
                self.shown().len(),
                cx.processor(|this, range, window, cx| this.render_rows(range, window, cx)),
            )
            .track_scroll(&self.scroll)
            .size_full()
            .into_any_element()
        };
        v_flex()
            .size_full()
            .track_focus(&self.frame)
            // Like the Commits tab: the search box on top, then the tinted
            // header over the list.
            .child(self.render_search_bar(cx))
            .child(
                tint_header(h_flex(), focused, &theme)
                    .flex_none()
                    .h(upx(24.))
                    .px_2()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .border_b_1()
                    .border_color(theme.border)
                    .child(name),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .track_focus(&self.list_focus)
                    .on_key_down(cx.listener(Self::on_key_down))
                    .child(body),
            )
    }
}

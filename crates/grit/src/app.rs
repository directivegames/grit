//! The window: tracked repos and their worktrees on the left, the selected
//! one on the right, both always on screen.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use gpui_kit::component::TitleBar;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::tree::{TreeEvent, TreeItem, TreeState, tree};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, Theme, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::zoom::upx;
use grit_core::library::{Added, Entry, Library};
use grit_core::repo::{self, Worktree};
use grit_core::settings::{self, SCALE_STEP, Settings, ThemeChoice};

use crate::ci::Ci;
use crate::confirm::{Question, confirm};
use crate::diff_view::tree_selection;
use crate::prefs;
use crate::skin::{self, Part};
use grit_core::submodule::{self, Submodule};
use grit_core::{remote, status, worktree};

use crate::repo_view::{Page, RemoteOp, RepoView, RepoViewEvent};
use crate::theme_picker::{Pick, ThemePicker, ThemePickerEvent, apply_pick};
use crate::updater::Updater;
use crate::zoom;

/// What a row in the left pane stands for.
#[derive(Clone)]
enum Node {
    /// A folder added as a group, or a folder inside one.
    Folder { path: PathBuf },
    /// A repo's main work folder, one of its linked worktrees, or a submodule.
    WorkFolder {
        path: PathBuf,
        branch: Option<String>,
        kind: FolderKind,
        /// Gone from disk, or a submodule that is not checked out yet.
        missing: bool,
        /// For a submodule: the work folder that holds it, and its path in there.
        parent: Option<(PathBuf, String)>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FolderKind {
    Main,
    Linked,
    Submodule,
}

/// What [`read_folders`] found.
#[derive(Default)]
struct Folders {
    worktrees: Vec<(PathBuf, Vec<Worktree>)>,
    submodules: Vec<(PathBuf, Vec<Submodule>)>,
}

pub struct GritApp {
    library: Library,
    library_file: PathBuf,
    /// Worktrees per tracked repo, filled in the background.
    worktrees: HashMap<PathBuf, Vec<Worktree>>,
    /// Submodules per work folder, filled with the worktrees.
    submodules: HashMap<PathBuf, Vec<Submodule>>,
    tree: Entity<TreeState>,
    /// The tree shows only the pinned repos and folders.
    pinned_tab: bool,
    /// The submodules the tree shows, by `settings::folder_key`. The others
    /// show only while the filter finds them.
    shown_submodules: BTreeSet<String>,
    /// The left pane and everything in it, to tell whether Ctrl+1 and
    /// Ctrl+2 switch its tabs or the repo view's.
    sidebar_focus: FocusHandle,
    /// The repo list's frame, outlined while the keys are in the list.
    sidebar_frame: FocusHandle,
    /// Rows on the Repos tab that are pinned, to mark them.
    pinned_rows: Rc<HashSet<SharedString>>,
    /// Tree row id → what the row stands for. Rebuilt with the tree.
    nodes: Rc<HashMap<SharedString, Node>>,
    /// Rows the user folded. Everything else starts unfolded.
    collapsed: HashSet<SharedString>,
    /// The filter box above the tree, and its text in lower case.
    filter: Entity<InputState>,
    query: String,
    selected: Option<PathBuf>,
    /// The work folder open before the one open now, for Ctrl+Tab.
    previous: Option<PathBuf>,
    /// One view per work folder opened so far, so going back to a repo is instant.
    views: HashMap<PathBuf, Entity<RepoView>>,
    status: Option<SharedString>,
    /// The update offer, shown in the status bar.
    updater: Entity<Updater>,
    /// The refresh button's scan runs, so the button spins.
    rescanning: bool,
    /// Any scan of the repo list runs, the button's or one of its own.
    scanning: bool,
    /// When the last scan of the repo list started.
    scanned_at: Option<Instant>,
    /// The window is in front, so the list scans itself now and then.
    window_active: bool,
    /// The window's own focus, so its shortcuts work before anything is clicked.
    focus: FocusHandle,
    /// Work folders with local changes, marked with `*` in the list.
    changed: Rc<HashSet<PathBuf>>,
    /// Commits to push and to pull on each work folder's checked-out
    /// branch, shown after its name. Folders with neither are left out.
    counts: Rc<HashMap<PathBuf, (u32, u32)>>,
    _check_changes: Option<Task<()>>,
    /// The CI status of every work folder; see [`crate::ci`].
    ci: Entity<Ci>,
    /// When grit last read every folder's CI status, and how many folders
    /// there were, so a new folder is read without waiting.
    ci_checked: Option<(Instant, usize)>,
    /// When grit last tried to fetch each repo in the background, so a
    /// fetch that fails waits as long as one that works.
    fetch_tries: HashMap<PathBuf, SystemTime>,
    /// The background fetch: a timer that wakes every minute, and the
    /// fetches it started, while they run.
    _fetch_timer: Option<Task<()>>,
    fetching: Option<Task<()>>,
    /// A submodule being initialized, to open once it is checked out.
    open_after_load: Option<PathBuf>,
    /// The work folder open when grit last closed, to open again once the
    /// worktrees and submodules are read.
    restore: Option<PathBuf>,
    /// The list under the theme button, and whether it is open.
    theme_picker: Entity<ThemePicker>,
    theme_open: bool,
    /// The repo list is hidden. Ctrl+P and Ctrl+Left show it again, and Space
    /// while `SPACE_HIDES_REPO_LIST` is on.
    hide_sidebar: bool,
    /// What had the keys before Space showed the repo list, to have them
    /// again when it hides.
    focus_before_list: Option<FocusHandle>,
    /// When the repo list started sliding in or out, while it is moving.
    sidebar_slide: Option<Instant>,
    _save_place: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

actions!(grit, [NextPanel, PreviousPanel, NextPage, PreviousPage]);

/// Ctrl+Left and Ctrl+Right (⌘ on macOS) move between the panels. They
/// are key bindings rather than key listeners, so that a text box's own
/// binding, which moves by word, comes first while it has the keys. The
/// shell keeps them too.
///
/// Ctrl+Up and Ctrl+Down move in the repo list and the refs tree as Up and
/// Down do, so Ctrl can stay held after moving to one. The other lists
/// read the arrow keys whatever modifiers are held.
///
/// Tab and Shift+Tab go to the next or previous tab of the repo (Local
/// changes, Commits, Files, Stats). Text boxes bind Tab
/// themselves, so theirs comes first; the shell and popovers keep it.
pub fn bind_keys(cx: &mut App) {
    use gpui_kit::base::actions::{SelectDown, SelectUp};
    // GPUI's key bindings do not take `secondary-`.
    let [left, right, up, down] = if cfg!(target_os = "macos") {
        ["cmd-left", "cmd-right", "cmd-up", "cmd-down"]
    } else {
        ["ctrl-left", "ctrl-right", "ctrl-up", "ctrl-down"]
    };
    let context = Some("GritApp && !Terminal");
    cx.bind_keys([
        KeyBinding::new(right, NextPanel, context),
        KeyBinding::new(left, PreviousPanel, context),
        KeyBinding::new("tab", NextPage, Some(PAGE_KEYS)),
        KeyBinding::new("shift-tab", PreviousPage, Some(PAGE_KEYS)),
        KeyBinding::new(up, SelectUp, Some("Tree")),
        KeyBinding::new(down, SelectDown, Some("Tree")),
    ]);
}

/// Where Tab and Shift+Tab switch the repo's tabs.
const PAGE_KEYS: &str = "GritApp && !Terminal && !Input && !Popover && !PopoverContent";

/// Whether Space hides and shows the repo list. Off for now: Ctrl+Left and
/// Ctrl+Right move between the panels instead. With it off, the list always shows, even if
/// it was hidden when grit last closed.
const SPACE_HIDES_REPO_LIST: bool = false;

/// The menu item and button that take a submodule off the repo list.
const HIDE_SUBMODULE: &str = "Hide from the list";

/// How often grit looks for repos to fetch in the background, and how
/// long pinned repos and the rest go between fetches.
const FETCH_LOOK: Duration = Duration::from_secs(60);
/// The shortest time between two scans of the repo list that grit starts
/// on its own.
const AUTO_SCAN_GAP: Duration = Duration::from_secs(30);
const FETCH_PINNED: Duration = Duration::from_secs(5 * 60);
const FETCH_OTHERS: Duration = Duration::from_secs(30 * 60);

/// How often grit reads the CI status of every repo in the list.
const CI_EVERY: Duration = Duration::from_secs(5 * 60);

/// How long the repo list takes to slide in or out.
const SIDEBAR_SLIDE: Duration = Duration::from_millis(220);

/// How far the slide has gone, from 0 to 1, at time `t` from 0 to 1: quick
/// at first and slowing to a stop, without a big jump in the first frame
/// when frames are slow.
fn slide_ease(t: f32) -> f32 {
    (t.clamp(0., 1.) * std::f32::consts::FRAC_PI_2).sin()
}

/// The time at which [`slide_ease`] has gone `done` of the way.
fn slide_ease_inverse(done: f32) -> f32 {
    done.clamp(0., 1.).asin() / std::f32::consts::FRAC_PI_2
}

/// The repo list file. `GRIT_LIBRARY` points grit at another one, for tests.
/// The settings live next to it.
pub fn library_file() -> PathBuf {
    std::env::var_os("GRIT_LIBRARY")
        .map(PathBuf::from)
        .or_else(|| Library::default_file().ok())
        .unwrap_or_else(|| PathBuf::from("grit-library.json"))
}

impl GritApp {
    /// Needs [`prefs::init`] first, which `main` calls before it opens the
    /// window so the window opens where it was.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let library_file = library_file();
        let (library, status) = match Library::load(&library_file) {
            Ok(library) => (library, None),
            Err(err) => (Library::default(), Some(format!("{err:#}").into())),
        };
        let settings = prefs::get(cx).clone();
        zoom::set_scale(settings.ui_scale, cx);
        zoom::load_themes(cx);
        let skin_problems = skin::load(&library_file, cx);
        let status = if skin_problems.is_empty() {
            status
        } else {
            Some(skin_problems.join(" · ").into())
        };
        zoom::set_theme(&settings, window, cx);
        let tree = cx.new(|cx| TreeState::new(cx));
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter repos"));
        let updater = cx.new(Updater::new);
        let theme_picker = cx.new(ThemePicker::new);
        let ci = crate::ci::store(cx);
        let subscriptions = vec![
            cx.observe(&ci, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &theme_picker,
                window,
                |this, _, event: &ThemePickerEvent, window, cx| match event {
                    ThemePickerEvent::Picked(pick) => {
                        this.theme_open = false;
                        this.pick_theme(pick.clone(), window, cx);
                    }
                    ThemePickerEvent::Dismissed => this.close_theme_picker(window, cx),
                },
            ),
            cx.observe(&updater, |_, _, cx| cx.notify()),
            // Coming back to grit after working elsewhere: read the local changes again.
            cx.observe_window_activation(window, |this, window, cx| {
                this.window_active = window.is_window_active();
                if this.window_active {
                    this.refresh_selected(cx);
                    this.check_changes(cx);
                    this.scan_if_due(cx);
                }
            }),
            // Following the system: switch when the system does.
            cx.observe_window_appearance(window, |_, window, cx| {
                if prefs::get(cx).theme == ThemeChoice::System {
                    let settings = prefs::get(cx).clone();
                    zoom::set_theme(&settings, window, cx);
                }
            }),
            // Keep where the window is once it stops moving, not at every step of a drag.
            cx.observe_window_bounds(window, |this, window, cx| {
                let Some(place) = prefs::window_place(window) else {
                    return;
                };
                this._save_place = Some(cx.spawn(async move |_, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(500))
                        .await;
                    cx.update(|cx| {
                        // A failed save only loses the place; the next move tries again.
                        let _ = prefs::update(cx, |s| s.window = Some(place));
                    });
                }));
            }),
            cx.observe(&tree, |this, tree, cx| this.on_tree_changed(&tree, cx)),
            cx.subscribe(&tree, |this, _, event: &TreeEvent, cx| {
                this.on_fold(event, cx)
            }),
            cx.subscribe(&filter, |this, filter, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    this.query = filter.read(cx).value().trim().to_lowercase();
                    this.rebuild_tree(cx);
                }
            }),
        ];
        let mut this = Self {
            library,
            library_file,
            worktrees: HashMap::new(),
            submodules: HashMap::new(),
            tree,
            pinned_tab: settings.pinned_tab,
            shown_submodules: settings.shown_submodules.clone(),
            hide_sidebar: settings.hide_sidebar && SPACE_HIDES_REPO_LIST,
            focus_before_list: None,
            sidebar_slide: None,
            sidebar_focus: cx.focus_handle(),
            sidebar_frame: cx.focus_handle(),
            pinned_rows: Rc::default(),
            nodes: Rc::default(),
            collapsed: HashSet::new(),
            filter,
            query: String::new(),
            selected: None,
            previous: None,
            views: HashMap::new(),
            status,
            updater,
            rescanning: false,
            scanning: false,
            scanned_at: Some(Instant::now()),
            window_active: true,
            focus: cx.focus_handle(),
            changed: Rc::default(),
            counts: Rc::default(),
            _check_changes: None,
            ci,
            ci_checked: None,
            fetch_tries: HashMap::new(),
            _fetch_timer: None,
            fetching: None,
            open_after_load: None,
            restore: settings.last_open.clone(),
            theme_picker,
            theme_open: false,
            _save_place: None,
            _subscriptions: subscriptions,
        };
        window.focus(&this.focus, cx);
        this.rebuild_tree(cx);
        let repos = all_repos(&this.library);
        this.load_worktrees(repos, cx);
        this.start_fetch_timer(cx);
        // Paths on the command line are added as if they were dropped.
        let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
        if !args.is_empty() {
            this.add_paths(args, cx);
        }
        this
    }

    /// Reads the worktrees and submodules of `repos` off the UI thread, then
    /// redraws the tree.
    fn load_worktrees(&mut self, repos: Vec<PathBuf>, cx: &mut Context<Self>) {
        if repos.is_empty() {
            return;
        }
        let task = cx.background_spawn(async move { read_folders(repos) });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |this, cx| {
                this.worktrees.extend(found.worktrees);
                this.submodules.extend(found.submodules);
                this.rebuild_tree(cx);
                this.check_changes(cx);
                if let Some(path) = this.open_after_load.take() {
                    this.open_folder(&path, cx);
                }
                if let Some(path) = this.restore.take() {
                    this.reopen(&path, cx);
                }
            });
        })
        .detach();
    }

    /// Selects the work folder at `path` in the list and opens it, unfolding
    /// the rows above it. A submodule that is not checked out yet is
    /// initialized first.
    fn open_folder(&mut self, path: &Path, cx: &mut Context<Self>) {
        let id = work_folder_id(path);
        // A submodule opened from the refs tree goes in the list.
        if self.is_submodule(path) && !self.submodule_shown(path) {
            self.remember_submodule(path, true, cx);
            self.rebuild_tree(cx);
        }
        match self.nodes.get(&id).cloned() {
            Some(Node::WorkFolder { missing: false, .. }) => {
                self.tree.update(cx, |tree, cx| {
                    tree.set_selected_item(Some(&TreeItem::new(id.clone(), "")), cx);
                    if let Some(ix) = tree.index_of(&id) {
                        tree.scroll_to_item(ix, ScrollStrategy::Center);
                    }
                });
            }
            Some(Node::WorkFolder {
                kind: FolderKind::Submodule,
                parent: Some((parent, name)),
                ..
            }) => self.initialize(path.to_path_buf(), parent, name, cx),
            _ => {
                self.status = Some(
                    format!(
                        "{} is not in the repo list. Clear the filter, or scan the folders again.",
                        path.display()
                    )
                    .into(),
                );
                cx.notify();
            }
        }
    }

    /// Opens the work folder that was open when grit last closed, unless the
    /// user opened another one first. One that is gone is left closed.
    fn reopen(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.selected.is_none() {
            self.go_to(path, cx);
        }
    }

    /// Opens the work folder at `path`, selecting its row when the list
    /// shows it.
    fn go_to(&mut self, path: &Path, cx: &mut Context<Self>) {
        let id = work_folder_id(path);
        if self.nodes.contains_key(&id) {
            self.open_folder(path, cx);
            return;
        }
        // Not on the Pinned tab: open it without a row to select.
        let mut all = HashMap::new();
        self.all_items(&mut all);
        if let Some(node) = all.remove(&id) {
            self.open_node(node, cx);
        }
    }

    /// Checks out the submodule `name` of `parent`, then opens it at `path`.
    fn initialize(&mut self, path: PathBuf, parent: PathBuf, name: String, cx: &mut Context<Self>) {
        self.status = Some(format!("Initializing {name}…").into());
        cx.notify();
        let task =
            cx.background_spawn(
                async move { submodule::update(&parent, Some(&name)).map(|()| name) },
            );
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.status = Some(
                    match result {
                        Ok(name) => {
                            this.open_after_load = Some(path);
                            format!("Initialized {name}")
                        }
                        Err(err) => format!("{err:#}"),
                    }
                    .into(),
                );
                let repos = all_repos(&this.library);
                this.load_worktrees(repos, cx);
                this.refresh_selected(cx);
            });
        })
        .detach();
    }

    /// The main work folder of the repo that `folder` is a work folder of.
    fn main_of(&self, folder: &Path) -> Option<PathBuf> {
        if self.worktrees.contains_key(folder) {
            return Some(folder.to_path_buf());
        }
        self.worktrees
            .iter()
            .find(|(_, list)| list.iter().any(|w| w.path == folder))
            .map(|(main, _)| main.clone())
    }

    /// The linked worktree at `folder`, if it is one.
    fn linked_worktree(&self, folder: &Path) -> Option<&Worktree> {
        self.worktrees
            .values()
            .flatten()
            .find(|w| !w.is_main && w.path == folder)
    }

    /// Opens the New worktree dialog on the work folder `here`, with
    /// `branch` filled in when it came from a branch.
    fn ask_new_worktree(
        &mut self,
        here: PathBuf,
        branch: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(main) = self.main_of(&here) else {
            return;
        };
        let app = cx.entity().downgrade();
        crate::worktree_form::new_worktree(main, here, branch, window, cx, move |result, cx| {
            let _ = app.update(cx, |app, cx| app.worktree_added(result, cx));
        });
    }

    /// Opens a worktree just made, or shows why it could not be.
    fn worktree_added(&mut self, result: Result<PathBuf, String>, cx: &mut Context<Self>) {
        match result {
            Ok(folder) => {
                self.status = Some(format!("Made the worktree {}", folder_name(&folder)).into());
                self.open_after_load = Some(folder);
                self.reload_worktrees(cx);
            }
            Err(err) => {
                self.status = Some(err.into());
                cx.notify();
            }
        }
    }

    /// Asks before `git worktree remove`, which deletes the folder. It
    /// first looks for local changes off the UI thread, to say they go too.
    fn ask_remove_worktree(
        &mut self,
        folder: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(main) = self.main_of(&folder) else {
            return;
        };
        let check = folder.clone();
        let task = cx.background_spawn(async move { status::mark(&check).map(|m| m.changes) });
        cx.spawn_in(window, async move |this, cx| {
            let changes = task.await.unwrap_or(true);
            let _ = this.update_in(cx, |_, window, cx| {
                let name = folder_name(&folder);
                let body = if changes {
                    format!(
                        "Deletes the folder {}, with its local changes and untracked files. They cannot be brought back. The branch stays.",
                        folder.display()
                    )
                } else {
                    format!(
                        "Deletes the folder {}. The branch and its commits stay.",
                        folder.display()
                    )
                };
                let app = cx.entity().downgrade();
                confirm(
                    Question {
                        title: format!("Remove the worktree {name}?").into(),
                        body: body.into(),
                        ok: "Remove worktree".into(),
                        danger: true,
                    },
                    window,
                    cx,
                    move |_, cx| {
                        let (main, folder) = (main.clone(), folder.clone());
                        let done = format!("Removed the worktree {name}");
                        let _ = app.update(cx, |app, cx| {
                            app.run_worktree_git(done, cx, move || {
                                worktree::remove(&main, &folder, changes)
                            });
                        });
                    },
                );
            });
        })
        .detach();
    }

    /// Runs a worktree write off the UI thread, then shows `done` or the
    /// error and reads the worktrees again.
    fn run_worktree_git(
        &mut self,
        done: String,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> anyhow::Result<()> + Send + 'static,
    ) {
        let task = cx.background_spawn(async move { work() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.status = Some(match result {
                    Ok(()) => done.into(),
                    Err(err) => format!("{err:#}").into(),
                });
                this.reload_worktrees(cx);
            });
        })
        .detach();
    }

    /// Reads every repo's worktrees and submodules again. A worktree that
    /// is gone closes, and its repo opens in its place.
    fn reload_worktrees(&mut self, cx: &mut Context<Self>) {
        let repos = all_repos(&self.library);
        if let Some(open) = self.selected.clone()
            && let Some(main) = self.main_of(&open)
            && main != open
            && !open.is_dir()
        {
            self.views.remove(&open);
            self.open_after_load = Some(main);
        }
        self.load_worktrees(repos, cx);
        cx.notify();
    }

    /// Reads every work folder's local changes and commits to push and
    /// pull, off the UI thread, to mark them in the list.
    fn check_changes(&mut self, cx: &mut Context<Self>) {
        let folders = self.work_folders();
        self.check_ci(folders.clone(), cx);
        let task = cx.background_spawn(async move { status::marks(&folders) });
        self._check_changes = Some(cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |this, cx| {
                this.changed = Rc::new(
                    found
                        .iter()
                        .filter(|(_, mark)| mark.changes)
                        .map(|(path, _)| path.clone())
                        .collect(),
                );
                this.counts = Rc::new(
                    found
                        .into_iter()
                        .filter(|(_, mark)| mark.ahead > 0 || mark.behind > 0)
                        .map(|(path, mark)| (path, (mark.ahead, mark.behind)))
                        .collect(),
                );
                cx.notify();
            });
        }));
    }

    /// Every work folder in the list: repos, linked worktrees and
    /// initialized submodules.
    fn work_folders(&self) -> Vec<PathBuf> {
        let mut folders = all_repos(&self.library);
        folders.extend(
            self.worktrees
                .values()
                .flatten()
                .filter(|w| !w.is_main && !w.missing)
                .map(|w| w.path.clone()),
        );
        folders.extend(
            self.submodules
                .values()
                .flatten()
                .flat_map(Submodule::flatten)
                .filter(|m| m.initialized)
                .map(|m| m.path.clone()),
        );
        folders
    }

    /// Reads the CI status of every folder in the list, at most every few
    /// minutes, or at once when there are new folders. One request per
    /// GitHub host covers all of them.
    fn check_ci(&mut self, folders: Vec<PathBuf>, cx: &mut Context<Self>) {
        let due = self
            .ci_checked
            .is_none_or(|(at, count)| at.elapsed() >= CI_EVERY || folders.len() > count);
        if due {
            self.ci_checked = Some((Instant::now(), folders.len()));
            self.ci.update(cx, |ci, cx| ci.check(folders, cx));
        }
    }

    /// Keeps the open repo's mark in step with its status, which it reads
    /// again after every stage, commit, discard, pull or push.
    fn on_view_changed(&mut self, path: &Path, view: &Entity<RepoView>, cx: &mut Context<Self>) {
        let Some(mark) = view.read(cx).mark(cx) else {
            return;
        };
        if mark.changes != self.changed.contains(path) {
            let changed = Rc::make_mut(&mut self.changed);
            if mark.changes {
                changed.insert(path.to_path_buf());
            } else {
                changed.remove(path);
            }
            cx.notify();
        }
        let counts = (mark.ahead, mark.behind);
        if self.counts.get(path).copied().unwrap_or_default() != counts {
            let all = Rc::make_mut(&mut self.counts);
            if counts == (0, 0) {
                all.remove(path);
            } else {
                all.insert(path.to_path_buf(), counts);
            }
            cx.notify();
        }
    }

    /// Wakes every minute to fetch the repos whose time has come: pinned
    /// ones every 5 minutes, the rest every 30. The first look is right
    /// away, so repos not fetched for a while catch up at start. While the
    /// window is in front, it also scans the repo list again.
    fn start_fetch_timer(&mut self, cx: &mut Context<Self>) {
        self._fetch_timer = Some(cx.spawn(async move |this, cx| {
            loop {
                let woke = this.update(cx, |this, cx| {
                    this.fetch_due(cx);
                    if this.window_active {
                        this.scan_if_due(cx);
                    }
                });
                if woke.is_err() {
                    return;
                }
                cx.background_executor().timer(FETCH_LOOK).await;
            }
        }));
    }

    /// Fetches, a few at a time and off the UI thread, every repo that is
    /// due. Does nothing while the last round still runs. Errors stay
    /// quiet: a remote that needs a password waits for the user's own fetch.
    fn fetch_due(&mut self, cx: &mut Context<Self>) {
        let folders = self.work_folders();
        self.check_ci(folders, cx);
        if self.fetching.is_some() {
            return;
        }
        // A linked worktree shares its repo's remotes, so the repo is
        // fetched for it, and pinning the worktree counts for the repo.
        // Submodules are fetched with their repo when it needs them.
        let repos: Vec<(PathBuf, Duration, Option<SystemTime>)> = all_repos(&self.library)
            .into_iter()
            .map(|repo| {
                let pinned = self.library.is_under_pin(&repo)
                    || self
                        .worktrees
                        .get(&repo)
                        .is_some_and(|ws| ws.iter().any(|w| self.library.is_under_pin(&w.path)));
                let every = if pinned { FETCH_PINNED } else { FETCH_OTHERS };
                let tried = self.fetch_tries.get(&repo).copied();
                (repo, every, tried)
            })
            .collect();
        let task = cx.background_spawn(async move {
            let due: Vec<PathBuf> = repos
                .into_iter()
                .filter(|(repo, every, tried)| remote::fetch_is_due(repo, *tried, *every))
                .map(|(repo, ..)| repo)
                .collect();
            fetch_all(&due);
            due
        });
        self.fetching = Some(cx.spawn(async move |this, cx| {
            let fetched = task.await;
            let _ = this.update(cx, |this, cx| {
                this.fetching = None;
                let now = SystemTime::now();
                for repo in &fetched {
                    this.fetch_tries.insert(repo.clone(), now);
                }
                if !fetched.is_empty() {
                    this.check_changes(cx);
                }
            });
        }));
    }

    /// Adds dropped folders. Scanning a big folder can take a while, so it runs
    /// in the background on a copy of the library.
    fn add_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.status = Some("Scanning…".into());
        cx.notify();
        let mut library = self.library.clone();
        let task = cx.background_spawn(async move {
            let results: Vec<_> = paths
                .iter()
                .map(|path| library.add(path).map_err(|err| format!("{err:#}")))
                .collect();
            (library, results)
        });
        cx.spawn(async move |this, cx| {
            let (library, results) = task.await;
            let _ = this.update(cx, |this, cx| {
                let mut messages = Vec::new();
                let mut select = None;
                for result in results {
                    match result {
                        Ok(Added::Repo(path)) => {
                            messages.push(format!("Added {}", path.display()));
                            select = Some(path);
                        }
                        Ok(Added::Group { path, found, new }) => {
                            messages.push(format!(
                                "Scanned {}: {found} repos, {new} new",
                                path.display()
                            ));
                        }
                        Ok(Added::AlreadyTracked(path)) => {
                            messages.push(format!("Already tracked: {}", path.display()));
                            select = Some(path);
                        }
                        Err(err) => messages.push(err),
                    }
                }
                let new_repos: Vec<_> = all_repos(&library)
                    .into_iter()
                    .filter(|r| !this.worktrees.contains_key(r))
                    .collect();
                this.library = library;
                if let Err(err) = this.library.save(&this.library_file) {
                    messages.push(format!("Cannot save the repo list: {err:#}"));
                }
                this.status = Some(messages.join(" · ").into());
                if let Some(path) = select {
                    this.selected = Some(path);
                }
                this.rebuild_tree(cx);
                this.load_worktrees(new_repos, cx);
                this.check_changes(cx);
            });
        })
        .detach();
    }

    /// Scans the repo list again on its own, when the window comes to the
    /// front and every minute while it is there, unless it did a moment ago.
    fn scan_if_due(&mut self, cx: &mut Context<Self>) {
        if self
            .scanned_at
            .is_none_or(|at| at.elapsed() >= AUTO_SCAN_GAP)
        {
            self.scan(false, cx);
        }
    }

    /// The refresh button: scans the repo list again and says what it found.
    fn rescan(&mut self, cx: &mut Context<Self>) {
        self.scan(true, cx);
    }

    /// Scans every group's folder again and reads every repo's worktrees
    /// again, for repos and worktrees added or removed on disk. `manual` is
    /// the refresh button: it spins and the status bar says what was found.
    /// A scan of its own stays quiet and leaves the list alone when nothing
    /// changed, and its result is dropped if the user changed the list while
    /// it ran.
    fn scan(&mut self, manual: bool, cx: &mut Context<Self>) {
        if self.scanning {
            return;
        }
        self.scanning = true;
        self.scanned_at = Some(Instant::now());
        if manual {
            self.rescanning = true;
            self.status = Some("Scanning the repo folders again…".into());
            cx.notify();
        }
        let start = self.library.clone();
        let mut library = start.clone();
        let task = cx.background_spawn(async move {
            let dropped = library.rescan();
            let found = read_folders(all_repos(&library));
            (library, dropped, found)
        });
        cx.spawn(async move |this, cx| {
            let (library, dropped, found) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.scanning = false;
                this.rescanning = false;
                let worktrees: HashMap<_, _> = found.worktrees.into_iter().collect();
                let submodules: HashMap<_, _> = found.submodules.into_iter().collect();
                if !manual
                    && (this.library != start
                        || (library == start
                            && worktrees == this.worktrees
                            && submodules == this.submodules))
                {
                    return;
                }
                // An open worktree whose folder is gone: its repo opens
                // instead. Found before the new list has forgotten it.
                let gone_worktree = this
                    .selected
                    .clone()
                    .filter(|open| !open.is_dir())
                    .and_then(|open| this.main_of(&open).filter(|main| *main != open))
                    .filter(|main| main.is_dir());
                if let Some(open) = this.selected.clone()
                    && gone_worktree.is_some()
                {
                    this.views.remove(&open);
                }
                let repos = all_repos(&library).len();
                let before = all_repos(&this.library);
                let changed = library != this.library;
                this.library = library;
                this.close_gone(before);
                this.worktrees = worktrees;
                this.submodules = submodules;
                let mut messages = Vec::new();
                if manual {
                    messages.push(format!(
                        "{repos} repo{} tracked",
                        if repos == 1 { "" } else { "s" }
                    ));
                }
                if !dropped.is_empty() {
                    let names: Vec<String> = dropped.iter().map(|p| folder_name(p)).collect();
                    messages.push(format!(
                        "Took off {}: no longer a repo or folder of repos",
                        names.join(", ")
                    ));
                }
                if (manual || changed)
                    && let Err(err) = this.library.save(&this.library_file)
                {
                    messages.push(format!("Cannot save the repo list: {err:#}"));
                }
                if !messages.is_empty() {
                    this.status = Some(messages.join(" · ").into());
                }
                this.rebuild_tree(cx);
                if let Some(main) = gone_worktree {
                    this.open_folder(&main, cx);
                } else if manual {
                    this.refresh_selected(cx);
                }
                this.check_changes(cx);
            });
        })
        .detach();
    }

    fn save_settings(&mut self, cx: &mut App, change: impl FnOnce(&mut Settings)) {
        if let Err(err) = prefs::update(cx, change) {
            self.status = Some(format!("Cannot save the settings: {err:#}").into());
        }
    }

    /// Shows the picked theme and remembers it.
    fn pick_theme(&mut self, pick: Pick, window: &mut Window, cx: &mut Context<Self>) {
        self.save_settings(cx, |s| apply_pick(s, &pick));
        let settings = prefs::get(cx).clone();
        zoom::set_theme(&settings, window, cx);
        cx.notify();
    }

    /// Opens the theme list on the theme on screen.
    fn open_theme_picker(&mut self, cx: &mut Context<Self>) {
        self.theme_open = true;
        self.theme_picker.update(cx, |picker, cx| picker.reset(cx));
        cx.notify();
    }

    /// Closes the theme list without picking: back to the saved theme.
    fn close_theme_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.theme_open = false;
        let settings = prefs::get(cx).clone();
        zoom::set_theme(&settings, window, cx);
        cx.notify();
    }

    /// Window-wide shortcuts, seen before any view so they work wherever the
    /// focus is. The full list is in `shortcuts.rs`. Git actions use
    /// Ctrl+Shift with a letter, which neither text boxes nor shells use;
    /// plain Ctrl keys that a shell uses go to the terminal when it has the
    /// keys.
    /// Shows the open repo's next tab, or the one before with `back`.
    fn next_page(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let view = self
            .selected
            .as_ref()
            .and_then(|p| self.views.get(p))
            .cloned();
        if let Some(view) = view {
            view.update(cx, |view, cx| view.next_page(back, window, cx));
        }
    }

    fn on_app_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = &event.keystroke;
        let m = &keys.modifiers;
        let key = keys.key.to_lowercase();
        let view = self
            .selected
            .as_ref()
            .and_then(|p| self.views.get(p))
            .cloned();
        let in_terminal = view
            .as_ref()
            .is_some_and(|v| v.read(cx).terminal_has_focus(window, cx));
        if key == "`" && m.control {
            if let Some(view) = view {
                cx.stop_propagation();
                view.update(cx, |view, cx| view.toggle_terminal(window, cx));
            }
            return;
        }
        if key == "f5" && !(m.control || m.platform || m.alt || m.shift) {
            if let Some(view) = view.filter(|_| !in_terminal) {
                cx.stop_propagation();
                view.update(cx, |view, cx| view.catch_up(cx));
            }
            return;
        }
        if key == "tab" && m.control && !m.alt && !m.platform {
            if in_terminal {
                return;
            }
            cx.stop_propagation();
            if let Some(previous) = self.previous.clone() {
                self.go_to(&previous, cx);
            }
            return;
        }
        if !(m.control || m.platform) || m.alt {
            return;
        }
        if m.shift && self.on_shift_key(&key, view.as_ref(), window, cx) {
            cx.stop_propagation();
            return;
        }
        // The shell's own Ctrl keys, such as Ctrl+P and Ctrl+F, stay in the
        // terminal. Cmd on macOS is never the shell's.
        let shell_key = in_terminal && m.control;
        match key.as_str() {
            "/" => {
                cx.stop_propagation();
                crate::shortcuts::show(window, cx);
                return;
            }
            "p" if !shell_key => {
                cx.stop_propagation();
                self.focus_repo_filter(window, cx);
                return;
            }
            "f" if !shell_key => {
                cx.stop_propagation();
                match view {
                    Some(view) if !self.sidebar_focus.contains_focused(window, cx) => {
                        view.update(cx, |view, cx| {
                            if view.finds_commits(window, cx) {
                                view.focus_commit_search(window, cx);
                            } else if view.finds_files(window, cx) {
                                view.focus_files_search(window, cx);
                            } else {
                                view.focus_refs_filter(window, cx);
                            }
                        });
                    }
                    _ => self.focus_repo_filter(window, cx),
                }
                return;
            }
            _ => {}
        }
        let page = match key.as_str() {
            "1" => Some(Page::Local),
            "2" => Some(Page::Commits),
            "3" => Some(Page::Files),
            "4" => Some(Page::Stats),
            _ => None,
        };
        if let Some(page) = page {
            // The repo list has two tabs of its own; Ctrl+3 and Ctrl+4 are
            // always the repo's.
            if self.sidebar_focus.contains_focused(window, cx)
                && matches!(page, Page::Local | Page::Commits)
            {
                cx.stop_propagation();
                self.show_tab(matches!(page, Page::Commits), window, cx);
            } else if let Some(view) = view {
                cx.stop_propagation();
                view.update(cx, |view, cx| view.show_page(page, window, cx));
            }
            return;
        }
        let scale = prefs::get(cx).ui_scale;
        let next = match key.as_str() {
            "=" | "+" => scale + SCALE_STEP,
            "-" => scale - SCALE_STEP,
            "0" => 1.0,
            _ => return,
        };
        cx.stop_propagation();
        zoom::set_scale(next, cx);
        let next = zoom::scale();
        if next != scale {
            self.status = Some(format!("Zoom {:.0}%", next * 100.).into());
            self.save_settings(cx, |s| s.ui_scale = next);
        }
        cx.notify();
    }

    /// Ctrl+Shift with a letter. Returns whether `key` is one of these;
    /// Ctrl+Shift with = is still zoom.
    fn on_shift_key(
        &mut self,
        key: &str,
        view: Option<&Entity<RepoView>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let op = match key {
            "f" => Some(RemoteOp::Fetch),
            "l" => Some(RemoteOp::Pull),
            "r" => Some(RemoteOp::Rebase),
            "p" => Some(RemoteOp::Push),
            _ => None,
        };
        if let Some(op) = op {
            if let Some(view) = view {
                view.update(cx, |view, cx| view.remote(op, window, cx));
            }
            return true;
        }
        match key {
            "b" => {
                if let Some(view) = view {
                    view.update(cx, |view, cx| view.toggle_scope(cx));
                }
            }
            "t" => {
                if self.theme_open {
                    self.close_theme_picker(window, cx);
                } else {
                    self.open_theme_picker(cx);
                    let handle = self.theme_picker.focus_handle(cx);
                    window.focus(&handle, cx);
                }
            }
            "e" => {
                if let Some(path) = &self.selected {
                    cx.open_with_system(path);
                }
            }
            "g" => {
                if let Some(view) = view {
                    view.update(cx, |view, cx| view.open_website(cx));
                }
            }
            _ => return false,
        }
        true
    }

    /// Ctrl+Right or Ctrl+Left. The open theme list keeps its own keys.
    fn on_panel_key(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.theme_open {
            cx.propagate();
            return;
        }
        let view = self
            .selected
            .as_ref()
            .and_then(|p| self.views.get(p))
            .cloned();
        self.move_focus(back, view.as_ref(), window, cx);
    }

    /// Gives the keys to the panel to the right, in the order repo list,
    /// refs, then Local changes, Commits or Files; `back` goes left. The ends do
    /// not wrap around. Without an open repo, the repo list keeps them.
    fn move_focus(
        &mut self,
        back: bool,
        view: Option<&Entity<RepoView>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        const LAST: usize = 2;
        // Keys anywhere else in the repo, such as in the commit box or on a
        // header button, count as the tab beside the refs.
        let now = if self.sidebar_frame.contains_focused(window, cx) {
            Some(0)
        } else if view.is_some_and(|v| v.read(cx).refs_have_focus(window, cx)) {
            Some(1)
        } else if view.is_some() && window.focused(cx).is_some_and(|h| h != self.focus) {
            Some(2)
        } else {
            None
        };
        // From nowhere, Right starts at the repo list and Left at the tab
        // beside the refs. At either end, the keys stay where they are.
        let mut next = match now {
            Some(0) if back => return,
            Some(LAST) if !back => return,
            Some(now) if back => now - 1,
            Some(now) => now + 1,
            None if back => LAST,
            None => 0,
        };
        let Some(view) = view else {
            self.show_list(window, cx);
            return;
        };
        // A repo whose refs are still loading has no refs panel to visit.
        if next == 1 && !view.update(cx, |v, cx| v.focus_refs(window, cx)) {
            next = if back { 0 } else { 2 };
        }
        match next {
            0 => self.show_list(window, cx),
            2 => view.update(cx, |v, cx| v.focus_main(window, cx)),
            _ => {}
        }
    }

    /// Gives the keys to the repo list, showing it first if it is hidden.
    fn show_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.hide_sidebar {
            self.set_hide_sidebar(false, window, cx);
        } else {
            self.focus_list(window, cx);
        }
    }

    /// Puts the keys in the filter above the repo list, its text selected,
    /// so typing a name and Enter opens that repo.
    fn focus_repo_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.hide_sidebar {
            self.set_hide_sidebar(false, window, cx);
        }
        self.filter.update(cx, |filter, cx| {
            filter.focus(window, cx);
            filter.select_all(window, cx);
        });
    }

    /// Asks, then takes the repo or folder at `path` off the list. Its files
    /// stay on disk.
    fn ask_remove(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let name = folder_name(&path);
        let repos = all_repos(&self.library)
            .iter()
            .filter(|repo| repo.starts_with(&path))
            .count();
        let what = if repos > 1 {
            format!("{name} and the {repos} repos in it")
        } else {
            name.clone()
        };
        let app = cx.entity().downgrade();
        confirm(
            Question {
                title: format!("Remove {name} from Grit?").into(),
                body: format!(
                    "Takes {what} off the list. Nothing is deleted: the files stay on disk, and you can drop the folder here again to add it back."
                )
                .into(),
                ok: "Remove".into(),
                danger: false,
            },
            window,
            cx,
            move |_, cx| {
                let _ = app.update(cx, |app, cx| app.remove_entry(&path, cx));
            },
        );
    }

    fn remove_entry(&mut self, path: &Path, cx: &mut Context<Self>) {
        let before = all_repos(&self.library);
        if !self.library.remove(path) {
            return;
        }
        if let Err(err) = self.library.save(&self.library_file) {
            self.status = Some(format!("Cannot save the repo list: {err:#}").into());
        } else {
            self.status = Some(format!("Removed {} from the list", folder_name(path)).into());
        }
        self.close_gone(before);
        self.rebuild_tree(cx);
    }

    /// Closes what was open from repos in `before` that are no longer on the
    /// list: the repo itself, a submodule inside it, or one of its worktrees.
    fn close_gone(&mut self, before: Vec<PathBuf>) {
        let after = all_repos(&self.library);
        let gone: Vec<PathBuf> = before.into_iter().filter(|r| !after.contains(r)).collect();
        let worktrees = &self.worktrees;
        let went = |open: &PathBuf| {
            gone.iter().any(|repo| {
                open.starts_with(repo)
                    || worktrees
                        .get(repo)
                        .is_some_and(|list| list.iter().any(|w| &w.path == open))
            })
        };
        self.views.retain(|open, _| !went(open));
        if self.selected.as_ref().is_some_and(went) {
            self.selected = None;
        }
    }

    /// Follows the tree's selection, from a click or the arrow keys.
    fn on_tree_changed(&mut self, tree: &Entity<TreeState>, cx: &mut Context<Self>) {
        let Some(id) = tree.read(cx).selected_item().map(|item| item.id.clone()) else {
            return;
        };
        self.select(&id, cx);
    }

    /// Shows the work folder behind row `id` on the right. Returns false when
    /// the row is not a work folder that exists.
    fn select(&mut self, id: &SharedString, cx: &mut Context<Self>) -> bool {
        match self.nodes.get(id).cloned() {
            Some(node) => self.open_node(node, cx),
            None => false,
        }
    }

    /// Shows the work folder `node` on the right, and remembers it for the
    /// next start. Returns false when it is not a work folder that exists.
    fn open_node(&mut self, node: Node, cx: &mut Context<Self>) -> bool {
        let Node::WorkFolder {
            path,
            branch,
            kind,
            missing: false,
            parent,
        } = node
        else {
            return false;
        };
        // A submodule the filter found stays in the list once opened.
        if kind == FolderKind::Submodule && !self.submodule_shown(&path) {
            self.remember_submodule(&path, true, cx);
        }
        if self.selected.as_ref() != Some(&path) || !self.views.contains_key(&path) {
            match self.views.get(&path) {
                // Back to a repo opened before: its view is ready, its status may be old.
                Some(view) => view.update(cx, |view, cx| view.reopen(cx)),
                None => {
                    let view = cx.new(|cx| {
                        let mut view = RepoView::new(path.clone(), branch, cx);
                        // Open on the local changes when the last check saw some.
                        if self.changed.contains(&path) {
                            view.start_on(Page::Local);
                        }
                        if let Some((parent, name)) = parent {
                            view.set_parent(parent, name);
                        }
                        view
                    });
                    let key = path.clone();
                    self._subscriptions
                        .push(cx.observe(&view, move |this, view, cx| {
                            this.on_view_changed(&key, &view, cx)
                        }));
                    self._subscriptions.push(cx.subscribe(
                        &view,
                        |this, _, event: &RepoViewEvent, cx| match event {
                            RepoViewEvent::Open(path) => this.open_folder(path, cx),
                            RepoViewEvent::ShowSubmodule(path, show) => {
                                this.show_submodule(path, *show, cx)
                            }
                            RepoViewEvent::SubmodulesChanged => {
                                let repos = all_repos(&this.library);
                                this.load_worktrees(repos, cx);
                            }
                            RepoViewEvent::WorktreeAdded(result) => {
                                this.worktree_added(result.clone(), cx)
                            }
                        },
                    ));
                    self.views.insert(path.clone(), view);
                }
            }
            if prefs::get(cx).last_open.as_ref() != Some(&path) {
                let open = path.clone();
                self.save_settings(cx, |s| s.last_open = Some(open));
            }
            if self.selected.as_ref() != Some(&path) {
                self.previous = self.selected.replace(path);
            }
            self.watch_selected(cx);
            cx.notify();
        }
        true
    }

    /// Only the repo on show watches its work folder, also while the window
    /// is behind an editor: that is when files are saved.
    fn watch_selected(&mut self, cx: &mut Context<Self>) {
        for (path, view) in &self.views {
            let on = self.selected.as_ref() == Some(path);
            view.update(cx, |view, cx| {
                view.watch_work_folder(on, cx);
                view.set_on_show(on);
            });
        }
    }

    fn refresh_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = self.selected.as_ref().and_then(|path| self.views.get(path)) {
            view.update(cx, |view, cx| view.catch_up(cx));
        }
    }

    /// The tree folds a row with children on every click. For a repo row with
    /// worktrees, the first click should only select it: undo the fold then.
    /// A click on the row that is already selected, or the arrow keys, folds.
    ///
    /// The tree emits the fold before it reports the new selection, so
    /// `self.selected` still holds the previous row here.
    fn on_fold(&mut self, event: &TreeEvent, cx: &mut Context<Self>) {
        let (TreeEvent::Expanded(id) | TreeEvent::Collapsed(id)) = event;
        let previous = self.selected.clone();
        if let Some(Node::WorkFolder { path, .. }) = self.nodes.get(id)
            && previous.as_ref() != Some(path)
            && self.select(id, cx)
        {
            self.rebuild_tree(cx);
            return;
        }
        // While filtering everything is open, which is not a fold to remember.
        if !self.query.is_empty() {
            return;
        }
        match event {
            TreeEvent::Expanded(id) => self.collapsed.remove(id),
            TreeEvent::Collapsed(id) => self.collapsed.insert(id.clone()),
        };
    }

    /// Builds the left pane from the library and the worktrees read so far.
    fn rebuild_tree(&mut self, cx: &mut Context<Self>) {
        let mut nodes = HashMap::new();
        let items = if self.pinned_tab {
            self.pinned_items(&mut nodes)
        } else {
            self.all_items(&mut nodes)
        };
        let pinned_rows = nodes
            .iter()
            .filter(|(_, node)| removable(node).is_some_and(|p| self.library.is_pinned(&p)))
            .map(|(id, _)| id.clone())
            .collect();
        self.pinned_rows = Rc::new(pinned_rows);

        let selected_id = self.selected.as_ref().map(|path| work_folder_id(path));
        self.nodes = Rc::new(nodes);
        self.tree.update(cx, |tree, cx| {
            tree.set_items(items, cx);
            if let Some(ix) = selected_id.and_then(|id| tree.index_of(&id)) {
                tree.set_selected_index(Some(ix), cx);
            }
        });
        cx.notify();
    }

    /// Every repo: added folders first, then repos added on their own, by name.
    fn all_items(&self, nodes: &mut HashMap<SharedString, Node>) -> Vec<TreeItem> {
        let mut groups = Vec::new();
        let mut repos = Vec::new();
        for entry in &self.library.entries {
            match entry {
                Entry::Group {
                    name,
                    path,
                    repos: members,
                    ..
                } => {
                    if let Some(item) = self.group_item(name, path, members, nodes) {
                        groups.push((name.to_lowercase(), item));
                    }
                }
                Entry::Repo { path } => {
                    if let Some(item) = self.repo_item(path, false, nodes) {
                        repos.push((folder_name(path).to_lowercase(), item));
                    }
                }
            }
        }
        folders_then_repos(groups, repos)
    }

    /// The pinned repos and folders, sorted as on the Repos tab: folders
    /// first, then repos, each by name. A pinned folder holds the repos
    /// inside it, as on the Repos tab.
    fn pinned_items(&self, nodes: &mut HashMap<SharedString, Node>) -> Vec<TreeItem> {
        let mut groups = Vec::new();
        let mut repos = Vec::new();
        for path in &self.library.pinned {
            let name = folder_name(path);
            if self.library.contains_repo(path) {
                if let Some(item) = self.repo_item(path, false, nodes) {
                    repos.push((name.to_lowercase(), item));
                }
                continue;
            }
            let members = self.library.repos_in(path);
            if !members.is_empty()
                && let Some(item) = self.group_item(&name, path, &members, nodes)
            {
                groups.push((name.to_lowercase(), item));
            }
        }
        folders_then_repos(groups, repos)
    }

    /// Whether the repo list shows the submodule at `path`.
    fn submodule_shown(&self, path: &Path) -> bool {
        self.shown_submodules.contains(&settings::folder_key(path))
    }

    /// Saves whether the repo list shows the submodule at `path`, without
    /// drawing the list again. Hiding one hides the ones inside it too.
    fn remember_submodule(&mut self, path: &Path, show: bool, cx: &mut Context<Self>) {
        self.save_settings(cx, |s| {
            if show {
                s.show_submodule(path);
            } else {
                s.hide_submodule(path);
            }
        });
        self.shown_submodules = prefs::get(cx).shown_submodules.clone();
    }

    /// Puts the submodule at `path` in the repo list, or takes it off. When
    /// the open work folder goes with it, the folder that holds it opens.
    fn show_submodule(&mut self, path: &Path, show: bool, cx: &mut Context<Self>) {
        self.remember_submodule(path, show, cx);
        self.rebuild_tree(cx);
        let open_inside = self
            .selected
            .as_ref()
            .is_some_and(|open| open.starts_with(path));
        if !show
            && open_inside
            && let Some(parent) = self.submodule_parent(path)
        {
            // Its row may be selected already, which opens nothing.
            if let Some(node) = self.nodes.get(&work_folder_id(&parent)).cloned() {
                self.open_node(node, cx);
            }
            self.open_folder(&parent, cx);
        }
    }

    /// The work folder that holds the submodule at `path`.
    fn submodule_parent(&self, path: &Path) -> Option<PathBuf> {
        fn find(folder: &Path, list: &[Submodule], path: &Path) -> Option<PathBuf> {
            list.iter().find_map(|m| {
                if m.path == path {
                    Some(folder.to_path_buf())
                } else {
                    find(&m.path, &m.children, path)
                }
            })
        }
        self.submodules
            .iter()
            .find_map(|(folder, list)| find(folder, list, path))
    }

    /// Hides or shows the repo list. Showing it gives it the keys; hiding
    /// it gives them back to what had them before, or to the open repo.
    fn set_hide_sidebar(&mut self, hide: bool, window: &mut Window, cx: &mut Context<Self>) {
        if hide == self.hide_sidebar {
            return;
        }
        if hide {
            // The keys move when they are in the list, or nowhere at all, so
            // that a panel always has them once the list is gone.
            let homeless = match window.focused(cx) {
                Some(handle) => {
                    self.sidebar_frame.contains(&handle, window) || !handle.is_rendered(window)
                }
                None => true,
            };
            if homeless {
                // A view closed since, or one in another repo, is not drawn:
                // keys sent to it would go nowhere.
                let before = self.focus_before_list.take().filter(|handle| {
                    // The window's own handle is no panel either.
                    *handle != self.focus
                        && handle.is_rendered(window)
                        && !self.sidebar_frame.contains(handle, window)
                });
                let target = before
                    .or_else(|| {
                        self.selected
                            .as_ref()
                            .and_then(|path| self.views.get(path))
                            .map(|view| view.read(cx).main_focus(cx))
                            .filter(|handle| handle.is_rendered(window))
                    })
                    .unwrap_or_else(|| self.focus.clone());
                window.focus(&target, cx);
            }
        } else {
            self.focus_before_list = window
                .focused(cx)
                .filter(|handle| !self.sidebar_frame.contains(handle, window));
            self.focus_list(window, cx);
        }
        // Turning back mid-slide starts from where the list is now.
        let done = self.sidebar_slide.map_or(1., |start| {
            slide_ease(start.elapsed().as_secs_f32() / SIDEBAR_SLIDE.as_secs_f32())
        });
        let elapsed = SIDEBAR_SLIDE.mul_f32(slide_ease_inverse(1. - done));
        self.sidebar_slide = Some(Instant::now() - elapsed);
        self.hide_sidebar = hide;
        self.save_settings(cx, |s| s.hide_sidebar = hide);
        cx.notify();
    }

    /// How much of the repo list shows, from 0 (hidden) to 1, and asks for
    /// the next frame while it slides.
    fn sidebar_shown(&mut self, window: &mut Window) -> f32 {
        let end = if self.hide_sidebar { 0. } else { 1. };
        let Some(start) = self.sidebar_slide else {
            return end;
        };
        let t = start.elapsed().as_secs_f32() / SIDEBAR_SLIDE.as_secs_f32();
        if t >= 1. {
            self.sidebar_slide = None;
            return end;
        }
        window.request_animation_frame();
        let eased = slide_ease(t);
        if self.hide_sidebar { 1. - eased } else { eased }
    }

    /// Space shows or hides the repo list, while `SPACE_HIDES_REPO_LIST` is
    /// on. It comes after the views have had the key, so a view that uses
    /// Space itself can stop it first. In a text box or the terminal it
    /// types a space.
    fn on_space(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !SPACE_HIDES_REPO_LIST {
            return;
        }
        let keys = &event.keystroke;
        let m = keys.modifiers;
        if keys.key != "space" || m.control || m.alt || m.shift || m.platform || m.function {
            return;
        }
        let typing = window
            .context_stack()
            .iter()
            .any(|context| context.contains("Input") || context.contains("Terminal"));
        if typing {
            return;
        }
        cx.stop_propagation();
        self.set_hide_sidebar(!self.hide_sidebar, window, cx);
    }

    /// Whether `path` is a submodule of a repo in the list.
    fn is_submodule(&self, path: &Path) -> bool {
        self.submodules
            .values()
            .flatten()
            .flat_map(Submodule::flatten)
            .any(|m| m.path == path)
    }

    /// Switches the repo list between every repo and the pinned ones, and
    /// remembers which.
    fn show_tab(&mut self, pinned: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.pinned_tab != pinned {
            self.pinned_tab = pinned;
            self.save_settings(cx, |s| s.pinned_tab = pinned);
            self.rebuild_tree(cx);
        }
        // Keep the focus in the list, so Ctrl+1 and Ctrl+2 still switch its
        // tabs.
        self.focus_list(window, cx);
    }

    /// Gives the keys to the repo list. An empty tab has no tree to hold them.
    fn focus_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.nodes.is_empty() {
            window.focus(&self.sidebar_focus, cx);
        } else {
            self.tree.update(cx, |tree, cx| tree.focus(window, cx));
        }
    }

    /// Pins or unpins the repo or folder at `path`.
    fn set_pinned(&mut self, path: &Path, pin: bool, cx: &mut Context<Self>) {
        let changed = if pin {
            self.library.pin(path)
        } else {
            self.library.unpin(path)
        };
        if !changed {
            return;
        }
        let name = folder_name(path);
        self.status = Some(match self.library.save(&self.library_file) {
            Err(err) => format!("Cannot save the repo list: {err:#}").into(),
            Ok(()) if pin => format!("Pinned {name}").into(),
            Ok(()) => format!("Unpinned {name}").into(),
        });
        self.rebuild_tree(cx);
    }

    /// Whether a row named `name` passes the filter.
    fn matches(&self, name: &str) -> bool {
        self.query.is_empty() || name.to_lowercase().contains(&self.query)
    }

    /// Whether row `id` starts open: always while filtering.
    fn is_open(&self, id: &SharedString) -> bool {
        !self.query.is_empty() || !self.collapsed.contains(id)
    }

    /// A folder added as a group. Repos in sub-folders sit under folder rows,
    /// as on disk. `None` when the filter leaves nothing in it.
    fn group_item(
        &self,
        name: &str,
        root: &Path,
        members: &[PathBuf],
        nodes: &mut HashMap<SharedString, Node>,
    ) -> Option<TreeItem> {
        #[derive(Default)]
        struct Dir {
            dirs: BTreeMap<String, Dir>,
            repos: Vec<PathBuf>,
        }
        let mut top = Dir::default();
        for repo in members {
            let mut dir = &mut top;
            if let Some(parent) = repo.strip_prefix(root).ok().and_then(Path::parent) {
                for part in parent.components() {
                    dir = dir
                        .dirs
                        .entry(part.as_os_str().to_string_lossy().into_owned())
                        .or_default();
                }
            }
            dir.repos.push(repo.clone());
        }

        // A folder whose name matches keeps everything in it.
        #[allow(clippy::too_many_arguments)]
        fn build(
            app: &GritApp,
            id: SharedString,
            label: String,
            path: PathBuf,
            dir: Dir,
            keep_all: bool,
            nodes: &mut HashMap<SharedString, Node>,
        ) -> Option<TreeItem> {
            let keep_all = keep_all || app.matches(&label);
            let mut children: Vec<TreeItem> = dir
                .dirs
                .into_iter()
                .filter_map(|(name, sub)| {
                    build(
                        app,
                        format!("{id}/{name}").into(),
                        name.clone(),
                        path.join(&name),
                        sub,
                        keep_all,
                        nodes,
                    )
                })
                .collect();
            let mut repos = dir.repos;
            repos.sort_by_key(|p| folder_name(p).to_lowercase());
            children.extend(
                repos
                    .iter()
                    .filter_map(|repo| app.repo_item(repo, keep_all, nodes)),
            );
            if children.is_empty() && !app.query.is_empty() {
                return None;
            }
            nodes.insert(id.clone(), Node::Folder { path });
            let expanded = app.is_open(&id);
            Some(
                TreeItem::new(id, label)
                    .children(children)
                    .expanded(expanded),
            )
        }
        build(
            self,
            format!("group:{}", root.display()).into(),
            name.to_string(),
            root.to_path_buf(),
            top,
            false,
            nodes,
        )
    }

    /// A repo row. Its submodules sit under it, then its linked worktrees;
    /// each worktree has its own submodules under it. With a filter, a row
    /// shows when its name or a name under it matches.
    fn repo_item(
        &self,
        path: &Path,
        keep_all: bool,
        nodes: &mut HashMap<SharedString, Node>,
    ) -> Option<TreeItem> {
        let id = work_folder_id(path);
        let list = self.worktrees.get(path);
        let keep_all = keep_all || self.matches(&folder_name(path));
        let main = list.and_then(|l| l.iter().find(|w| w.is_main));
        nodes.insert(
            id.clone(),
            Node::WorkFolder {
                path: path.to_path_buf(),
                branch: main.and_then(|w| w.branch.clone()),
                kind: FolderKind::Main,
                missing: !path.is_dir(),
                parent: None,
            },
        );
        // The repo's own submodules first, then its other worktrees.
        let mut children = self.submodule_items(path, None, keep_all, nodes);
        children.extend(
            list.into_iter()
                .flatten()
                .filter(|w| !w.is_main)
                .filter_map(|w| {
                    let keep = keep_all || self.matches(&w.name);
                    let modules = self.submodule_items(&w.path, None, keep, nodes);
                    if !keep && modules.is_empty() {
                        return None;
                    }
                    let child_id = work_folder_id(&w.path);
                    nodes.insert(
                        child_id.clone(),
                        Node::WorkFolder {
                            path: w.path.clone(),
                            branch: w.branch.clone(),
                            kind: FolderKind::Linked,
                            missing: w.missing,
                            parent: None,
                        },
                    );
                    Some(self.folder_item(child_id, w.name.clone(), modules))
                }),
        );
        if !keep_all && children.is_empty() {
            return None;
        }
        Some(self.folder_item(id, folder_name(path), children))
    }

    /// A row with `children` under it, unfolded unless the user folded it.
    fn folder_item(&self, id: SharedString, label: String, children: Vec<TreeItem>) -> TreeItem {
        let item = TreeItem::new(id.clone(), label);
        if children.is_empty() {
            item
        } else {
            let expanded = self.is_open(&id);
            item.children(children).expanded(expanded)
        }
    }

    /// Rows for the submodules of the work folder `folder`, each with the
    /// submodules inside it. `list` is given for those inside a submodule.
    /// A submodule shows once it was opened, until it is hidden; while the
    /// filter has text, the ones it finds show too. A row also shows for a
    /// shown submodule inside it.
    fn submodule_items(
        &self,
        folder: &Path,
        list: Option<&[Submodule]>,
        keep_all: bool,
        nodes: &mut HashMap<SharedString, Node>,
    ) -> Vec<TreeItem> {
        let list = list
            .or_else(|| self.submodules.get(folder).map(Vec::as_slice))
            .unwrap_or_default();
        list.iter()
            .filter_map(|module| {
                let shown = self.submodule_shown(&module.path);
                let keep = if self.query.is_empty() {
                    shown
                } else {
                    (keep_all && shown) || self.matches(&module.name)
                };
                let inner = self.submodule_items(&module.path, Some(&module.children), keep, nodes);
                if !keep && inner.is_empty() {
                    return None;
                }
                let id = work_folder_id(&module.path);
                nodes.insert(
                    id.clone(),
                    Node::WorkFolder {
                        path: module.path.clone(),
                        branch: None,
                        kind: FolderKind::Submodule,
                        missing: !module.initialized,
                        parent: Some((folder.to_path_buf(), module.name.clone())),
                    },
                );
                Some(self.folder_item(id, module.name.clone(), inner))
            })
            .collect()
    }

    fn render_sidebar(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let focused = self.sidebar_frame.contains_focused(window, cx);
        let app = cx.entity().downgrade();
        let theme = cx.theme();
        let tab_app = app.clone();
        let tabs = crate::page_tabs::bar("repo-list-tabs", usize::from(self.pinned_tab))
            .last_empty_space(div())
            .child(crate::page_tabs::tab(
                "icons/library-big.svg",
                "Repos",
                !self.pinned_tab,
            ))
            .child(crate::page_tabs::tab(
                "icons/pin.svg",
                "Pinned",
                self.pinned_tab,
            ))
            .on_click(move |ix, window, cx| {
                let _ = tab_app.update(cx, |app, cx| app.show_tab(*ix == 1, window, cx));
            });
        let header = h_flex()
            .flex_none()
            .pl_1()
            .pr_1()
            .gap_1()
            // Only as wide as its tabs, so its line ends with them. On a
            // sidebar too narrow for both, the tabs are cut, not the buttons.
            .child(div().flex_initial().min_w_0().overflow_hidden().child(tabs))
            .child(div().flex_1())
            .child(
                Button::new("rescan")
                    .icon(Icon::empty().path("icons/rotate-cw.svg"))
                    .ghost()
                    .tooltip("Scan the repo folders again")
                    .loading(self.rescanning)
                    .disabled(self.rescanning || self.library.entries.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| this.rescan(cx))),
            )
            .child({
                let picker = self.theme_picker.clone();
                Popover::new("theme-popover")
                    .anchor(Anchor::TopRight)
                    .open(self.theme_open)
                    .on_open_change(move |open, window, cx| {
                        let _ = app.update(cx, |app, cx| {
                            if *open {
                                app.open_theme_picker(cx);
                            } else {
                                app.close_theme_picker(window, cx);
                            }
                        });
                    })
                    .track_focus(&picker.focus_handle(cx))
                    .trigger(
                        Button::new("theme")
                            .icon(Icon::empty().path("icons/palette.svg"))
                            .ghost()
                            .tooltip(crate::shortcuts::tip("Theme", "Ctrl+Shift+T")),
                    )
                    .content(move |_, _, _| picker.clone())
            });
        let empty = if self.library.entries.is_empty() {
            Some("Drop a repo here, or a folder to add every repo inside it.")
        } else if self.pinned_tab && self.library.pinned.is_empty() {
            Some("Right-click a repo or folder and choose Pin to keep it here.")
        } else {
            None
        };
        if let Some(hint) = empty {
            return v_flex()
                .size_full()
                .track_focus(&self.sidebar_focus)
                .child(
                    crate::diff_view::tint_header(div().flex_none(), focused, cx.theme())
                        .child(header),
                )
                .child(
                    div()
                        .flex_1()
                        .p_4()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(hint),
                )
                .into_any_element();
        }

        let nodes = self.nodes.clone();
        let menu_nodes = self.nodes.clone();
        let app = cx.entity().downgrade();
        let menu_app = app.clone();
        let open_id = self.selected.as_deref().map(work_folder_id);
        let changed = self.changed.clone();
        let counts = self.counts.clone();
        let ci_states = Rc::new(self.ci.read(cx).states());
        let locked: HashSet<PathBuf> = self
            .worktrees
            .values()
            .flatten()
            .filter(|w| w.locked)
            .map(|w| w.path.clone())
            .collect();
        let pinned_rows = (!self.pinned_tab).then(|| self.pinned_rows.clone());
        let row_app = app.clone();
        let rows = tree(&self.tree, move |ix, entry, tree_selected, _window, cx| {
            let selected = open_id.as_ref() == Some(&entry.item().id);
            let item = entry.item();
            let theme = cx.theme();
            // Like Fork: a solid yellow folder, a book for a repo, a branch
            // in the accent colour for a linked worktree, a purple package
            // for a submodule, so it stands apart from a repo.
            let (icon, color, dim, dirty, kind, sync) = match nodes.get(&item.id) {
                Some(Node::WorkFolder {
                    path,
                    kind,
                    missing,
                    ..
                }) => {
                    let (icon, color) = match kind {
                        FolderKind::Main => ("icons/book-marked.svg", theme.muted_foreground),
                        FolderKind::Linked => ("icons/git-branch.svg", theme.info),
                        FolderKind::Submodule => ("icons/package.svg", theme.magenta),
                    };
                    let sync = counts.get(path).copied();
                    (
                        icon,
                        color,
                        *missing,
                        changed.contains(path),
                        Some(*kind),
                        sync,
                    )
                }
                _ => (
                    "icons/folder-solid.svg",
                    folder_color(),
                    false,
                    false,
                    None,
                    None,
                ),
            };
            let why_dim = if kind == Some(FolderKind::Submodule) {
                "not initialized"
            } else {
                "missing"
            };
            // A `*` after the name: the work folder has local changes.
            let label: SharedString = if dirty {
                format!("{}*", item.label).into()
            } else {
                item.label.clone()
            };
            let pinned = pinned_rows
                .as_ref()
                .is_some_and(|rows| rows.contains(&item.id));
            let pin_color = theme.muted_foreground;
            let is_locked = match nodes.get(&item.id) {
                Some(Node::WorkFolder { path, .. }) => locked.contains(path),
                _ => false,
            };
            let ci_state = match nodes.get(&item.id) {
                Some(Node::WorkFolder { path, .. }) => ci_states.get(path).copied(),
                _ => None,
            };
            // A submodule row has a button to take it off the list, shown
            // while the pointer is on the row.
            let hide = match nodes.get(&item.id) {
                Some(Node::WorkFolder {
                    path,
                    kind: FolderKind::Submodule,
                    ..
                }) => {
                    let (app, path) = (row_app.clone(), path.clone());
                    Some(
                        Button::new(("hide-submodule", ix))
                            .icon(Icon::empty().path("icons/eye-off.svg"))
                            .ghost()
                            .xsmall()
                            .tooltip(HIDE_SUBMODULE)
                            .on_click(move |_, _, cx| {
                                let _ =
                                    app.update(cx, |app, cx| app.show_submodule(&path, false, cx));
                            }),
                    )
                }
                _ => None,
            };
            let row_group = SharedString::from(format!("repo-row-{ix}"));
            let indent = upx(6. + 14. * entry.depth() as f32);
            // A row that folds has a chevron, as in the refs tree.
            let chevron = if entry.is_folder() {
                let path = if entry.is_expanded() {
                    "icons/chevron-down.svg"
                } else {
                    "icons/chevron-right.svg"
                };
                Icon::empty()
                    .path(path)
                    .xsmall()
                    .text_color(theme.muted_foreground)
                    .into_any_element()
            } else {
                div().flex_none().w(upx(12.)).into_any_element()
            };
            // The open work folder: an accent bar at the row's edge, its
            // icon and name in the accent colour and bold.
            let color = if selected { theme.blue } else { color };
            ListItem::new(ix)
                .pl(indent)
                .children(tree_selection(tree_selected, focused, indent, theme))
                .when(selected, |el| {
                    el.child(
                        div()
                            .absolute()
                            .left(-indent)
                            .top_0()
                            .bottom_0()
                            .w(upx(3.))
                            .bg(theme.blue),
                    )
                })
                .child(
                    h_flex()
                        .group(row_group.clone())
                        .w_full()
                        .gap_1p5()
                        .text_sm()
                        .when(dim, |el| el.opacity(0.5))
                        .child(chevron)
                        .child(Icon::empty().path(icon).small().text_color(color))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .when(selected, |el| {
                                    el.font_weight(FontWeight::SEMIBOLD).text_color(theme.blue)
                                })
                                .child(label),
                        )
                        .when(dim, |el| el.child(div().text_xs().child(why_dim)))
                        .child(div().flex_1())
                        .children(hide.map(|button| {
                            div()
                                .invisible()
                                .group_hover(row_group.clone(), |el| el.visible())
                                .child(button)
                        }))
                        .children(ci_state.map(|state| crate::ci::mark(state, theme)))
                        .children(
                            sync.and_then(|(ahead, behind)| sync_counts(ahead, behind, theme)),
                        )
                        .when(is_locked, |el| {
                            el.child(
                                Icon::empty()
                                    .path("icons/lock.svg")
                                    .xsmall()
                                    .text_color(pin_color),
                            )
                        })
                        .when(pinned, |el| {
                            el.child(
                                Icon::empty()
                                    .path("icons/pin.svg")
                                    .xsmall()
                                    .text_color(pin_color),
                            )
                        }),
                )
        })
        .context_menu(move |_ix, entry, mut menu, _window, cx| {
            let Some(node) = menu_nodes.get(&entry.item().id) else {
                return menu;
            };
            if let Node::WorkFolder {
                path,
                missing: true,
                parent: Some((parent, name)),
                ..
            } = node
            {
                let (path, parent, name) = (path.clone(), parent.clone(), name.clone());
                let app = menu_app.clone();
                menu = menu.item(PopupMenuItem::new("Initialize").on_click(move |_, _, cx| {
                    let (path, parent, name) = (path.clone(), parent.clone(), name.clone());
                    let _ = app.update(cx, |app, cx| app.initialize(path, parent, name, cx));
                }));
            }
            let folder = match node {
                Node::Folder { path } | Node::WorkFolder { path, .. } => path.clone(),
            };
            if folder.is_dir() {
                let reveal = folder.clone();
                menu = menu.item(PopupMenuItem::new(REVEAL).on_click(move |_, _, cx| {
                    cx.open_with_system(&reveal);
                }));
            }
            // The name the row shows, such as a worktree's.
            let name = entry.item().label.to_string();
            menu = menu.item(PopupMenuItem::new("Copy name").on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(name.clone()));
            }));
            if let Node::WorkFolder {
                kind: kind @ (FolderKind::Main | FolderKind::Linked),
                missing,
                ..
            } = node
            {
                menu = worktree_items(menu, &app, folder, *kind, *missing, cx);
            }
            if let Node::WorkFolder {
                path,
                kind: FolderKind::Submodule,
                ..
            } = node
            {
                let (app, path) = (app.clone(), path.clone());
                return menu
                    .separator()
                    .item(
                        PopupMenuItem::new(HIDE_SUBMODULE).on_click(move |_, _, cx| {
                            let _ = app.update(cx, |app, cx| app.show_submodule(&path, false, cx));
                        }),
                    );
            }
            // Repos and folders can be pinned and come off the list;
            // worktrees belong to their repo.
            let Some(path) = removable(node) else {
                return menu;
            };
            let pinned = app
                .upgrade()
                .is_some_and(|app| app.read(cx).library.is_pinned(&path));
            let (pin_app, pin_path) = (app.clone(), path.clone());
            let label = if pinned { "Unpin" } else { "Pin" };
            menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                let _ = pin_app.update(cx, |app, cx| app.set_pinned(&pin_path, !pinned, cx));
            }));
            let app = app.clone();
            menu.separator()
                .item(
                    PopupMenuItem::new("Remove from Grit…").on_click(move |_, window, cx| {
                        let _ = app.update(cx, |app, cx| app.ask_remove(path.clone(), window, cx));
                    }),
                )
        });
        // Enter in the filter opens the first repo it found.
        let filter = crate::nav::filter_keys_to(
            // Room above the box, so the header's tint stops short of it.
            div().flex_none().px_2().pt_1p5().pb_2(),
            &self.tree,
            Some(|id| id.starts_with("repo:")),
        )
        .child(
            Input::new(&self.filter).small().cleanable(true).prefix(
                Icon::empty()
                    .path("icons/search.svg")
                    .small()
                    .text_color(cx.theme().muted_foreground),
            ),
        );
        v_flex()
            .size_full()
            .track_focus(&self.sidebar_focus)
            .child(
                crate::diff_view::tint_header(div().flex_none(), focused, cx.theme()).child(header),
            )
            .child(filter)
            .child(
                crate::nav::tree_keys(
                    div().flex_1().min_h_0(),
                    &self.tree,
                    Some(self.filter.focus_handle(cx)),
                )
                // Delete (Cmd+Backspace on macOS) removes the row from the list.
                // Ctrl+C (Cmd+C) copies its name, as Copy name does.
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    let keys = &event.keystroke;
                    let m = &keys.modifiers;
                    if keys.key == "c" && (m.control || m.platform) && !m.alt && !m.shift {
                        let tree = this.tree.read(cx);
                        if let Some(name) = tree.selected_item().map(|item| item.label.to_string())
                        {
                            cx.stop_propagation();
                            cx.write_to_clipboard(ClipboardItem::new_string(name));
                        }
                        return;
                    }
                    let delete = keys.key == "delete"
                        || (keys.key == "backspace" && keys.modifiers.platform);
                    if !delete {
                        return;
                    }
                    let tree = this.tree.read(cx);
                    let Some(id) = tree.selected_item().map(|item| item.id.clone()) else {
                        return;
                    };
                    let Some(path) = this.nodes.get(&id).and_then(removable) else {
                        return;
                    };
                    cx.stop_propagation();
                    // On the Pinned tab, Delete unpins; it is easy to pin again.
                    if this.pinned_tab && this.library.is_pinned(&path) {
                        this.set_pinned(&path, false, cx);
                    } else {
                        this.ask_remove(path, window, cx);
                    }
                }))
                .child(rows),
            )
            .into_any_element()
    }

    fn render_detail(&mut self, cx: &mut Context<Self>) -> AnyElement {
        match self.selected.as_ref().and_then(|path| self.views.get(path)) {
            Some(view) => view.clone().into_any_element(),
            None => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(cx.theme().muted_foreground)
                .child("Select a repo or worktree on the left.")
                .into_any_element(),
        }
    }
}

impl Render for GritApp {
    fn render(&mut self, win: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.sidebar_shown(win);
        let sidebar = self.render_sidebar(win, cx);
        let detail = self.render_detail(cx);
        let background = skin::background(cx);
        let view = self
            .selected
            .as_ref()
            .and_then(|p| self.views.get(p))
            .cloned();
        let value = |name: &str| view.as_ref().and_then(|v| v.read(cx).skin_value(name, cx));
        let under = skin::decorations(false, value, cx);
        let over = skin::decorations(true, value, cx);
        let margins = skin::margins(cx);
        let theme = cx.theme();
        let status = self.status.clone();
        let updater = self.updater.clone();
        let show_bar = status.is_some() || updater.read(cx).is_visible();
        // grit's own title bar, in place of the system's: the app's name and
        // the folder open on the right. Drag it to move the window.
        let title = match &self.selected {
            Some(path) => format!("Grit  ·  {}", path.display()),
            None => "Grit".to_string(),
        };
        // Under a skin the bar is clear, over the skin's picture.
        let skinned = background.is_some();
        let title_bar = TitleBar::new()
            .when(skinned, |bar| {
                bar.bg(transparent_black())
                    .border_color(transparent_black())
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(title),
            );
        let window = v_flex()
            .flex_1()
            .min_h_0()
            .track_focus(&self.focus)
            .key_context("GritApp")
            .on_action(
                cx.listener(|this, _: &NextPanel, window, cx| this.on_panel_key(false, window, cx)),
            )
            .on_action(cx.listener(|this, _: &PreviousPanel, window, cx| {
                this.on_panel_key(true, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &NextPage, window, cx| this.next_page(false, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &PreviousPage, window, cx| this.next_page(true, window, cx)),
            )
            .capture_key_down(cx.listener(Self::on_app_key))
            .on_key_down(cx.listener(Self::on_space))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.add_paths(paths.paths().to_vec(), cx)
            }))
            .drag_over::<ExternalPaths>(|style, _, _, cx| {
                style.bg(cx.theme().primary.opacity(0.08))
            })
            .relative()
            .children(under)
            .when_some(margins, |el, m| {
                el.pt(m.top).pr(m.right).pb(m.bottom).pl(m.left)
            })
            .child(
                div().flex_1().min_h_0().child(
                    h_resizable("main")
                        .on_resize(prefs::remember(&[("sidebar", 0)]))
                        .child({
                            // Wide enough for the tabs and buttons at the top.
                            let range = upx(250.)..px(600.).max(upx(300.));
                            let size = prefs::panel_size("sidebar", 300., cx);
                            let open = size.max(range.start).min(range.end);
                            let sliding = shown < 1.;
                            resizable_panel()
                                .size(size)
                                .fixed()
                                .visible(shown > 0.)
                                // While it slides, the panel narrows and the list
                                // in it keeps its width and slides out to the left.
                                .size_range(if sliding { px(0.)..open * shown } else { range })
                                .bg(theme.sidebar)
                                .child(
                                    div().size_full().overflow_hidden().child(
                                        div()
                                            .h_full()
                                            .map(|el| {
                                                if sliding {
                                                    el.flex_none().w(open).ml(open * shown - open)
                                                } else {
                                                    el.w_full()
                                                }
                                            })
                                            .child(skin::focus_frame(
                                                Part::Sidebar,
                                                &self.sidebar_frame,
                                                sidebar,
                                                cx,
                                            )),
                                    ),
                                )
                        })
                        .child(resizable_panel().child(detail)),
                ),
            )
            .when(show_bar, |el| {
                el.child(skin::frame_bar(
                    Part::StatusBar,
                    h_flex()
                        .flex_none()
                        .gap_3()
                        .px_3()
                        .py_1()
                        .text_xs()
                        .border_t_1()
                        .border_color(theme.border)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(theme.muted_foreground)
                                .children(status),
                        )
                        .child(updater),
                    cx,
                ))
            })
            .children(over);
        // A skin's picture, under everything else, the title bar too.
        v_flex()
            .size_full()
            .relative()
            .bg(theme.background)
            .text_color(theme.foreground)
            .children(background)
            .child(title_bar)
            .child(window)
    }
}

/// The folder icon's yellow, as in Explorer and Fork.
fn folder_color() -> Hsla {
    hsla(42. / 360., 0.92, 0.62, 1.)
}

/// Reads the worktrees of `repos`, and the submodules of each work folder.
/// Slow on many repos, so it runs off the UI thread.
fn read_folders(repos: Vec<PathBuf>) -> Folders {
    let mut found = Folders::default();
    for path in repos {
        let list = repo::worktrees(&path).unwrap_or_default();
        let folders = std::iter::once(path.clone()).chain(
            list.iter()
                .filter(|w| !w.is_main && !w.missing)
                .map(|w| w.path.clone()),
        );
        for folder in folders {
            if folder.is_dir() {
                let modules = submodule::submodules(&folder).unwrap_or_default();
                found.submodules.push((folder, modules));
            }
        }
        found.worktrees.push((path, list));
    }
    found
}

/// Every repo in the library, on its own or in a group.
/// Commits to pull and to push, as `2↓ 1↑`, after a repo or branch name.
/// The numbers are in the main text colour and the arrows grey, so the
/// numbers read first. `None` when there are neither.
pub fn sync_counts(ahead: u32, behind: u32, theme: &Theme) -> Option<Div> {
    if ahead == 0 && behind == 0 {
        return None;
    }
    let number = theme.foreground;
    let count = |n: u32, arrow: &'static str| {
        (n > 0).then(|| {
            h_flex()
                .child(div().text_color(number).child(n.to_string()))
                .child(arrow)
        })
    };
    Some(
        h_flex()
            .flex_none()
            .gap_1()
            .text_xs()
            .text_color(theme.muted_foreground)
            .children(count(behind, "↓"))
            .children(count(ahead, "↑")),
    )
}

/// Fetches every repo in `repos` in the background, four at a time.
fn fetch_all(repos: &[PathBuf]) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..repos.len().min(4) {
            scope.spawn(|| {
                while let Some(repo) = repos.get(next.fetch_add(1, Ordering::Relaxed)) {
                    // Quiet on purpose; see `GritApp::fetch_due`.
                    let _ = remote::fetch_in_background(repo);
                }
            });
        }
    });
}

fn all_repos(library: &Library) -> Vec<PathBuf> {
    library
        .entries
        .iter()
        .flat_map(|entry| match entry {
            Entry::Repo { path } => vec![path.clone()],
            Entry::Group { repos, .. } => repos.clone(),
        })
        .collect()
}

/// The menu item that opens a folder in the system's file manager.
pub const REVEAL: &str = if cfg!(target_os = "macos") {
    "Show in Finder"
} else {
    "Show in Explorer"
};

/// The folder a row's Pin and Remove act on: a repo or a folder of a group.
/// Worktrees and submodules come and go with their repo.
/// The worktree items in the menu of a repo or linked worktree row: New
/// worktree on both; Lock or Unlock and Remove on a worktree; Prune where
/// git still lists a worktree whose folder is gone.
fn worktree_items(
    mut menu: PopupMenu,
    app: &WeakEntity<GritApp>,
    folder: PathBuf,
    kind: FolderKind,
    missing: bool,
    cx: &App,
) -> PopupMenu {
    let Some(this) = app.upgrade() else {
        return menu;
    };
    let this = this.read(cx);
    let Some(main) = this.main_of(&folder) else {
        return menu;
    };
    let any_missing = this
        .worktrees
        .get(&main)
        .is_some_and(|list| list.iter().any(|w| w.missing));
    let locked = this.linked_worktree(&folder).is_some_and(|w| w.locked);
    menu = menu.separator();
    if !missing {
        let (app, here) = (app.clone(), folder.clone());
        menu = menu.item(
            PopupMenuItem::new("New worktree…").on_click(move |_, window, cx| {
                let here = here.clone();
                let _ = app.update(cx, |app, cx| app.ask_new_worktree(here, None, window, cx));
            }),
        );
    }
    if kind == FolderKind::Linked && !missing {
        let (lock_app, lock_main, lock_folder) = (app.clone(), main.clone(), folder.clone());
        let name = folder_name(&folder);
        let label = if locked { "Unlock" } else { "Lock" };
        menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
            let (main, folder) = (lock_main.clone(), lock_folder.clone());
            let done = if locked {
                format!("Unlocked the worktree {name}")
            } else {
                format!("Locked the worktree {name}")
            };
            let _ = lock_app.update(cx, |app, cx| {
                app.run_worktree_git(done, cx, move || {
                    if locked {
                        worktree::unlock(&main, &folder)
                    } else {
                        worktree::lock(&main, &folder)
                    }
                });
            });
        }));
        let (app, folder) = (app.clone(), folder.clone());
        menu = menu.item(
            PopupMenuItem::new("Remove worktree…")
                .disabled(locked)
                .on_click(move |_, window, cx| {
                    let folder = folder.clone();
                    let _ = app.update(cx, |app, cx| app.ask_remove_worktree(folder, window, cx));
                }),
        );
    }
    if any_missing && (kind == FolderKind::Main || missing) {
        let app = app.clone();
        menu = menu.item(
            PopupMenuItem::new("Prune worktrees").on_click(move |_, _, cx| {
                let main = main.clone();
                let _ = app.update(cx, |_, cx| {
                    let task = cx.background_spawn(async move { worktree::prune(&main) });
                    cx.spawn(async move |this, cx| {
                        let result = task.await;
                        let _ = this.update(cx, |this, cx| {
                            this.status = Some(match result {
                                Ok(1) => "Pruned 1 worktree whose folder was gone".into(),
                                Ok(n) => {
                                    format!("Pruned {n} worktrees whose folders were gone").into()
                                }
                                Err(err) => format!("{err:#}").into(),
                            });
                            this.reload_worktrees(cx);
                        });
                    })
                    .detach();
                });
            }),
        );
    }
    menu
}

fn removable(node: &Node) -> Option<PathBuf> {
    match node {
        Node::Folder { path } => Some(path.clone()),
        Node::WorkFolder {
            path,
            kind: FolderKind::Main,
            ..
        } => Some(path.clone()),
        Node::WorkFolder { .. } => None,
    }
}

/// Row id for a work folder. Top-level ids carry the path after the first `:`.
fn work_folder_id(path: &Path) -> SharedString {
    format!("repo:{}", path.display()).into()
}

/// Rows for the repo list: the folders, then the repos, each sorted by the
/// lowercase name they come with.
fn folders_then_repos(
    mut groups: Vec<(String, TreeItem)>,
    mut repos: Vec<(String, TreeItem)>,
) -> Vec<TreeItem> {
    groups.sort_by(|a, b| a.0.cmp(&b.0));
    repos.sort_by(|a, b| a.0.cmp(&b.0));
    groups
        .into_iter()
        .chain(repos)
        .map(|(_, item)| item)
        .collect()
}

fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::{SIDEBAR_SLIDE, slide_ease, slide_ease_inverse};

    #[test]
    fn slide_starts_gently_and_turning_back_keeps_the_list_where_it_is() {
        // One slow frame in moves the list less than a third of the way.
        let frame = 33. / SIDEBAR_SLIDE.as_millis() as f32;
        assert!(slide_ease(frame) < 0.3);
        assert_eq!(slide_ease(0.), 0.);
        assert!((slide_ease(1.) - 1.).abs() < 1e-6);
        // Turning back starts the other way from the same place.
        for t in [0.1, 0.4, 0.7, 0.95] {
            let done = slide_ease(t);
            let back = slide_ease(slide_ease_inverse(1. - done));
            assert!((back - (1. - done)).abs() < 1e-4, "{t}");
        }
    }
}

//! The window: tracked repos and their worktrees on the left, the selected
//! one on the right, both always on screen.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::tree::{TreeEvent, TreeItem, TreeState, tree};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use twig_core::library::{Added, Entry, Library};
use twig_core::repo::{self, Worktree};

use crate::repo_view::RepoView;
use crate::updater::Updater;

/// What a row in the left pane stands for.
#[derive(Clone)]
enum Node {
    /// A folder added as a group, or a folder inside one.
    Folder,
    /// A repo's main work folder, or one of its linked worktrees.
    WorkFolder {
        path: PathBuf,
        branch: Option<String>,
        linked: bool,
        missing: bool,
    },
}

pub struct TwigApp {
    library: Library,
    library_file: PathBuf,
    /// Worktrees per tracked repo, filled in the background.
    worktrees: HashMap<PathBuf, Vec<Worktree>>,
    tree: Entity<TreeState>,
    /// Tree row id → what the row stands for. Rebuilt with the tree.
    nodes: Rc<HashMap<SharedString, Node>>,
    /// Rows the user folded. Everything else starts unfolded.
    collapsed: HashSet<SharedString>,
    selected: Option<PathBuf>,
    /// One view per work folder opened so far, so going back to a repo is instant.
    views: HashMap<PathBuf, Entity<RepoView>>,
    status: Option<SharedString>,
    /// The update offer, shown in the status bar.
    updater: Entity<Updater>,
    _subscriptions: Vec<Subscription>,
}

impl TwigApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // TWIG_LIBRARY points twig at another repo list, for tests.
        let library_file = std::env::var_os("TWIG_LIBRARY")
            .map(PathBuf::from)
            .or_else(|| Library::default_file().ok())
            .unwrap_or_else(|| PathBuf::from("twig-library.json"));
        let (library, status) = match Library::load(&library_file) {
            Ok(library) => (library, None),
            Err(err) => (Library::default(), Some(format!("{err:#}").into())),
        };
        let tree = cx.new(|cx| TreeState::new(cx));
        let updater = cx.new(Updater::new);
        let subscriptions = vec![
            cx.observe(&updater, |_, _, cx| cx.notify()),
            // Coming back to twig after working elsewhere: read the local changes again.
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.refresh_selected(cx);
                }
            }),
            cx.observe(&tree, |this, tree, cx| this.on_tree_changed(&tree, cx)),
            cx.subscribe(&tree, |this, _, event: &TreeEvent, cx| {
                this.on_fold(event, cx)
            }),
        ];
        let mut this = Self {
            library,
            library_file,
            worktrees: HashMap::new(),
            tree,
            nodes: Rc::default(),
            collapsed: HashSet::new(),
            selected: None,
            views: HashMap::new(),
            status,
            updater,
            _subscriptions: subscriptions,
        };
        this.rebuild_tree(cx);
        let repos = all_repos(&this.library);
        this.load_worktrees(repos, cx);
        // Paths on the command line are added as if they were dropped.
        let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
        if !args.is_empty() {
            this.add_paths(args, cx);
        }
        this
    }

    /// Reads the worktrees of `repos` off the UI thread, then redraws the tree.
    fn load_worktrees(&mut self, repos: Vec<PathBuf>, cx: &mut Context<Self>) {
        if repos.is_empty() {
            return;
        }
        let task = cx.background_spawn(async move {
            repos
                .into_iter()
                .map(|path| {
                    let list = repo::worktrees(&path).unwrap_or_default();
                    (path, list)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |this, cx| {
                this.worktrees.extend(found);
                this.rebuild_tree(cx);
            });
        })
        .detach();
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
            });
        })
        .detach();
    }

    fn remove_entry(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.library.remove(path) {
            if let Err(err) = self.library.save(&self.library_file) {
                self.status = Some(format!("Cannot save the repo list: {err:#}").into());
            }
            self.rebuild_tree(cx);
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
        let Some(Node::WorkFolder {
            path,
            branch,
            missing: false,
            ..
        }) = self.nodes.get(id).cloned()
        else {
            return false;
        };
        if self.selected.as_ref() != Some(&path) || !self.views.contains_key(&path) {
            match self.views.get(&path) {
                // Back to a repo opened before: its view is ready, its status may be old.
                Some(view) => view.update(cx, |view, cx| view.refresh(cx)),
                None => {
                    let view = cx.new(|cx| RepoView::new(path.clone(), branch, cx));
                    self.views.insert(path.clone(), view);
                }
            }
            self.selected = Some(path);
            cx.notify();
        }
        true
    }

    fn refresh_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = self.selected.as_ref().and_then(|path| self.views.get(path)) {
            view.update(cx, |view, cx| view.refresh(cx));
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
        match event {
            TreeEvent::Expanded(id) => self.collapsed.remove(id),
            TreeEvent::Collapsed(id) => self.collapsed.insert(id.clone()),
        };
    }

    /// Builds the left pane from the library and the worktrees read so far.
    fn rebuild_tree(&mut self, cx: &mut Context<Self>) {
        let mut nodes = HashMap::new();
        let mut groups = Vec::new();
        let mut repos = Vec::new();
        for entry in &self.library.entries {
            match entry {
                Entry::Group {
                    name,
                    path,
                    repos: members,
                } => {
                    groups.push((
                        name.to_lowercase(),
                        self.group_item(name, path, members, &mut nodes),
                    ));
                }
                Entry::Repo { path } => {
                    repos.push((
                        folder_name(path).to_lowercase(),
                        self.repo_item(path, &mut nodes),
                    ));
                }
            }
        }
        groups.sort_by(|a, b| a.0.cmp(&b.0));
        repos.sort_by(|a, b| a.0.cmp(&b.0));
        let items: Vec<TreeItem> = groups
            .into_iter()
            .chain(repos)
            .map(|(_, item)| item)
            .collect();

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

    /// A folder added as a group. Repos in sub-folders sit under folder rows,
    /// as on disk.
    fn group_item(
        &self,
        name: &str,
        root: &Path,
        members: &[PathBuf],
        nodes: &mut HashMap<SharedString, Node>,
    ) -> TreeItem {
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

        fn build(
            app: &TwigApp,
            id: SharedString,
            label: String,
            dir: Dir,
            nodes: &mut HashMap<SharedString, Node>,
        ) -> TreeItem {
            let mut children: Vec<TreeItem> = dir
                .dirs
                .into_iter()
                .map(|(name, sub)| build(app, format!("{id}/{name}").into(), name, sub, nodes))
                .collect();
            let mut repos = dir.repos;
            repos.sort_by_key(|p| folder_name(p).to_lowercase());
            children.extend(repos.iter().map(|repo| app.repo_item(repo, nodes)));
            nodes.insert(id.clone(), Node::Folder);
            let expanded = !app.collapsed.contains(&id);
            TreeItem::new(id, label)
                .children(children)
                .expanded(expanded)
        }
        build(
            self,
            format!("group:{}", root.display()).into(),
            name.to_string(),
            top,
            nodes,
        )
    }

    /// A repo row. Its linked worktrees sit under it.
    fn repo_item(&self, path: &Path, nodes: &mut HashMap<SharedString, Node>) -> TreeItem {
        let id = work_folder_id(path);
        let list = self.worktrees.get(path);
        let main = list.and_then(|l| l.iter().find(|w| w.is_main));
        nodes.insert(
            id.clone(),
            Node::WorkFolder {
                path: path.to_path_buf(),
                branch: main.and_then(|w| w.branch.clone()),
                linked: false,
                missing: !path.is_dir(),
            },
        );
        let linked: Vec<TreeItem> = list
            .into_iter()
            .flatten()
            .filter(|w| !w.is_main)
            .map(|w| {
                let child_id = work_folder_id(&w.path);
                nodes.insert(
                    child_id.clone(),
                    Node::WorkFolder {
                        path: w.path.clone(),
                        branch: w.branch.clone(),
                        linked: true,
                        missing: w.missing,
                    },
                );
                TreeItem::new(child_id, w.name.clone())
            })
            .collect();
        let item = TreeItem::new(id.clone(), folder_name(path));
        if linked.is_empty() {
            item
        } else {
            let expanded = !self.collapsed.contains(&id);
            item.children(linked).expanded(expanded)
        }
    }

    fn render_sidebar(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let header = h_flex()
            .flex_none()
            .px_3()
            .py_2()
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.muted_foreground)
            .child("Repositories");
        if self.library.entries.is_empty() {
            return v_flex()
                .size_full()
                .child(header)
                .child(
                    div()
                        .flex_1()
                        .p_4()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("Drop a repo here, or a folder to add every repo inside it."),
                )
                .into_any_element();
        }

        let nodes = self.nodes.clone();
        let app = cx.entity().downgrade();
        let rows = tree(&self.tree, move |ix, entry, _selected, _window, cx| {
            let item = entry.item();
            let theme = cx.theme();
            let (icon, branch, dim) = match nodes.get(&item.id) {
                Some(Node::WorkFolder {
                    branch,
                    linked,
                    missing,
                    ..
                }) => {
                    let icon = if *linked {
                        "icons/git-branch.svg"
                    } else {
                        "icons/folder-git-2.svg"
                    };
                    (icon, branch.clone(), *missing)
                }
                _ => (
                    if entry.is_expanded() {
                        "icons/folder-open.svg"
                    } else {
                        "icons/folder.svg"
                    },
                    None,
                    false,
                ),
            };
            let indent = px(10. + 14. * entry.depth() as f32);
            ListItem::new(ix).pl(indent).child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .text_sm()
                    .when(dim, |el| el.opacity(0.5))
                    .child(
                        Icon::empty()
                            .path(icon)
                            .small()
                            .text_color(theme.muted_foreground),
                    )
                    .child(div().flex_none().child(item.label.clone()))
                    .when_some(branch, |el, branch| {
                        el.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(branch),
                        )
                    })
                    .when(dim, |el| el.child(div().text_xs().child("missing"))),
            )
        })
        .context_menu(move |_ix, entry, menu, _window, cx| {
            // Only top-level rows can be removed; a repo inside a group goes with its group.
            if entry.depth() != 0 {
                return menu;
            }
            let id = entry.item().id.clone();
            let path = id.split_once(':').map(|(_, p)| PathBuf::from(p));
            let Some(path) = path else { return menu };
            let app = app.clone();
            let _ = cx;
            menu.item(
                PopupMenuItem::new("Remove from twig").on_click(move |_, _, cx| {
                    let _ = app.update(cx, |app, cx| app.remove_entry(&path, cx));
                }),
            )
        });
        v_flex()
            .size_full()
            .child(header)
            .child(div().flex_1().min_h_0().child(rows))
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

impl Render for TwigApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sidebar = self.render_sidebar(cx);
        let detail = self.render_detail(cx);
        let theme = cx.theme();
        let status = self.status.clone();
        let updater = self.updater.clone();
        let show_bar = status.is_some() || updater.read(cx).is_visible();
        v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.add_paths(paths.paths().to_vec(), cx)
            }))
            .drag_over::<ExternalPaths>(|style, _, _, cx| {
                style.bg(cx.theme().primary.opacity(0.08))
            })
            .child(
                div().flex_1().min_h_0().child(
                    h_resizable("main")
                        .child(
                            resizable_panel()
                                .size(px(300.))
                                .size_range(px(180.)..px(600.))
                                .bg(theme.sidebar)
                                .child(sidebar),
                        )
                        .child(resizable_panel().child(detail)),
                ),
            )
            .when(show_bar, |el| {
                el.child(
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
                )
            })
    }
}

/// Every repo in the library, on its own or in a group.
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

/// Row id for a work folder. Top-level ids carry the path after the first `:`.
fn work_folder_id(path: &Path) -> SharedString {
    format!("repo:{}", path.display()).into()
}

fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

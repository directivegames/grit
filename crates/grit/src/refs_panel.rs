//! The refs tree beside the commit list, as in Fork: a filter, then
//! branches, remotes, tags, stashes and submodules. Names with `/` fold into
//! folders. Clicking a ref shows its commit. Double-clicking a branch checks
//! it out; right-clicking a branch, tag or stash offers what can be done with it.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::tree::{TreeEvent, TreeItem, TreeState, tree};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, Theme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::diff_view::{tint_header, tree_selection};
use crate::zoom::upx;
use grit_core::ObjectId;
use grit_core::branch;
use grit_core::refs::{self, Refs};
use grit_core::repo::Scope;
use grit_core::submodule;

/// What the user asked for in the refs tree. The repo view asks before a
/// change and runs it.
pub enum RefsEvent {
    /// Show a commit.
    Show(ObjectId),
    /// Show the commit of the checked-out branch, which was clicked.
    ShowHead(ObjectId),
    /// Check out a local branch, or a remote one (`remote` is its remote).
    Checkout {
        remote: Option<String>,
        branch: String,
    },
    /// Merge a branch (`feature`, `origin/feature`) into the checked-out one.
    Merge(String),
    PushTag(String),
    DeleteTag {
        name: String,
        on_remote: bool,
    },
    /// Open the submodule at this path in the work folder.
    OpenSubmodule(String),
    /// Put the submodule at this path in the repo list, or take it off.
    ShowSubmodule(String, bool),
    /// Make a branch that starts at this branch (`main`, `origin/main`).
    NewBranch(String),
    /// Make a worktree with this branch checked out. A remote branch comes
    /// by its short name, so git makes a local branch that tracks it.
    NewWorktree(String),
    /// Show only the commits this reaches in the commit list, or every
    /// branch again.
    ShowOnly(Scope),
    RenameBranch(String),
    DeleteBranch(String),
    PushBranch {
        remote: String,
        name: String,
    },
    DeleteRemoteBranch {
        remote: String,
        name: String,
    },
    AddSubmodule,
    /// Check out a submodule at its recorded commit; `None` does them all.
    UpdateSubmodule(Option<String>),
    /// Copy the URL in `.gitmodules` to the config; `None` does them all.
    SyncSubmodule(Option<String>),
    RemoveSubmodule(String),
    /// Add a remote; `name` is the name to offer, `origin` when there is none.
    AddRemote {
        name: String,
    },
    FetchRemote(String),
    /// Open Clean up merged branches on this remote.
    CleanUpRemote(String),
    /// Rename a remote or change its URL.
    EditRemote {
        name: String,
        url: String,
    },
    RemoveRemote(String),
    /// Stash the local changes.
    NewStash,
    /// Apply stash `stash@{index}`, whose commit is `target`, and drop it
    /// after when `pop` is set.
    ApplyStash {
        index: usize,
        target: ObjectId,
        pop: bool,
    },
    DropStash {
        index: usize,
        target: ObjectId,
        message: String,
    },
    /// Make a branch from a stash, with its changes applied.
    StashBranch {
        index: usize,
        target: ObjectId,
    },
}

#[derive(Clone)]
enum Node {
    Section,
    Folder,
    Branch {
        target: ObjectId,
        head: bool,
        name: String,
        /// Commits to push to and pull from its upstream.
        ahead: u32,
        behind: u32,
    },
    Remote {
        name: String,
        url: Option<String>,
        github: bool,
    },
    RemoteBranch {
        target: ObjectId,
        remote: String,
        name: String,
        /// The remote's default branch, where `origin/HEAD` points.
        default: bool,
    },
    Tag {
        target: ObjectId,
        name: String,
    },
    Stash {
        target: ObjectId,
        /// Its place in the list: `stash@{index}`.
        index: usize,
        message: String,
    },
    Submodule {
        /// Its path in the work folder, as in `.gitmodules`.
        path: String,
    },
}

impl Node {
    fn target(&self) -> Option<ObjectId> {
        match self {
            Node::Branch { target, .. }
            | Node::RemoteBranch { target, .. }
            | Node::Tag { target, .. }
            | Node::Stash { target, .. } => Some(*target),
            _ => None,
        }
    }
}

const BRANCHES: &str = "sec:branches";
const REMOTES: &str = "sec:remotes";
const TAGS: &str = "sec:tags";
const STASHES: &str = "sec:stashes";
const SUBMODULES: &str = "sec:submodules";

pub struct RefsPanel {
    /// The panel's frame in the repo view: the keys are somewhere in the
    /// panel while it holds them, and the panel's header is tinted.
    pub frame: FocusHandle,
    repo: PathBuf,
    refs: Option<Refs>,
    error: Option<SharedString>,
    filter: Entity<InputState>,
    tree: Entity<TreeState>,
    nodes: Rc<HashMap<SharedString, Node>>,
    /// Rows the user opened or closed. Others use their default.
    folded: HashMap<SharedString, bool>,
    /// The row last reported, so a redraw doesn't report it again.
    shown: Option<SharedString>,
    /// The remote tags are pushed to, for the tag menu.
    tag_remote: Option<String>,
    /// Submodule paths with changes, marked with `*`.
    changed_submodules: Vec<String>,
    /// What the commit list shows, so a branch's menu can offer to go back
    /// to every branch.
    scope: Scope,
    _load: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<RefsEvent> for RefsPanel {}

impl RefsPanel {
    pub fn new(repo: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter"));
        let tree = cx.new(|cx| TreeState::new(cx));
        let subscriptions = vec![
            cx.subscribe(&filter, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.rebuild(cx);
                }
            }),
            cx.subscribe(&tree, |this, _, event: &TreeEvent, cx| {
                let (TreeEvent::Expanded(id) | TreeEvent::Collapsed(id)) = event;
                // While filtering everything is open; don't remember that.
                if !this.filtering(cx) {
                    this.folded
                        .insert(id.clone(), matches!(event, TreeEvent::Expanded(_)));
                }
            }),
            cx.observe(&tree, |this, tree, cx| {
                let id = tree.read(cx).selected_item().map(|i| i.id.clone());
                if id == this.shown {
                    return;
                }
                this.shown = id.clone();
                let node = id.and_then(|id| this.nodes.get(&id));
                if let Some(target) = node.and_then(Node::target) {
                    let head = matches!(node, Some(Node::Branch { head: true, .. }));
                    cx.emit(if head {
                        RefsEvent::ShowHead(target)
                    } else {
                        RefsEvent::Show(target)
                    });
                }
            }),
        ];
        let mut this = Self {
            repo,
            frame: cx.focus_handle(),
            refs: None,
            error: None,
            filter,
            tree,
            nodes: Rc::default(),
            folded: HashMap::new(),
            shown: None,
            tag_remote: None,
            changed_submodules: Vec::new(),
            scope: Scope::All,
            _load: None,
            _subscriptions: subscriptions,
        };
        this.refresh(cx);
        this
    }

    /// Gives the keys to the refs tree, for Tab.
    pub fn focus_tree(&self, window: &mut Window, cx: &mut App) {
        self.tree.update(cx, |tree, cx| tree.focus(window, cx));
    }

    /// Puts the keys in the filter box.
    pub fn focus_filter(&self, window: &mut Window, cx: &mut App) {
        let handle = self.filter.focus_handle(cx);
        window.focus(&handle, cx);
    }

    /// Reads the refs again, for example after a fetch or a commit.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let repo = self.repo.clone();
        let task = cx.background_spawn(async move {
            let refs = refs::refs(&repo).map_err(|e| format!("{e:#}"));
            (refs, branch::tag_remote(&repo))
        });
        self._load = Some(cx.spawn(async move |this, cx| {
            let (result, remote) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.tag_remote = remote;
                match result {
                    Ok(refs) => {
                        this.refs = Some(refs);
                        this.error = None;
                    }
                    Err(err) => this.error = Some(err.into()),
                }
                let place = this.tree.read(cx).selected_entry().map(|e| e.depth());
                let place = place.zip(this.tree.read(cx).selected_index());
                this.rebuild(cx);
                if let Some((depth, ix)) = place {
                    this.select_near(ix, depth, cx);
                }
            });
        }));
    }

    /// The selected row is gone, as when its branch, tag or stash was
    /// deleted: selects the row that took its place at index `ix`, or the
    /// one above, preferring one at the same `depth` so the selection stays
    /// in its section. The commit list then shows that row's commit.
    fn select_near(&mut self, ix: usize, depth: usize, cx: &mut Context<Self>) {
        self.tree.update(cx, |tree, cx| {
            if tree.selected_index().is_some() {
                return;
            }
            let at = |ix: usize| tree.entry(ix).map(|e| e.depth());
            let near = [Some(ix), ix.checked_sub(1)]
                .into_iter()
                .flatten()
                .find(|&ix| at(ix) == Some(depth))
                .or_else(|| (0..=ix).rev().find(|&ix| at(ix).is_some()));
            if let Some(ix) = near {
                tree.set_selected_index(Some(ix), cx);
                tree.scroll_to_item(ix, ScrollStrategy::Nearest);
            }
        });
    }

    /// The checked-out branch, if HEAD is on one.
    fn head_branch(&self) -> Option<String> {
        let refs = self.refs.as_ref()?;
        refs.branches
            .iter()
            .find(|b| b.is_head)
            .map(|b| b.name.clone())
    }

    fn filtering(&self, cx: &App) -> bool {
        !self.filter.read(cx).value().trim().is_empty()
    }

    /// The read refs, once they are read.
    pub fn refs(&self) -> Option<&Refs> {
        self.refs.as_ref()
    }

    /// Tells the panel what the commit list shows.
    pub fn set_scope(&mut self, scope: Scope) {
        self.scope = scope;
    }

    /// Marks the submodules at `paths` as having changes.
    pub fn set_changed_submodules(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        if paths != self.changed_submodules {
            self.changed_submodules = paths;
            self.rebuild(cx);
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let Some(refs) = &self.refs else {
            cx.notify();
            return;
        };
        let query = self.filter.read(cx).value().trim().to_lowercase();
        let filtering = !query.is_empty();
        let matches = |name: &str| !filtering || name.to_lowercase().contains(&query);
        let head_branch = refs
            .branches
            .iter()
            .find(|b| b.is_head)
            .map(|b| b.name.clone());
        let folded = &self.folded;
        let open =
            |id: &str, default: bool| filtering || folded.get(id).copied().unwrap_or(default);
        let mut nodes = HashMap::new();
        let mut sections = Vec::new();

        // Branches: the folder holding the checked-out branch starts open.
        let branches: Vec<_> = refs
            .branches
            .iter()
            .filter(|b| matches(&b.name))
            .map(|b| {
                let node = Node::Branch {
                    target: b.target,
                    head: b.is_head,
                    name: b.name.clone(),
                    ahead: b.ahead,
                    behind: b.behind,
                };
                (b.name.clone(), node)
            })
            .collect();
        let head_dirs = head_branch.as_deref().map(parent_dirs).unwrap_or_default();
        let count = branches.len();
        let children = nest("b:", branches, &mut nodes, &|dir| {
            open(&format!("b:dir:{dir}"), head_dirs.iter().any(|d| d == dir))
        });
        sections.push(section(
            BRANCHES,
            "Branches",
            count,
            children,
            open(BRANCHES, true),
            filtering,
            &mut nodes,
        ));

        // Remotes, each with its branches.
        let mut remote_items = Vec::new();
        for remote in &refs.remotes {
            let prefix = format!("r:{}/", remote.name);
            let leaves: Vec<_> = remote
                .branches
                .iter()
                .filter(|b| matches(&format!("{}/{}", remote.name, b.name)))
                .map(|b| {
                    let node = Node::RemoteBranch {
                        target: b.target,
                        remote: remote.name.clone(),
                        name: b.name.clone(),
                        default: remote.default.as_deref() == Some(b.name.as_str()),
                    };
                    (b.name.clone(), node)
                })
                .collect();
            if filtering && leaves.is_empty() {
                continue;
            }
            let children = nest(&prefix, leaves, &mut nodes, &|dir| {
                open(&format!("{prefix}dir:{dir}"), false)
            });
            let id: SharedString = format!("remote:{}", remote.name).into();
            nodes.insert(
                id.clone(),
                Node::Remote {
                    name: remote.name.clone(),
                    url: remote.url.clone(),
                    github: remote.is_github(),
                },
            );
            let expanded = open(&id, false);
            remote_items.push(
                TreeItem::new(id, remote.name.clone())
                    .children(children)
                    .expanded(expanded),
            );
        }
        let remotes_shown = !filtering || !remote_items.is_empty();
        if remotes_shown {
            let id: SharedString = REMOTES.into();
            nodes.insert(id.clone(), Node::Section);
            sections.push(Some(
                TreeItem::new(id, "Remotes")
                    .children(remote_items)
                    .expanded(open(REMOTES, true)),
            ));
        }

        let tags: Vec<_> = refs
            .tags
            .iter()
            .filter(|t| matches(&t.name))
            .map(|t| {
                let node = Node::Tag {
                    target: t.target,
                    name: t.name.clone(),
                };
                (t.name.clone(), node)
            })
            .collect();
        let count = tags.len();
        let children = nest("t:", tags, &mut nodes, &|dir| {
            open(&format!("t:dir:{dir}"), false)
        });
        sections.push(section(
            TAGS,
            "Tags",
            count,
            children,
            open(TAGS, false),
            filtering,
            &mut nodes,
        ));

        let stashes: Vec<TreeItem> = refs
            .stashes
            .iter()
            .filter(|s| matches(&s.message))
            .map(|s| {
                let id: SharedString = format!("s:{}", s.index).into();
                nodes.insert(
                    id.clone(),
                    Node::Stash {
                        target: s.target,
                        index: s.index,
                        message: s.message.clone(),
                    },
                );
                TreeItem::new(id, format!("stash@{{{}}}  {}", s.index, s.message))
            })
            .collect();
        let count = stashes.len();
        sections.push(section(
            STASHES,
            "Stashes",
            count,
            stashes,
            open(STASHES, false),
            filtering,
            &mut nodes,
        ));

        let submodules: Vec<TreeItem> = refs
            .submodules
            .iter()
            .filter(|m| matches(&m.name) || matches(&m.path))
            .map(|m| {
                let id: SharedString = format!("m:{}", m.name).into();
                nodes.insert(
                    id.clone(),
                    Node::Submodule {
                        path: m.path.clone(),
                    },
                );
                if self.changed_submodules.contains(&m.path) {
                    TreeItem::new(id, format!("{}*", m.path))
                } else {
                    TreeItem::new(id, m.path.clone())
                }
            })
            .collect();
        let count = submodules.len();
        sections.push(section(
            SUBMODULES,
            "Submodules",
            count,
            submodules,
            open(SUBMODULES, false),
            filtering,
            &mut nodes,
        ));

        let items: Vec<TreeItem> = sections.into_iter().flatten().collect();
        let selected = self.shown.clone();
        self.nodes = Rc::new(nodes);
        self.tree.update(cx, |tree, cx| {
            tree.set_items(items, cx);
            if let Some(ix) = selected.and_then(|id| tree.index_of(&id)) {
                tree.set_selected_index(Some(ix), cx);
            }
        });
        cx.notify();
    }
}

/// A top-level section row. While filtering, an empty section is hidden.
fn section(
    id: &'static str,
    label: &'static str,
    count: usize,
    children: Vec<TreeItem>,
    expanded: bool,
    filtering: bool,
    nodes: &mut HashMap<SharedString, Node>,
) -> Option<TreeItem> {
    if filtering && count == 0 {
        return None;
    }
    nodes.insert(id.into(), Node::Section);
    Some(
        TreeItem::new(id, label)
            .children(children)
            .expanded(expanded),
    )
}

/// `a/b/c` → `["a", "a/b"]`: the folders a name sits in.
fn parent_dirs(name: &str) -> Vec<String> {
    let parts: Vec<&str> = name.split('/').collect();
    (1..parts.len()).map(|n| parts[..n].join("/")).collect()
}

/// Folds `feature/x`-style names into folder rows, folders first, each level
/// in the order given. Leaf ids are `<prefix><name>`, folder ids
/// `<prefix>dir:<path>`.
fn nest(
    prefix: &str,
    leaves: Vec<(String, Node)>,
    nodes: &mut HashMap<SharedString, Node>,
    open: &dyn Fn(&str) -> bool,
) -> Vec<TreeItem> {
    #[derive(Default)]
    struct Dir {
        dirs: BTreeMap<String, Dir>,
        leaves: Vec<(String, String, Node)>,
    }
    let mut top = Dir::default();
    for (name, node) in leaves {
        let mut dir = &mut top;
        let mut parts: Vec<&str> = name.split('/').collect();
        let label = parts.pop().unwrap_or_default().to_string();
        for part in parts {
            dir = dir.dirs.entry(part.to_string()).or_default();
        }
        dir.leaves.push((label, name.clone(), node));
    }
    fn build(
        prefix: &str,
        path: &str,
        dir: Dir,
        nodes: &mut HashMap<SharedString, Node>,
        open: &dyn Fn(&str) -> bool,
    ) -> Vec<TreeItem> {
        let mut items = Vec::new();
        for (name, sub) in dir.dirs {
            let sub_path = if path.is_empty() {
                name.clone()
            } else {
                format!("{path}/{name}")
            };
            let id: SharedString = format!("{prefix}dir:{sub_path}").into();
            nodes.insert(id.clone(), Node::Folder);
            let children = build(prefix, &sub_path, sub, nodes, open);
            items.push(
                TreeItem::new(id, name)
                    .children(children)
                    .expanded(open(&sub_path)),
            );
        }
        for (label, full, node) in dir.leaves {
            let id: SharedString = format!("{prefix}{full}").into();
            nodes.insert(id.clone(), node);
            items.push(TreeItem::new(id, label));
        }
        items
    }
    build(prefix, "", top, nodes, open)
}

/// A checkout asked for by a double-click, kept until the click comes.
#[derive(Clone)]
struct CheckoutRequest {
    remote: Option<String>,
    branch: String,
}

impl CheckoutRequest {
    fn into_event(self) -> RefsEvent {
        RefsEvent::Checkout {
            remote: self.remote,
            branch: self.branch,
        }
    }
}

/// The small "default" tag after the remote's default branch.
fn default_tag(theme: &Theme) -> Div {
    div()
        .flex_none()
        .px(upx(5.))
        .rounded(upx(4.))
        .border_1()
        .border_color(theme.border)
        .text_xs()
        .text_color(theme.muted_foreground)
        .child("default")
}

/// What a double-click on `node` checks out: a branch that is not the
/// checked-out one, or a remote branch.
fn checkout_event(node: &Node) -> Option<CheckoutRequest> {
    match node {
        Node::Branch {
            head: false, name, ..
        } => Some(CheckoutRequest {
            remote: None,
            branch: name.clone(),
        }),
        Node::RemoteBranch { remote, name, .. } => Some(CheckoutRequest {
            remote: Some(remote.clone()),
            branch: name.clone(),
        }),
        _ => None,
    }
}

impl Render for RefsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let focused = self.frame.contains_focused(window, cx);
        let header = tint_header(div(), focused, &theme).flex_none().p_2();
        let filter = crate::nav::filter_keys(header, &self.tree).child(
            Input::new(&self.filter).small().cleanable(true).prefix(
                Icon::empty()
                    .path("icons/search.svg")
                    .small()
                    .text_color(theme.muted_foreground),
            ),
        );
        let body = if let Some(err) = self.error.clone() {
            div()
                .p_2()
                .text_xs()
                .text_color(theme.danger)
                .child(err)
                .into_any_element()
        } else {
            let nodes = self.nodes.clone();
            let menu_nodes = self.nodes.clone();
            let panel = cx.entity().downgrade();
            let menu_panel = panel.clone();
            let repo = self.repo.clone();
            let head = self.head_branch();
            let remote = self.tag_remote.clone();
            let scope = self.scope.clone();
            tree(&self.tree, move |ix, entry, tree_selected, _window, cx| {
                let theme = cx.theme();
                let item = entry.item();
                let node = nodes.get(&item.id);
                let chevron = if entry.is_folder() {
                    let icon = if entry.is_expanded() {
                        "icons/chevron-down.svg"
                    } else {
                        "icons/chevron-right.svg"
                    };
                    Icon::empty()
                        .path(icon)
                        .xsmall()
                        .text_color(theme.muted_foreground)
                        .into_any_element()
                } else {
                    div().w(upx(12.)).into_any_element()
                };
                let icon = |path: &'static str, color: Hsla| {
                    Some(Icon::empty().path(path).small().text_color(color))
                };
                let (icon, bold) = match node {
                    Some(Node::Section) => (None, true),
                    Some(Node::Folder) => (icon("icons/folder.svg", theme.muted_foreground), false),
                    Some(Node::Branch { head: true, .. }) => {
                        (icon("icons/check.svg", theme.blue), true)
                    }
                    Some(Node::Branch { .. }) | Some(Node::RemoteBranch { .. }) => {
                        (icon("icons/git-branch.svg", theme.muted_foreground), false)
                    }
                    Some(Node::Remote { github: true, .. }) => {
                        (icon("icons/github.svg", theme.foreground), false)
                    }
                    Some(Node::Remote { .. }) => {
                        (icon("icons/cloud.svg", theme.muted_foreground), false)
                    }
                    Some(Node::Tag { .. }) => {
                        (icon("icons/tag.svg", theme.muted_foreground), false)
                    }
                    Some(Node::Stash { .. }) => {
                        (icon("icons/archive.svg", theme.muted_foreground), false)
                    }
                    Some(Node::Submodule { .. }) => {
                        (icon("icons/package.svg", theme.magenta), false)
                    }
                    None => (None, false),
                };
                // The checked-out branch is in the accent colour, as in the
                // header's branch badge and the HEAD label in the history.
                let is_head = matches!(node, Some(Node::Branch { head: true, .. }));
                let sync = match node {
                    Some(Node::Branch { ahead, behind, .. }) => {
                        crate::app::sync_counts(*ahead, *behind, theme)
                    }
                    _ => None,
                };
                let default = matches!(node, Some(Node::RemoteBranch { default: true, .. }))
                    .then(|| default_tag(theme));
                let indent = upx(6. + 14. * entry.depth() as f32);
                // Double-click checks out a branch, or opens a submodule. The
                // tree selects on the same click, which shows a branch's
                // commit first.
                let checkout = node.and_then(checkout_event);
                let submodule = match node {
                    Some(Node::Submodule { path }) => Some(path.clone()),
                    _ => None,
                };
                let panel = panel.clone();
                ListItem::new(ix)
                    .pl(indent)
                    .children(tree_selection(tree_selected, focused, indent, theme))
                    .on_click(move |event, _, cx| {
                        if event.click_count() != 2 {
                            return;
                        }
                        if let Some(request) = checkout.clone() {
                            let _ = panel.update(cx, |_, cx| cx.emit(request.into_event()));
                        } else if let Some(path) = submodule.clone() {
                            let _ =
                                panel.update(cx, |_, cx| cx.emit(RefsEvent::OpenSubmodule(path)));
                        }
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .gap_1p5()
                            .text_sm()
                            .child(chevron)
                            .children(icon)
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .when(bold, |el| el.font_weight(FontWeight::SEMIBOLD))
                                    .when(is_head, |el| el.text_color(theme.blue))
                                    .child(item.label.clone()),
                            )
                            .children(sync)
                            .children(default),
                    )
            })
            .context_menu(move |_ix, entry, menu, _window, cx| {
                let id = entry.item().id.clone();
                let Some(node) = menu_nodes.get(&id) else {
                    return menu;
                };
                let item = |label: String, event: Rc<dyn Fn() -> RefsEvent>| {
                    let panel = menu_panel.clone();
                    PopupMenuItem::new(label).on_click(move |_, _, cx| {
                        let event = event();
                        let _ = panel.update(cx, |_, cx| cx.emit(event));
                    })
                };
                // Show only this branch, or every branch when it is the one shown.
                let show_only = |this: Scope| {
                    let (label, to) = if this == scope {
                        ("Show all branches", Scope::All)
                    } else {
                        ("Show only this branch", this)
                    };
                    item(
                        label.into(),
                        Rc::new(move || RefsEvent::ShowOnly(to.clone())),
                    )
                };
                let merge_label = |name: &str| match &head {
                    Some(head) => format!("Merge {name} into {head}…"),
                    None => format!("Merge {name}…"),
                };
                // Copy name, for branches.
                let copy_name = |name: String| {
                    PopupMenuItem::new("Copy name").on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(name.clone()));
                    })
                };
                // An event made from one name, for the menu items below.
                let with = |name: &str, make: fn(String) -> RefsEvent| {
                    let name = name.to_string();
                    Rc::new(move || make(name.clone())) as Rc<dyn Fn() -> RefsEvent>
                };
                match node {
                    Node::Section if id.as_ref() == BRANCHES => menu.item(item(
                        "New branch…".into(),
                        with("HEAD", RefsEvent::NewBranch),
                    )),
                    Node::Section if id.as_ref() == REMOTES => {
                        let has_origin = menu_nodes.contains_key("remote:origin");
                        let name = if has_origin { "" } else { "origin" }.to_string();
                        menu.item(item(
                            "Add remote…".into(),
                            Rc::new(move || RefsEvent::AddRemote { name: name.clone() }),
                        ))
                    }
                    Node::Remote { name, url, .. } => {
                        let (n, u) = (name.clone(), url.clone().unwrap_or_default());
                        menu.item(item(
                            format!("Fetch {name}"),
                            with(name, RefsEvent::FetchRemote),
                        ))
                        .item(item(
                            "Clean up merged branches…".into(),
                            with(name, RefsEvent::CleanUpRemote),
                        ))
                        .separator()
                        .item(item(
                            format!("Edit {name}…"),
                            Rc::new(move || RefsEvent::EditRemote {
                                name: n.clone(),
                                url: u.clone(),
                            }),
                        ))
                        .item(item(
                            format!("Remove {name}…"),
                            with(name, RefsEvent::RemoveRemote),
                        ))
                    }
                    Node::Section if id.as_ref() == STASHES => menu.item(item(
                        "Stash changes…".into(),
                        Rc::new(|| RefsEvent::NewStash),
                    )),
                    Node::Stash {
                        target,
                        index,
                        message,
                    } => {
                        let (target, index, message) = (*target, *index, message.clone());
                        let name = format!("stash@{{{index}}}");
                        menu.item(item(
                            format!("Apply {name}"),
                            Rc::new(move || RefsEvent::ApplyStash {
                                index,
                                target,
                                pop: false,
                            }),
                        ))
                        .item(item(
                            format!("Pop {name}"),
                            Rc::new(move || RefsEvent::ApplyStash {
                                index,
                                target,
                                pop: true,
                            }),
                        ))
                        .item(item(
                            format!("New branch from {name}…"),
                            Rc::new(move || RefsEvent::StashBranch { index, target }),
                        ))
                        .separator()
                        .item(item(
                            format!("Drop {name}…"),
                            Rc::new(move || RefsEvent::DropStash {
                                index,
                                target,
                                message: message.clone(),
                            }),
                        ))
                    }
                    Node::Section if id.as_ref() == SUBMODULES => menu
                        .item(item(
                            "Add submodule…".into(),
                            Rc::new(|| RefsEvent::AddSubmodule),
                        ))
                        .separator()
                        .item(item(
                            "Update all submodules".into(),
                            Rc::new(|| RefsEvent::UpdateSubmodule(None)),
                        ))
                        .item(item(
                            "Sync all submodule URLs".into(),
                            Rc::new(|| RefsEvent::SyncSubmodule(None)),
                        )),
                    Node::Branch {
                        head: is_head,
                        name,
                        ..
                    } => {
                        let mut menu = menu;
                        if !*is_head {
                            menu = menu
                                .item(item(
                                    format!("Check out {name}…"),
                                    with(name, |branch| RefsEvent::Checkout {
                                        remote: None,
                                        branch,
                                    }),
                                ))
                                .item(item(merge_label(name), with(name, RefsEvent::Merge)))
                                .separator();
                        }
                        menu = menu.item(item(
                            format!("New branch from {name}…"),
                            with(name, RefsEvent::NewBranch),
                        ));
                        if !*is_head {
                            menu = menu.item(item(
                                format!("New worktree for {name}…"),
                                with(name, RefsEvent::NewWorktree),
                            ));
                        }
                        menu = menu.item(show_only(Scope::branch(name, false))).item(item(
                            format!("Rename {name}…"),
                            with(name, RefsEvent::RenameBranch),
                        ));
                        if let Some(remote) = &remote {
                            let (r, n) = (remote.clone(), name.clone());
                            menu = menu.item(item(
                                format!("Push {name} to {remote}"),
                                Rc::new(move || RefsEvent::PushBranch {
                                    remote: r.clone(),
                                    name: n.clone(),
                                }),
                            ));
                        }
                        menu = menu.separator().item(copy_name(name.clone()));
                        if !*is_head {
                            menu = menu.separator().item(item(
                                format!("Delete {name}…"),
                                with(name, RefsEvent::DeleteBranch),
                            ));
                        }
                        menu
                    }
                    Node::RemoteBranch { remote, name, .. } => {
                        let full = format!("{remote}/{name}");
                        let (r, a, b) = (remote.clone(), name.clone(), full.clone());
                        menu.item(item(
                            format!("Check out {full}…"),
                            Rc::new(move || RefsEvent::Checkout {
                                remote: Some(r.clone()),
                                branch: a.clone(),
                            }),
                        ))
                        .item(item(
                            merge_label(&full),
                            Rc::new(move || RefsEvent::Merge(b.clone())),
                        ))
                        .separator()
                        .item(item(
                            format!("New branch from {full}…"),
                            with(&full, RefsEvent::NewBranch),
                        ))
                        .item(item(
                            format!("New worktree for {full}…"),
                            with(name, RefsEvent::NewWorktree),
                        ))
                        .item(show_only(Scope::branch(&full, true)))
                        .separator()
                        .item(copy_name(full.clone()))
                        .separator()
                        .item(item(format!("Delete {full}…"), {
                            let (r, n) = (remote.clone(), name.clone());
                            Rc::new(move || RefsEvent::DeleteRemoteBranch {
                                remote: r.clone(),
                                name: n.clone(),
                            })
                        }))
                    }
                    Node::Tag { name, .. } => {
                        let (a, b, c) = (name.clone(), name.clone(), name.clone());
                        let menu = menu.item(item(
                            format!("Delete {name}…"),
                            Rc::new(move || RefsEvent::DeleteTag {
                                name: a.clone(),
                                on_remote: false,
                            }),
                        ));
                        match &remote {
                            Some(remote) => menu
                                .separator()
                                .item(item(
                                    format!("Push {name} to {remote}"),
                                    Rc::new(move || RefsEvent::PushTag(b.clone())),
                                ))
                                .item(item(
                                    format!("Delete {name} from {remote}…"),
                                    Rc::new(move || RefsEvent::DeleteTag {
                                        name: c.clone(),
                                        on_remote: true,
                                    }),
                                )),
                            None => menu,
                        }
                    }
                    Node::Submodule { path } => menu
                        .item(item(
                            format!("Open {path}"),
                            with(path, RefsEvent::OpenSubmodule),
                        ))
                        .item({
                            let folder = submodule::folder_of(&repo, path);
                            let show = !crate::prefs::submodule_shown(&folder, cx);
                            let label = if show {
                                "Show in the repo list"
                            } else {
                                "Hide from the repo list"
                            };
                            let path = path.clone();
                            item(
                                label.into(),
                                Rc::new(move || RefsEvent::ShowSubmodule(path.clone(), show)),
                            )
                        })
                        .item(item(
                            format!("Update {path}"),
                            with(path, |p| RefsEvent::UpdateSubmodule(Some(p))),
                        ))
                        .item(item(
                            "Sync URL".into(),
                            with(path, |p| RefsEvent::SyncSubmodule(Some(p))),
                        ))
                        .separator()
                        .item(item(
                            format!("Remove {path}…"),
                            with(path, RefsEvent::RemoveSubmodule),
                        )),
                    _ => menu,
                }
            })
            .into_any_element()
        };
        v_flex().size_full().bg(theme.sidebar).child(filter).child(
            crate::nav::tree_keys(
                div().flex_1().min_h_0(),
                &self.tree,
                Some(self.filter.focus_handle(cx)),
            )
            // Delete (Cmd+Backspace on macOS) asks to delete or remove the
            // selected ref, as its menu does. Ctrl+C (Cmd+C) copies a
            // branch's name, as Copy name does.
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let keys = &event.keystroke;
                let m = &keys.modifiers;
                if keys.key == "c" && (m.control || m.platform) && !m.alt && !m.shift {
                    let id = this.tree.read(cx).selected_item().map(|i| i.id.clone());
                    if let Some(name) = id.and_then(|id| this.nodes.get(&id)).and_then(copy_text) {
                        cx.stop_propagation();
                        cx.write_to_clipboard(ClipboardItem::new_string(name));
                    }
                    return;
                }
                if keys.key != "delete" && !(keys.key == "backspace" && keys.modifiers.platform) {
                    return;
                }
                let id = this.tree.read(cx).selected_item().map(|i| i.id.clone());
                if let Some(event) = id.and_then(|id| this.nodes.get(&id)).and_then(delete_event) {
                    cx.stop_propagation();
                    cx.emit(event);
                }
            }))
            .child(body),
        )
    }
}

/// What Ctrl+C copies on a row: the name its menu's Copy name copies.
fn copy_text(node: &Node) -> Option<String> {
    match node {
        Node::Branch { name, .. } => Some(name.clone()),
        Node::RemoteBranch { remote, name, .. } => Some(format!("{remote}/{name}")),
        _ => None,
    }
}

/// What Delete asks for on a row: the menu's delete or remove item.
fn delete_event(node: &Node) -> Option<RefsEvent> {
    Some(match node {
        Node::Branch {
            head: false, name, ..
        } => RefsEvent::DeleteBranch(name.clone()),
        Node::RemoteBranch { remote, name, .. } => RefsEvent::DeleteRemoteBranch {
            remote: remote.clone(),
            name: name.clone(),
        },
        Node::Remote { name, .. } => RefsEvent::RemoveRemote(name.clone()),
        Node::Tag { name, .. } => RefsEvent::DeleteTag {
            name: name.clone(),
            on_remote: false,
        },
        Node::Submodule { path } => RefsEvent::RemoveSubmodule(path.clone()),
        Node::Stash {
            target,
            index,
            message,
        } => RefsEvent::DropStash {
            index: *index,
            target: *target,
            message: message.clone(),
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::parent_dirs;

    #[test]
    fn parents_of_a_nested_name() {
        assert_eq!(parent_dirs("a/b/c"), ["a", "a/b"]);
        assert!(parent_dirs("main").is_empty());
    }
}

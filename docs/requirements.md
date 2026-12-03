# grit requirements

grit is a desktop git GUI in the style of [Fork](https://git-fork.com).

## The problem with Fork

Fork shows the repository manager and a repo's details on separate screens. To move between repos you go back to the manager, pick another repo, and lose the view you had. With many repos and worktrees this means jumping back and forth all day.

## Requirements

1. **Fast and responsive.** The UI never waits on git. Every git read runs off the UI thread, and long lists (commits, files) draw only the rows on screen.
2. **Both views on one screen.**
   - Left pane: the tracked repos, with each repo's worktrees under it.
   - Right pane: the details of the repo or worktree selected on the left.
   - Selecting another repo changes only the right pane. The left pane stays as it is.
3. **Adding repos by drag and drop.**
   - Dropping a repo adds that repo.
   - Dropping a linked worktree adds the repo that owns it.
   - Dropping any other folder scans it for repos and adds them as a group named after the folder. The group keeps the sub-folders the repos are in. Dropping the same folder again scans it again.

## Done in the first version

| Requirement | Where |
| --- | --- |
| Folder scan: stops at repos, skips `node_modules`, `target` and hidden folders, puts linked worktrees under their repo | `crates/grit-core/src/scan.rs` |
| Tracked repo list, saved to `%APPDATA%\grit\library.json` | `crates/grit-core/src/library.rs` |
| Worktrees from git, with branch and missing folders | `crates/grit-core/src/repo.rs` |
| Commit history of all branches in date order (never a parent before its child), streamed in chunks of 500 | `crates/grit-core/src/repo.rs` |
| Graph column as wide as the graph of the rows on screen; drag its edge in the header for a fixed width (saved with the panel sizes), double-click the edge to fit again | `crates/grit/src/repo_view.rs`, `crates/grit/src/graph_view.rs` |
| Commit graph beside the commit list: one coloured lane per line of history, merges drawn as rings, branch and merge lines curved. Lanes keep their column and reuse freed columns; lanes past 24 are cut off | `crates/grit-core/src/graph.rs`, `crates/grit/src/graph_view.rs` |
| Two resizable panes, tree on the left, commit list on the right. In the tree, as in Fork: folders are solid yellow folders, repos a book, linked worktrees a branch in the accent colour, submodules a purple package; the branch shows in the repo header, not the tree | `crates/grit/src/app.rs`, `crates/grit/src/repo_view.rs`, `crates/grit/assets/` |
| Drop folders on the window; paths on the command line are added the same way | `crates/grit/src/app.rs` |
| Remove from grit, from a row's menu or with Delete: a repo, an added folder, or a repo or folder inside one. Asks first, and says nothing on disk is deleted. What is removed from inside an added folder is remembered, so a rescan leaves it out; dropping it on the list again brings it back. Closes the repo view if it showed what was removed | `crates/grit-core/src/library.rs`, `crates/grit/src/app.rs` |
| A `*` after a repo or worktree with local changes. All are checked in the background at start, after adding or rescanning, and when the window comes back to the front; the open repo's mark follows its status | `crates/grit-core/src/status.rs`, `crates/grit/src/app.rs` |
| A `*` after a submodule with changes in the refs tree, from the repo's status | `crates/grit-core/src/status.rs`, `crates/grit/src/refs_panel.rs` |
| Submodules in the repo list, under the work folder that holds them (the main one or a linked worktree), with the ones inside them under those. Each opens like a repo; its header links back to the work folder that holds it. One that is not checked out is greyed out; right-click Initialize runs `git submodule update --init --recursive` on it and opens it. Read with the worktrees, off the UI thread | `crates/grit-core/src/submodule.rs`, `crates/grit/src/app.rs`, `crates/grit/src/repo_view.rs` |
| Double-click a submodule in the refs tree, or right-click Open, to open it in the repo list (initializing it first when it is not checked out) | `crates/grit/src/refs_panel.rs`, `crates/grit/src/repo_view.rs`, `crates/grit/src/app.rs` |
| Commit details under the commit list: message, author, parents, files changed against the first parent (renames as git finds them), and a unified diff of the selected file with 3 lines of context | `crates/grit-core/src/diff.rs`, `crates/grit/src/commit_panel.rs` |
| Up, Down, Page Up, Page Down, Home and End move through the commit list | `crates/grit/src/repo_view.rs` |
| Local changes tab: unstaged and staged files. Click shows the file's diff beside the lists, with a Stage file or Unstage file button; double-click or the row's Stage/Unstage button moves a file; Stage all and Unstage all | `crates/grit-core/src/status.rs`, `crates/grit/src/changes_panel.rs` |
| Commit and amend from the local changes tab (Ctrl+Enter commits). Writes go through the git CLI, so hooks and signing run as they do in a terminal. The history reloads after a commit | `crates/grit-core/src/status.rs`, `crates/grit/src/changes_panel.rs` |
| The selected repo's status is read again when the window comes back to the front. The header shows the branch | `crates/grit/src/app.rs`, `crates/grit/src/repo_view.rs` |
| App icon, embedded in the Windows executable | `crates/grit/resources/`, `crates/grit/build.rs` |
| Packages: Windows setup exe (Inno Setup, just me or all users) and macOS universal disk image, built by `cargo xtask dist` | `xtask/`, `platform/` |
| CI on Windows and macOS (format, clippy, tests); releases from `v*` tags with smoke tests | `.github/workflows/` |
| Updates from GitHub releases: checked at start, offered in the status bar, installed by a restart; `--update` on the command line | `crates/grit-core/src/update/`, `crates/grit/src/updater.rs` |
| Header buttons: Fetch (`git fetch --all`), Pull (`git pull`, as the user's config says), Rebase (`git pull --rebase --autostash`) and Push (asks first, naming the branch, its upstream and the commits to send; sets the upstream on a first push), with the commits to pull and push in badges on their buttons; the result or git's error shows under the header. Show in Explorer or Finder; open the remote's web page, greyed out when the remote has none | `crates/grit-core/src/remote.rs`, `crates/grit/src/repo_view.rs` |
| Repo view: refs on the left and two tabs beside them, as in Fork. Local changes shows the file lists and commit box with the picked file's diff beside them; Commits shows the history with the picked commit under it. Ctrl or Cmd with 1 and 2 switch tabs and give the tab's list the keys; clicking a ref shows Commits. A repo opens on Local changes when it has changes and on Commits when it has none (first from the window's check for changes, then from its own first status read), and then keeps its tab while grit runs | `crates/grit/src/repo_view.rs`, `crates/grit/src/app.rs` |
| Refs tree, as in Fork: a filter box, then Branches (the current one ticked, bold and in the accent colour), Remotes (GitHub icon for GitHub) with their branches, Tags, Stashes and Submodules. Names with `/` fold into folders. Clicking a branch, tag or stash selects its commit in the history, or shows it in the pane when it is not in the list. The filter matches every section, opens what it finds and hides empty sections | `crates/grit-core/src/refs.rs`, `crates/grit/src/refs_panel.rs` |
| Repo list: a filter box above the tree. It keeps repos and worktrees whose names match, and everything in a folder whose name matches, with all rows open. The open repo or worktree has a blue bar at its edge and a blue, bold name | `crates/grit/src/app.rs` |
| Up, Down, Page Up, Page Down, Home and End go to the list that has the focus, which is the one clicked last: the repo tree, the refs tree, the history, a commit's files, the local changes (unstaged then staged as one list) or a diff (scrolls). They work the same in every list: a page is one screen less a row, and nothing wraps around from one end to the other. A list that does not have the focus shows its selection faint. In the repo and refs filter boxes, Down or Enter goes to the tree under them (picking the first row when none is picked), and Up on the tree's top row goes back to the box | `crates/grit/src/nav.rs`, `crates/grit/src/repo_view.rs`, `crates/grit/src/commit_panel.rs`, `crates/grit/src/changes_panel.rs`, `crates/grit/src/diff_view.rs` |
| Branches from the refs tree: double-click a local or remote branch to check it out (a remote one gets a local branch that tracks it), after a confirmation; right-click a branch to check it out or merge it into the checked-out branch | `crates/grit-core/src/branch.rs`, `crates/grit/src/refs_panel.rs`, `crates/grit/src/repo_view.rs` |
| Remotes from the refs tree: right-click Remotes to add one (named origin when there is none), which fetches it; right-click a remote to fetch it, edit its name and URL (`git remote rename`, `set-url`), or remove it after asking. Delete on a selected branch, tag, remote or submodule asks to delete or remove it, as its menu does | `crates/grit-core/src/remote.rs`, `crates/grit/src/refs_panel.rs`, `crates/grit/src/repo_view.rs` |
| Tags: right-click a commit to tag it (lightweight, or annotated with a message); right-click a tag to delete it, push it, or delete it from the remote. Deleting and pushing ask first | `crates/grit-core/src/branch.rs`, `crates/grit/src/repo_view.rs` |
| Local changes: pick several files (Ctrl or Cmd click, Shift click, Ctrl+A) and stage, unstage or discard them together. Discarding asks first; it restores tracked files and deletes untracked ones (Delete key or the undo button) | `crates/grit-core/src/status.rs`, `crates/grit/src/changes_panel.rs` |
| Light and dark theme, following the system until one is picked with the palette button above the repo list; the list has no way back to following the system. Twenty bundled themes besides GPUI Kit's defaults: the most installed VS Code colour themes (GitHub, One Dark Pro, One Light, Dracula, Monokai, Ayu, Night Owl, Tokyo Night, Catppuccin, Nord, Gruvbox, Solarized), with colours copied from each theme's published VS Code theme file (its URL is in the theme's `_source`), and grit's own Neon. The list's keys start from the theme on screen and show each theme as they reach it; Enter or a click keeps it, Escape or a click outside goes back | `crates/grit/src/theme_picker.rs`, `crates/grit/resources/themes.json`, `crates/grit/src/zoom.rs`, `crates/grit/src/app.rs`, `crates/grit-core/src/settings.rs` |
| Branch actions from the refs tree: new branch from a branch, from HEAD (right-click Branches) or from a commit (right-click it), checked out unless unticked; rename; push to the default remote with upstream, asking first; delete, asking first and saying when commits not on HEAD or the upstream would be lost; delete a remote branch, asking first | `crates/grit-core/src/branch.rs`, `crates/grit/src/refs_panel.rs`, `crates/grit/src/repo_view.rs`, `crates/grit/src/form.rs` |
| Submodule actions from the refs tree: add (URL and folder; the folder defaults to the URL's last part), update or sync one or all, and remove one after asking (deinit, `git rm`, and its clone under `.git/modules`). The repo list reads the submodules again afterwards | `crates/grit-core/src/submodule.rs`, `crates/grit/src/refs_panel.rs`, `crates/grit/src/repo_view.rs`, `crates/grit/src/app.rs` |
| UI scale: Ctrl or Cmd with plus, minus and zero. Saved with the theme in `settings.json` next to the repo list | `crates/grit-core/src/settings.rs`, `crates/grit/src/zoom.rs` |
| Panel sizes: the repo list, refs, local changes, history height, a commit's files and the terminal keep the size they were dragged to, in `settings.json`, for every repo and the next start | `crates/grit-core/src/settings.rs`, `crates/grit/src/prefs.rs` |
| A button above the repo list scans every added folder again and reads every repo's worktrees again | `crates/grit-core/src/library.rs`, `crates/grit/src/app.rs` |
| The window title shows the version | `crates/grit/src/main.rs` |
| Terminal under the repo view, shown and hidden by a header button or Ctrl+`: the user's shell (PowerShell, or pwsh when installed, on Windows; the login shell elsewhere) in the work folder, on a pseudo-terminal. Colours, scrollback by the wheel, paste (Ctrl+Shift+V), typed text through the input method. Each work folder keeps its own shell while grit runs; Enter or the restart button starts it again after it exits | `crates/grit/src/terminal_view.rs` |
| Diff or Preview over a file's diff, in both tabs, for Markdown, HTML, images, documents (PDF, Office, design files, video, fonts) and binary files; each kind keeps the last pick in `settings.json`. Markdown and HTML show as a page (GPUI Kit's text view: no CSS or scripts), with pictures by relative path from the work folder. Images show the version before beside the one after, with dimensions and size. Other files show the system's thumbnail (Windows shell, macOS Quick Look), or the file type's icon when there is none. Versions are read with `git cat-file --filters`, so LFS files show their content. An Open button opens the file in its app, from a temp copy for an older version | `crates/grit-core/src/preview.rs`, `crates/grit/src/diff_view.rs` |
| Right-click a file in Local changes (Stage or Unstage, Discard) or in a commit's files: Show history, Open, Show in Explorer or Finder, Copy path | `crates/grit/src/file_menu.rs`, `crates/grit/src/changes_panel.rs`, `crates/grit/src/commit_panel.rs` |
| File history: Show history turns the Commits tab into the commits on HEAD that changed the file (`git log --follow`, so renames are followed), under a banner, without the graph. A row shows that commit with the file picked; older names show beside the summary. Escape or the banner's × goes back to every commit | `crates/grit-core/src/file_history.rs`, `crates/grit/src/repo_view.rs`, `crates/grit/src/commit_panel.rs` |

## Not done yet

- Graph: moving lanes left when a column frees up, and colours that follow a branch name rather than a lane.
- Side-by-side diff, word-level highlights, horizontal scroll for long diff lines.
- Diff against another parent of a merge commit.
- Staging or discarding single hunks and lines.
- Preview: marking the changed parts of a Markdown or HTML page, and a file's history across every branch rather than HEAD.
- Actions in the refs tree: apply or drop a stash.
- Terminal: selecting and copying text with the mouse, clickable links, more than one terminal per work folder.
- Refreshing when a repo changes on disk while the window stays in front.
- Code signing (Windows Authenticode, macOS Developer ID and notarization).
- A menu or setting to check for updates on request or turn the check off.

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
| Commit graph beside the commit list: one coloured lane per line of history, merges drawn as rings, branch and merge lines curved. Lanes keep their column and reuse freed columns; lanes past 24 are cut off | `crates/grit-core/src/graph.rs`, `crates/grit/src/graph_view.rs` |
| Two resizable panes, tree on the left, commit list on the right. In the tree, as in Fork: folders are solid yellow folders, repos a book, linked worktrees a branch in the accent colour, submodules a purple package; the branch shows in the repo header, not the tree | `crates/grit/src/app.rs`, `crates/grit/src/repo_view.rs`, `crates/grit/assets/` |
| Drop folders on the window; paths on the command line are added the same way | `crates/grit/src/app.rs` |
| Right-click a top-level row: Remove from grit | `crates/grit/src/app.rs` |
| A `*` after a repo or worktree with local changes. All are checked in the background at start, after adding or rescanning, and when the window comes back to the front; the open repo's mark follows its status | `crates/grit-core/src/status.rs`, `crates/grit/src/app.rs` |
| A `*` after a submodule with changes in the refs tree, from the repo's status | `crates/grit-core/src/status.rs`, `crates/grit/src/refs_panel.rs` |
| Submodules in the repo list, under the work folder that holds them (the main one or a linked worktree), with the ones inside them under those. Each opens like a repo; its header links back to the work folder that holds it. One that is not checked out is greyed out; right-click Initialize runs `git submodule update --init --recursive` on it and opens it. Read with the worktrees, off the UI thread | `crates/grit-core/src/submodule.rs`, `crates/grit/src/app.rs`, `crates/grit/src/repo_view.rs` |
| Double-click a submodule in the refs tree, or right-click Open, to open it in the repo list (initializing it first when it is not checked out) | `crates/grit/src/refs_panel.rs`, `crates/grit/src/repo_view.rs`, `crates/grit/src/app.rs` |
| Commit details under the commit list: message, author, parents, files changed against the first parent (renames as git finds them), and a unified diff of the selected file with 3 lines of context | `crates/grit-core/src/diff.rs`, `crates/grit/src/commit_panel.rs` |
| Up, Down, Page Up, Page Down, Home and End move through the commit list | `crates/grit/src/repo_view.rs` |
| Local changes column: unstaged and staged files. Click shows the file's diff under the history, with a Stage file or Unstage file button; double-click or the row's Stage/Unstage button moves a file; Stage all and Unstage all | `crates/grit-core/src/status.rs`, `crates/grit/src/changes_panel.rs` |
| Commit and amend from the local changes column (Ctrl+Enter commits). Writes go through the git CLI, so hooks and signing run as they do in a terminal. The history reloads after a commit | `crates/grit-core/src/status.rs`, `crates/grit/src/changes_panel.rs` |
| The selected repo's status is read again when the window comes back to the front. The header shows the branch | `crates/grit/src/app.rs`, `crates/grit/src/repo_view.rs` |
| App icon, embedded in the Windows executable | `crates/grit/resources/`, `crates/grit/build.rs` |
| Packages: Windows setup exe (Inno Setup, just me or all users) and macOS universal disk image, built by `cargo xtask dist` | `xtask/`, `platform/` |
| CI on Windows and macOS (format, clippy, tests); releases from `v*` tags with smoke tests | `.github/workflows/` |
| Updates from GitHub releases: checked at start, offered in the status bar, installed by a restart; `--update` on the command line | `crates/grit-core/src/update/`, `crates/grit/src/updater.rs` |
| Header buttons: Fetch (`git fetch --all`), Pull (`git pull`, as the user's config says), Rebase (`git pull --rebase --autostash`) and Push (sets the upstream on a first push), with the commits to pull and push in badges on their buttons; the result or git's error shows under the header. Show in Explorer or Finder; open the remote's web page, greyed out when the remote has none | `crates/grit-core/src/remote.rs`, `crates/grit/src/repo_view.rs` |
| Repo view in three resizable columns, all on screen at once: refs on the left, the history in the middle, the local changes on the right. The pane under the history shows the last thing clicked, a commit or a local file's diff | `crates/grit/src/repo_view.rs` |
| Refs tree, as in Fork: a filter box, then Branches (the current one ticked and bold), Remotes (GitHub icon for GitHub) with their branches, Tags, Stashes and Submodules. Names with `/` fold into folders. Clicking a branch, tag or stash selects its commit in the history, or shows it in the pane when it is not in the list. The filter matches every section, opens what it finds and hides empty sections | `crates/grit-core/src/refs.rs`, `crates/grit/src/refs_panel.rs` |
| Repo list: a filter box above the tree. It keeps repos and worktrees whose names match, and everything in a folder whose name matches, with all rows open. The open repo or worktree has a blue bar at its edge and a blue, bold name | `crates/grit/src/app.rs` |
| Up, Down, Page Up, Page Down, Home and End go to the list that has the focus, which is the one clicked last: the repo tree, the refs tree, the history, a commit's files, the local changes (unstaged then staged as one list) or a diff (scrolls). They work the same in every list: a page is one screen less a row, and nothing wraps around from one end to the other. A list that does not have the focus shows its selection faint | `crates/grit/src/nav.rs`, `crates/grit/src/repo_view.rs`, `crates/grit/src/commit_panel.rs`, `crates/grit/src/changes_panel.rs`, `crates/grit/src/diff_view.rs` |
| Branches from the refs tree: double-click a local or remote branch to check it out (a remote one gets a local branch that tracks it), after a confirmation; right-click a branch to check it out or merge it into the checked-out branch | `crates/grit-core/src/branch.rs`, `crates/grit/src/refs_panel.rs`, `crates/grit/src/repo_view.rs` |
| Tags: right-click a commit to tag it (lightweight, or annotated with a message); right-click a tag to delete it, push it, or delete it from the remote. Deleting asks first | `crates/grit-core/src/branch.rs`, `crates/grit/src/repo_view.rs` |
| Local changes: pick several files (Ctrl or Cmd click, Shift click, Ctrl+A) and stage, unstage or discard them together. Discarding asks first; it restores tracked files and deletes untracked ones (Delete key or the undo button) | `crates/grit-core/src/status.rs`, `crates/grit/src/changes_panel.rs` |
| Light and dark theme, following the system until picked with the palette button above the repo list. Eleven bundled themes besides GPUI Kit's defaults (Nord, Dracula, Gruvbox, Solarized, One, Tokyo Night, Catppuccin; light and dark). The last light and dark theme picked are saved, and Follow the system switches between them | `crates/grit/resources/themes.json`, `crates/grit/src/zoom.rs`, `crates/grit/src/app.rs`, `crates/grit-core/src/settings.rs` |
| Branch actions from the refs tree: new branch from a branch, from HEAD (right-click Branches) or from a commit (right-click it), checked out unless unticked; rename; push to the default remote with upstream; delete, asking first and saying when commits not on HEAD or the upstream would be lost; delete a remote branch, asking first | `crates/grit-core/src/branch.rs`, `crates/grit/src/refs_panel.rs`, `crates/grit/src/repo_view.rs`, `crates/grit/src/form.rs` |
| Submodule actions from the refs tree: add (URL and folder; the folder defaults to the URL's last part), update or sync one or all, and remove one after asking (deinit, `git rm`, and its clone under `.git/modules`). The repo list reads the submodules again afterwards | `crates/grit-core/src/submodule.rs`, `crates/grit/src/refs_panel.rs`, `crates/grit/src/repo_view.rs`, `crates/grit/src/app.rs` |
| UI scale: Ctrl or Cmd with plus, minus and zero. Saved with the theme in `settings.json` next to the repo list | `crates/grit-core/src/settings.rs`, `crates/grit/src/zoom.rs` |
| Panel sizes: the repo list, refs, local changes, history height, a commit's files and the terminal keep the size they were dragged to, in `settings.json`, for every repo and the next start | `crates/grit-core/src/settings.rs`, `crates/grit/src/prefs.rs` |
| A button above the repo list scans every added folder again and reads every repo's worktrees again | `crates/grit-core/src/library.rs`, `crates/grit/src/app.rs` |
| The window title shows the version | `crates/grit/src/main.rs` |
| Terminal under the repo view, shown and hidden by a header button or Ctrl+`: the user's shell (PowerShell, or pwsh when installed, on Windows; the login shell elsewhere) in the work folder, on a pseudo-terminal. Colours, scrollback by the wheel, paste (Ctrl+Shift+V), typed text through the input method. Each work folder keeps its own shell while grit runs; Enter or the restart button starts it again after it exits | `crates/grit/src/terminal_view.rs` |

## Not done yet

- Graph: moving lanes left when a column frees up, and colours that follow a branch name rather than a lane.
- Side-by-side diff, word-level highlights, horizontal scroll for long diff lines.
- Diff against another parent of a merge commit.
- Staging or discarding single hunks and lines.
- Actions in the refs tree: apply or drop a stash.
- Terminal: selecting and copying text with the mouse, clickable links, more than one terminal per work folder.
- Refreshing when a repo changes on disk while the window stays in front.
- Code signing (Windows Authenticode, macOS Developer ID and notarization).
- A menu or setting to check for updates on request or turn the check off.

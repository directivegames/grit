# twig requirements

twig is a desktop git GUI in the style of [Fork](https://git-fork.com).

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
| Folder scan: stops at repos, skips `node_modules`, `target` and hidden folders, puts linked worktrees under their repo | `crates/twig-core/src/scan.rs` |
| Tracked repo list, saved to `%APPDATA%\twig\library.json` | `crates/twig-core/src/library.rs` |
| Worktrees from git, with branch and missing folders | `crates/twig-core/src/repo.rs` |
| Commit history of all branches in date order (never a parent before its child), streamed in chunks of 500 | `crates/twig-core/src/repo.rs` |
| Commit graph beside the commit list: one coloured lane per line of history, merges drawn as rings, branch and merge lines curved. Lanes keep their column and reuse freed columns; lanes past 24 are cut off | `crates/twig-core/src/graph.rs`, `crates/twig/src/graph_view.rs` |
| Two resizable panes, tree on the left, commit list on the right. In the tree, as in Fork: folders are solid yellow folders, repos a book, linked worktrees a branch in the accent colour; the branch shows in the repo header, not the tree | `crates/twig/src/app.rs`, `crates/twig/src/repo_view.rs`, `crates/twig/assets/` |
| Drop folders on the window; paths on the command line are added the same way | `crates/twig/src/app.rs` |
| Right-click a top-level row: Remove from twig | `crates/twig/src/app.rs` |
| Commit details under the commit list: message, author, parents, files changed against the first parent (renames as git finds them), and a unified diff of the selected file with 3 lines of context | `crates/twig-core/src/diff.rs`, `crates/twig/src/commit_panel.rs` |
| Up, Down, Page Up, Page Down, Home and End move through the commit list | `crates/twig/src/repo_view.rs` |
| Changes tab: unstaged and staged files with their diffs. Click shows a diff; double-click or the row's Stage/Unstage button moves a file; Stage all and Unstage all | `crates/twig-core/src/status.rs`, `crates/twig/src/changes_panel.rs` |
| Commit and amend from the Changes tab (Ctrl+Enter commits). Writes go through the git CLI, so hooks and signing run as they do in a terminal. The history reloads after a commit | `crates/twig-core/src/status.rs`, `crates/twig/src/changes_panel.rs` |
| The selected repo's status is read again when the window comes back to the front. The header shows the branch | `crates/twig/src/app.rs`, `crates/twig/src/repo_view.rs` |
| App icon, embedded in the Windows executable | `crates/twig/resources/`, `crates/twig/build.rs` |
| Packages: Windows setup exe (Inno Setup, just me or all users) and macOS universal disk image, built by `cargo xtask dist` | `xtask/`, `platform/` |
| CI on Windows and macOS (format, clippy, tests); releases from `v*` tags with smoke tests | `.github/workflows/` |
| Updates from GitHub releases: checked at start, offered in the status bar, installed by a restart; `--update` on the command line | `crates/twig-core/src/update/`, `crates/twig/src/updater.rs` |
| Header buttons: Fetch (`git fetch --all`), Pull (`git pull`, as the user's config says), Rebase (`git pull --rebase --autostash`) and Push (sets the upstream on a first push), with the commits to pull and push in badges on their buttons; the result or git's error shows under the header. Show in Explorer or Finder; open the remote's web page, greyed out when the remote has none | `crates/twig-core/src/remote.rs`, `crates/twig/src/repo_view.rs` |

## Not done yet

- Graph: moving lanes left when a column frees up, and colours that follow a branch name rather than a lane.
- Side-by-side diff, word-level highlights, horizontal scroll for long diff lines.
- Diff against another parent of a merge commit.
- Staging or discarding single hunks and lines; discarding changes.
- Branches, remotes, tags and stashes per repo.
- Refreshing when a repo changes on disk while the window stays in front.
- Code signing (Windows Authenticode, macOS Developer ID and notarization).
- A menu or setting to check for updates on request or turn the check off.

# Changelog

Each release's notes come from its section here (`## <version> (<date>)`).
The release workflow fails if the section is missing.

## 0.3.0 (2026-12-03)

- More themes: Nord, Dracula, Gruvbox, Solarized, One, Tokyo Night and Catppuccin, in light and dark versions. Pick one with the palette button above the repo list. grit remembers the light and the dark theme you picked, and **Follow the system** switches between them.
- Branches: right-click a branch to make a new branch from it, rename it, push it or delete it. Right-click **Branches** or a commit to make a branch there. Deleting asks first, and warns when commits would be lost. Remote branches can be deleted too, after a confirmation.
- Submodules: right-click **Submodules** to add one, or to update or sync all of them. Right-click a submodule to update, sync or remove it. Removing asks first.

## 0.2.1 (2026-12-03)

- A `*` after a repo or worktree in the list on the left means it has local changes. A `*` after a submodule means it has changes.
- Page Up, Page Down, Home and End work in every list: repos, refs, commits, a commit's files, local changes and diffs. Page Up and Page Down move one screen.
- Up and Down stop at the first and last row of the repo list and the refs tree instead of wrapping around.

## 0.2.0 (2026-12-03)

- Double-click a branch, local or remote, to check it out, after a confirmation. A remote branch gets a local branch that tracks it.
- Right-click a branch to merge it into the checked-out branch.
- Tags: create one on a commit (right-click it), delete one, push one, or delete one from the remote.
- Pick several changed files (Ctrl or Cmd click, Shift click, Ctrl+A) and stage, unstage or discard them together. Discarding asks first.
- A dark theme, following the system until you pick one with the new button above the repo list.
- Ctrl or Cmd with plus, minus and zero scale the whole window. grit remembers the size and the theme.
- A button above the repo list scans the added folders again.
- The window title shows the version.
- Fixed: typing in the built-in terminal did nothing on Windows.

## 0.1.0 (2026-12-03)

The first release.

- Tracked repos and their worktrees on the left, the selected one on the right. Drop a repo, or a folder that is scanned for repos, to add it. A filter box finds a repo by name.
- Each repo in three columns: its branches, remotes, tags, stashes and submodules; the commit history of all branches with a commit graph, and the commit or file last clicked; the local changes and the commit box.
- Stage and unstage files, see their diffs, and commit or amend.
- Fetch, pull, rebase and push from the header, with the commits to pull and push on the buttons.
- A terminal under the repo (Ctrl+`), in the repo's folder.
- Arrow keys move through the list that was clicked last.
- `grit --update`, and a check on start, install a newer release from GitHub.

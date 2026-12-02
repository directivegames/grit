# Changelog

Each release's notes come from its section here (`## <version> (<date>)`).
The release workflow fails if the section is missing.

## 0.1.0 (2026-12-03)

The first release.

- Tracked repos and their worktrees on the left, the selected one on the right. Drop a repo, or a folder that is scanned for repos, to add it. A filter box finds a repo by name.
- Each repo in three columns: its branches, remotes, tags, stashes and submodules; the commit history of all branches with a commit graph, and the commit or file last clicked; the local changes and the commit box.
- Stage and unstage files, see their diffs, and commit or amend.
- Fetch, pull, rebase and push from the header, with the commits to pull and push on the buttons.
- A terminal under the repo (Ctrl+`), in the repo's folder.
- Arrow keys move through the list that was clicked last.
- `grit --update`, and a check on start, install a newer release from GitHub.

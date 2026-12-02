<img src="crates/grit/resources/grit.png" width="96" alt="grit icon">

# grit

A fast desktop git client for people who work in many repos and worktrees at once.

grit keeps all your repos, and each repo's worktrees, in a list on the left. The repo you pick opens on the right. Switching repos is one click, and the list stays where it was. It stays fast on large repos with Git LFS, submodules and worktrees.

grit runs on Windows and macOS.

## Install

Download the latest release from the [releases page](https://github.com/directivegames/grit/releases/latest):

- **Windows 10 or 11 (64-bit):** `grit-<version>-windows-x64-setup.exe`. The installer asks whether to install for you only (no administrator rights needed) or for all users.
- **macOS 11 or later:** `grit-<version>-macos-universal.dmg`. Open it and drag grit.app to Applications.

grit needs [git](https://git-scm.com) on your PATH. On macOS, the Xcode command line tools include it (`xcode-select --install`).

### First start

The builds are not code-signed yet, so your system warns the first time you open grit:

- **Windows:** SmartScreen says it protected your PC. Choose **More info**, then **Run anyway**.
- **macOS:** macOS says it cannot check the app. Try to open grit.app once, then go to **System Settings › Privacy & Security** and choose **Open Anyway**. Or run this in Terminal:

  ```sh
  xattr -dr com.apple.quarantine /Applications/grit.app
  ```

Only do this if you downloaded grit from the releases page above.

## Getting started

Drop folders on the grit window to add repos:

- **A repo:** adds that repo.
- **A worktree:** adds the repo it belongs to.
- **Any other folder:** grit looks inside it for repos and adds them as a group named after the folder, keeping the sub-folders they are in. Drop the same folder again to pick up repos added since.

You can also pass folders on the command line, and they are added the same way:

```powershell
grit D:\code
```

Type in the filter box above the list to find a repo or worktree by name. Right-click a top-level row and choose **Remove from grit** to stop tracking it. Nothing on disk is deleted.

## What you can do

**Browse history**

- See the commits of all branches, newest first, with a commit graph.
- Click a commit to see its message, author, parents, the files it changed, and the diff of each file.

**Branches, tags and more**

- The left column lists branches, remotes, tags, stashes and submodules. Names with `/` are folded into folders.
- Click a ref to jump to its commit. The filter box searches every section.

**Local changes and committing**

- See unstaged and staged files, and click a file to see its diff.
- Stage or unstage a file with a double-click or its button, or stage and unstage everything at once.
- Commit or amend. Your git hooks and commit signing run just as they do in a terminal.

**Working with remotes**

- **Fetch**, **Pull**, **Rebase** (pull with rebase) and **Push** buttons sit in the repo header. Each shows how many commits there are to pull or push.
- Push sets the upstream branch the first time you push.
- Other buttons open the repo's folder in Explorer or Finder, open the remote's web page, and show the terminal.

**Built-in terminal**

- Opens your own shell in the repo's folder, under the repo view.
- Each repo keeps its own shell while grit is running.

grit reads the repo again when you switch back to its window, so changes you made elsewhere show up.

## Keyboard shortcuts

| Keys | What it does |
| --- | --- |
| Up, Down, Page Up, Page Down, Home, End | Move through the list you clicked last: repos, refs, commits, a commit's files, or local changes. In a diff, they scroll. |
| Ctrl+Enter (⌘Enter on macOS) | Commit |
| Ctrl+` | Show or hide the terminal |
| Ctrl+Shift+V or Shift+Insert (⌘V on macOS) | Paste in the terminal |

## Updates

When grit starts, it checks for a newer release. If there is one, an **Update** button appears in the status bar at the bottom. Click it to download the update, then **Restart to update** to install it. Downloads are checked against the release's checksums before they are installed.

You can also update from the command line:

```powershell
grit --update
```

## Where grit keeps its data

grit remembers your repo list in one file:

- **Windows:** `%APPDATA%\grit\library.json`
- **macOS:** `~/Library/Application Support/grit/library.json`

grit changes a repo only when you stage, unstage, commit, fetch, pull or push, or run commands in its terminal.

## Not there yet

These are planned but not done:

- **Diffs:** side-by-side view, and diffs against other parents of a merge.
- **Staging:** single hunks or lines, and discarding changes.
- **Branches and stashes:** checking out, creating, renaming or deleting branches, and applying or dropping stashes.
- **Terminal:** selecting text with the mouse.
- **Refresh:** picking up changes made on disk while grit stays in front.
- **Signed builds.**

## Building from source

See [docs/development.md](docs/development.md).

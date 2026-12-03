<img src="crates/grit/resources/grit.png" width="96" alt="grit icon">

# grit

A fast desktop git client for people who work in many repos and worktrees at once.

grit keeps all your repos, and each repo's worktrees and submodules, in a list on the left. The repo you pick opens on the right. Switching repos is one click, and the list stays where it was. It stays fast on large repos with Git LFS, submodules and worktrees.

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

Submodules sit under the repo or worktree that holds them, and open like any repo. The header then names the repo that holds the submodule; click that name to go back to it. A submodule that is not checked out yet is greyed out: right-click it and choose **Initialize** to check it out, with any submodules inside it.

A `*` after a repo, worktree or submodule's name means it has local changes: files to stage or commit, or untracked files. grit checks every repo when it starts and when you come back to its window.

Type in the filter box above the list to find a repo or worktree by name. Right-click a top-level row and choose **Remove from grit** to stop tracking it. Nothing on disk is deleted.

The refresh button above the list scans the added folders again and picks up repos and worktrees created or removed since.

## What you can do

**Browse history**

- See the commits of all branches, newest first, with a commit graph.
- Click a commit to see its message, author, parents, the files it changed, and the diff of each file.

**Branches, tags and more**

- The left column lists branches, remotes, tags, stashes and submodules. Names with `/` are folded into folders. A `*` after a submodule means it has changes. Double-click a submodule, or right-click it and choose **Open**, to open it. One that is not checked out yet is initialized first.
- Click a ref to jump to its commit. The filter box searches every section.
- Double-click a branch to check it out. A remote branch gets a local branch of the same name that tracks it. grit asks before it switches.
- Right-click a branch to check it out, merge it into the branch you are on, make a new branch from it, rename it, push it to the remote or delete it. Right-click **Branches** to make a branch from the commit you are on, or a commit to make one there. A new branch is checked out unless you untick the box.
- Deleting a branch asks first, and says when its commits are on no other branch and would be lost. Deleting a remote branch asks first too.
- Right-click **Submodules** to add a submodule, check out all of them at the commits the repo records (**Update**), or copy their URLs from `.gitmodules` (**Sync**). Right-click one submodule to open, update, sync or remove it. Removing asks first, deletes the submodule's folder and its clone, and stages the removal for you to commit.
- Right-click a commit and choose **Create tag here** to tag it. Add a message for an annotated tag.
- Right-click a tag to delete it, push it to the remote, or delete it from the remote.

**Local changes and committing**

- See unstaged and staged files, and click a file to see its diff.
- Pick several files with Ctrl-click (⌘-click on macOS) or Shift-click, or all of them with Ctrl+A.
- Stage or unstage the picked files with a double-click, their button, Space or Enter, or stage and unstage everything at once.
- Discard the picked files' changes with the undo button or the Delete key. grit asks first: tracked files go back to their last version and untracked files are deleted, and this cannot be undone.
- Commit or amend. Your git hooks and commit signing run just as they do in a terminal.

**Working with remotes**

- **Fetch**, **Pull**, **Rebase** (pull with rebase) and **Push** buttons sit in the repo header. Each shows how many commits there are to pull or push.
- Push sets the upstream branch the first time you push.
- Other buttons open the repo's folder in Explorer or Finder, open the remote's web page, and show the terminal.

**Built-in terminal**

- Opens your own shell in the repo's folder, under the repo view.
- Each repo keeps its own shell while grit is running.

grit reads the repo again when you switch back to its window, so changes you made elsewhere show up.

**Look and size**

- grit follows the system's light or dark mode. The palette button above the repo list picks a theme for good: the default light or dark one, or Nord, Dracula, Gruvbox, Solarized, One, Tokyo Night or Catppuccin. **Follow the system** goes back to switching between the light and dark themes you picked last.
- Ctrl and plus or minus (⌘ on macOS) make everything bigger or smaller; Ctrl+0 goes back to normal. grit remembers the size.
- Drag the lines between panels to resize them. grit remembers the sizes, for every repo.

## Keyboard shortcuts

| Keys | What it does |
| --- | --- |
| Up, Down, Page Up, Page Down, Home, End | Move through the list you clicked last: repos, refs, commits, a commit's files, or local changes. Page Up and Page Down move one screen, and the selection stops at the first and last row. In a diff, they scroll. |
| Ctrl-click, Shift-click, Ctrl+A | Pick several changed files |
| Space or Enter | Stage or unstage the picked files |
| Delete | Discard the picked files' changes (asks first) |
| Ctrl+Enter (⌘Enter on macOS) | Commit |
| Ctrl and + or − (⌘ on macOS), Ctrl+0 | Bigger, smaller or normal size |
| Ctrl+` | Show or hide the terminal |
| Ctrl+Shift+V or Shift+Insert (⌘V on macOS) | Paste in the terminal |

## Updates

When grit starts, it checks for a newer release. If there is one, an **Update** button appears in the status bar at the bottom. Click it to download the update, then **Restart to update** to install it. Downloads are checked against the release's checksums before they are installed.

You can also update from the command line:

```powershell
grit --update
```

## Where grit keeps its data

grit remembers your repo list in `library.json`, and your theme, size and panel sizes in `settings.json`, both in one folder:

- **Windows:** `%APPDATA%\grit\`
- **macOS:** `~/Library/Application Support/grit/`

grit changes a repo only when you ask it to: staging, discarding, committing, checking out, merging, tagging, making, renaming or deleting branches, adding, updating or removing submodules, fetching, pulling and pushing, or commands you run in its terminal.

## Not there yet

These are planned but not done:

- **Diffs:** side-by-side view, and diffs against other parents of a merge.
- **Staging:** single hunks or lines.
- **Stashes:** applying or dropping them.
- **Terminal:** selecting text with the mouse.
- **Refresh:** picking up changes made on disk while grit stays in front.
- **Signed builds.**

## Building from source

See [docs/development.md](docs/development.md).

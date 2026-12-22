<img src="crates/grit/resources/grit.png" width="96" alt="Grit icon">

# Grit

A fast desktop git client for people who work in many repos and worktrees at once. All your repos, worktrees and submodules sit in one list on the left; the one you pick opens on the right. Runs on Windows and macOS.

![Grit showing a repo's commit graph, with the repo list on the left and a commit's diff below](docs/images/history.png)

## Highlights

- **Every repo in one window.** Repos, worktrees and submodules sit in one list, each marked when it has local changes or commits to pull and push. Grit fetches them all in the background, so the counts stay current.
- **Fast on big repos.** git work runs off the UI thread, the history streams in as it is read, and long lists draw only the rows on screen.
- **Stage what you mean.** Stage, unstage or discard whole files, single hunks, or the lines you click.
- **CI at a glance.** Each repo in the list shows whether GitHub's checks on its branch passed, failed or are still running, using the GitHub sign-in you already have.
- **Clean up merged branches.** One dialog lists a remote's branches and your local branches that are already merged, with when and by which commit, and deletes the ones you tick.
- **See the page, not just the diff.** Markdown and HTML changes show as the page they make, and images show before and after.
- **Your git, unchanged.** Commits, pushes and pulls run the git CLI, so hooks, signing, LFS, line endings and credential helpers work as they do in a terminal.
- **Keyboard first.** Every common action has a shortcut, and Ctrl+/ lists them.
- **Make it yours.** 20 themes and skins with background pictures, glowing frames and live text.

## Install

Download from the [releases page](https://github.com/directivegames/grit/releases/latest):

- **Windows 10 or 11:** `grit-<version>-windows-x64-setup.exe`
- **macOS 11 or later, on Apple silicon** (Intel Macs are not supported): `grit-<version>-macos-arm64.dmg`

Grit needs [git](https://git-scm.com) on your PATH.

The Mac app is signed by Directive Games and notarized by Apple. The Windows build is not signed yet, so its first start shows a warning: choose **More info**, then **Run anyway**. Only do this for Grit from the releases page.

## Getting started

Drop a repo on the window to add it, or drop any folder to add every repo inside it. You can also pass folders on the command line: `grit D:\code`.

A `*` after a name means the repo has local changes. `2↓ 1↑` at the end of the row means its branch has 2 commits to pull and 1 to push. The list keeps itself up to date: when you come back to Grit, and every minute while it is in front, it scans the folders again, so repos and worktrees you add or delete elsewhere show up or go on their own. The refresh button above the list does the same at once and drops repos that no longer exist. To take a repo or folder off the list, right-click it and choose **Remove from Grit**, or press Delete. Nothing on disk is deleted. The same menu has **Show in Explorer** (Finder on macOS), **Copy name** (Ctrl+C does the same), and **Pin**, which puts the repo or folder on the **Pinned** tab. Grit opens the repo you had open last when it starts, with the window and panels where you left them. The title bar at the top shows the folder that is open.

## What you can do

### Many repos at once

- **Repo list:** every repo, worktree and submodule in one tree, with `*` for local changes and `2↓ 1↑` for commits to pull and push. Pin the ones you use most to the **Pinned** tab. Ctrl+P jumps to a repo by name, and Ctrl+Tab goes back to the one before.
- **CI status:** a tick, a cross or a dot after a repo's name says whether the checks on its branch passed, failed or are still running on GitHub. It is the commit you last fetched from the branch's upstream, so commits you have not pushed don't count. The CI button in the header lists the checks: failed and running jobs first, then passed jobs folded under their workflow, then skipped and cancelled jobs. A cancelled job, such as one a newer push replaced, is not a failure. Each shows how long it took. Click a workflow or a job to open its page in your browser. The keys work too: Up and Down move, Enter opens, Right and Left open and fold a workflow, and Esc closes the list. Grit reads every repo's status every 5 minutes, and the open repo's every 20 seconds while its checks run or just after you push. It uses the GitHub sign-in you already have: `gh auth login`, or the one git keeps for HTTPS (Git Credential Manager, the macOS keychain). It never asks for one, and with none, nothing shows. GitHub and GitHub Enterprise only.
- **Worktrees:** right-click a repo or worktree for **New worktree…**, or a branch in the left column for **New worktree for…**. Right-click a worktree to lock, unlock or remove it; removing deletes its folder but keeps the branch. **Prune worktrees** forgets ones whose folder is gone.
- **Submodules:** open them like any repo, as you do worktrees; add, update, sync or remove them. A submodule joins the repo list when you double-click it in the refs tree, and stays until you hide it: hover its row and click the eye, or right-click it. The repo filter finds every submodule.

### History

- **History:** every branch's commits with a graph. Click a commit to see its files and diffs.
- **One branch:** the picker at the left of the search box over the commits shows every branch, the current branch, or one branch you pick (type to find it). Or right-click a branch in the refs tree for Show only this branch. Grit remembers it for each repo.
- **Search:** the box over the commits finds them by message, author, email or hash, and the list shows only those. Turn on **Changes** to find the commits that add or remove a piece of text instead (`git log -S`), which takes longer on a big repo. Enter or Down goes to the results, Esc goes back to every commit.
- **Commit actions:** right-click a commit to cherry-pick or revert it, reset the current branch to it (Soft, Mixed or Hard), check it out, or copy its hash or message.
- **Copy commits:** pick several commits with Ctrl-click or Shift-click (Shift+Up and Shift+Down work too), then press Ctrl+C to copy each one's full hash and whole message, with a line of dashes between commits. Right-click them to copy only the hashes.
- **File and folder history:** right-click a file and choose **Show history** to list the commits that changed it, across renames. On a folder in the Files tab, it lists the commits that changed any file in it. Right-click a commit there for the same menu as in the commit list, and Ctrl-click or Shift-click to pick several. Esc goes back.

![The history of one file across a rename, with a commit's version of the file as a page below](docs/images/file-history.png)

### Local changes

- **Local changes:** stage, unstage, discard and commit. Drag the line between the Unstaged and Staged lists to give one more room; Grit remembers the split. Each file shows its whole path. Pick several files with Ctrl-click, Shift-click, Shift+Up and Shift+Down, or Ctrl+A, and act on them together. Ctrl+C, or Copy path in the right-click menu, copies the full paths of the picked files, one per line. Ctrl+D, or Open in diff tool, compares the file in your own diff tool (also in a commit's files): the one you set with `git config diff.tool`, or else one git finds on your computer, such as FileMerge on macOS. A line under the header says the tool is opening while it starts. Your hooks and signing run as they do in a terminal. The list updates by itself within a second when you save, add or delete a file in another app; files git ignores, such as a build's output, don't cause a refresh.
- **Hunks and lines:** stage, unstage or discard one hunk of a file with the buttons on its header in the diff. Or click changed lines to pick them (Shift-click for a range, Ctrl-click for one more) and use the buttons over the diff. Esc drops the picks.
- **Stashes:** Stash all (the left arrow over the Unstaged list, beside Stage all with its down arrow) stashes your local changes, with a message and, if you like, untracked files. To stash only some files, pick them in Local changes, right-click and choose Stash; the other changes stay. Right-click a stash to apply, pop, drop it or make a branch from it. Click a stash to see its changes.
- **Conflicts:** when a merge, rebase, cherry-pick or revert stops on conflicts, a banner over Local changes says so, with Continue and Abort. Right-click a conflicted file to use your version or theirs, open it in your merge tool, or mark it as resolved. In a rebase, "mine" is your own commit being rebased, which git itself calls "theirs".
- **Preview:** switch a Markdown or HTML file's diff to the page it makes, and see images before and after. Other files, such as PDFs, show the system's thumbnail.

![The Local changes tab, with unstaged and staged files, a file's diff, and the commit box](docs/images/local.png)

![A changed Markdown file shown as a page with the Preview switch, picture included](docs/images/preview.png)

### Branches and remotes

- **Branches and tags:** check out, merge, create, rename, push and delete from the left column. Right-click a branch for **Copy name**, or pick it and press Ctrl+C. Double-click a branch to check it out; if another worktree already has it checked out, that worktree opens instead. Click a branch to see its commits; clicking the checked-out branch keeps Local changes in view while there are any. When you check out a branch or come back to a repo, Grit shows Local changes if there are any, else Commits.
- **Remotes:** Fetch, Pull, Rebase and Push in the header. Grit also fetches every repo in the list by itself: pinned repos every 5 minutes, the others every 30. It never asks for a password then; a remote that needs one waits for your own Fetch. Right-click **Remotes** to add one, or a remote to edit or remove it. Each remote's default branch has a `default` tag. A clone knows it; for a remote you added yourself, run `git remote set-head <remote> --auto` once.
- **Clean up merged branches:** the Clean up button in the header, or right-click a remote, lists the remote's branches that are already merged, with when each was merged and the commit that did it. It lists your local branches that are merged and not on the remote too, tagged local only, such as ones whose remote branch was deleted when its pull request was merged. Pick the remote to delete from and the branch to compare against; it starts on your fork's `upstream` default branch if you have one, else the remote's own. Every branch starts ticked; untick the ones to keep (Up and Down move in the list, Enter or Space ticks and unticks), and tick the box under the list to delete your local copies too. The dialog stays open until git is done, and shows git's message if it fails. Branches checked out in a worktree are never listed. Drag the dialog's bottom-right corner to make it bigger; Grit remembers the size. Branches merged with squash or rebase are not found.

![The Clean up dialog listing ten merged branches on origin, each ticked, with when it was merged and the merge commit](docs/images/cleanup.png)

![The menu for a branch in the refs tree](docs/images/branches.png)

### Files, stats and terminal

- **Files:** the third tab shows every file and folder in the work folder, as on disk. Click a file to see its text, or switch to Preview. The search box over the tree (Ctrl+F) finds files by name anywhere in the folder; Esc goes back to the tree, opened at the file you picked. Files git ignores are dimmed, and changed files show their status letter. Right-click a file for Show history, Open, Show in Explorer and Copy path, or a folder for Show history, Show in Explorer and Copy path.
- **Stats:** the fourth tab charts the running total of commits on the checked-out branch, with the AI-assisted ones beside them, then the commits made each week, and lists the authors by commits. A range shorter than 8 weeks, such as a new repo's, shows days instead of weeks. AI-assisted means a `Co-authored-by`, `Made-with` or `Model` line naming an AI tool or model (Claude, Copilot, Cursor, Gemini, Grok, GPT and others), a line such as `Claude-Session:` whose name is an AI tool, a summary in the form `type(scope): text` such as `fix(editor): keep the toolbar`, a "Generated with Claude Code" line, or an aider or AI bot author. Pick 3 months, 6 months, 1 year or All; hover a chart for a week's or day's numbers. Authors are merged through `.mailmap`. Commits by the GitHub Actions bot are left out.
- **Terminal:** your own shell in the repo's folder, under the repo view.

![The Files tab with the work folder as a tree, changed files marked, and a file's text beside it; the remote's default branch has a default tag in the refs](docs/images/files.png)

### Make it yours

- **Themes:** the palette button picks one of 20 themes, including GitHub, One Dark Pro, Dracula, Tokyo Night, Catppuccin and Neon.
- **Skins:** a skin adds a background picture, glowing frames, stickers and live text such as the branch name. Put a skin's folder in `skins` next to Grit's repo list and pick it under Skins in the theme list. To make one, see [docs/skins.md](docs/skins.md). Right-click a skin in the list to open its folder.

![The theme list open over Grit](docs/images/themes.png)

Grit asks before anything that is hard to undo, including pushes.

## Keyboard shortcuts

The panel that has the keys has a tinted header, and its selected row is blue; selected rows elsewhere are grey. On macOS, use ⌘ for Ctrl, except Ctrl+Tab and Ctrl+`. Ctrl+/ shows this list in Grit, and a button with a shortcut shows it in its tooltip.

| Keys | What it does |
| --- | --- |
| Ctrl+Shift+F, L, R, P | Fetch, Pull, Rebase, Push (Push asks first) |
| Ctrl+P | Go to a repo: type part of its name, Enter opens the first match |
| Ctrl+F | Search the commits when the commit list or a commit has the focus; else filter the refs, or the repo list when it has the focus |
| Ctrl+Left, Ctrl+Right | The panel to the left or right: the repo list, the refs, then Local changes, Commits or Files. In a text box they move by word |
| Ctrl+Tab | Back to the repo you had open before |
| Ctrl+1 to Ctrl+4 | Repos or Pinned tab when the repo list has the focus; Local changes, Commits, Files or Stats tab otherwise (Ctrl+3 and Ctrl+4 are always the repo's) |
| Tab, Shift+Tab | The next or previous tab of the repo, going round at the ends. Text boxes and the terminal keep Tab |
| Arrows, Page Up/Down, Home, End | Move through the list you clicked last |
| Up, Down, Enter, Esc in a right-click menu | Move through the menu, run the item, close it. Right opens a submenu and Left closes it |
| Shift+Up, Shift+Down | Make the picked range of files or commits longer or shorter |
| Enter | Stage or unstage the picked files |
| Delete | Discard the picked files, or remove the picked repo, branch, tag, remote or stash (asks first) |
| Ctrl+Enter | Commit |
| Ctrl+C | Copy the picked commits' hashes and messages in the commit list, the picked files' paths in Local changes, or the name of the picked repo, worktree or branch in the repo list or refs |
| Ctrl+D | Compare the file in your diff tool, in Local changes or a commit's files |
| Ctrl+Shift+B | Show every branch in the commit list, or only the current one |
| F5 | Read the repo again |
| Ctrl+Shift+T | Themes |
| Ctrl+Shift+E | Show the repo in Explorer (Finder on macOS) |
| Ctrl+Shift+G | Open the repo on its remote's website |
| Ctrl and + / − / 0 | Bigger, smaller, normal size |
| Ctrl+` | Show or hide the terminal |
| Ctrl+/ | The list of shortcuts |

In the terminal, Ctrl+Left, Ctrl+Right, Ctrl+P, Ctrl+F, Ctrl+Tab and F5 go to the shell.

## Updates

Grit checks for a new release when it starts and every 5 minutes after, and shows an **Update** button when there is one. Or run `grit --update`.

## Data

Your repo list and settings live in `%APPDATA%\grit\` on Windows and `~/Library/Application Support/grit/` on macOS. The GitHub token Grit uses for CI status stays in memory and is never saved. Grit changes a repo only when you ask it to.

## Not there yet

Side-by-side diffs, picking lines of new, deleted or renamed files, and signed builds.

The theme colours are copied from each theme's VS Code theme file; thanks to their authors.

## Building from source

See [docs/development.md](docs/development.md).

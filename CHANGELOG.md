# Changelog

Each release's notes come from its section here (`## <version> (<date>)`).
The release workflow fails if the section is missing.

## 0.8.8 (2026-12-22)

- With many repos in the list, Grit no longer starts dozens of git processes at the same time, such as when you switch back to its window. At most 8 run at once, and at most 4 of those are for what Grit does by itself; what you ask for goes first.

## 0.8.7 (2026-12-22)

- In Local changes, drag the line between the Unstaged and Staged lists to give one more room. Grit remembers the split, and both lists grow and shrink with the window.

## 0.8.6 (2026-12-13)

- The window's place and size are kept the same way as in the other DG apps, also when Grit quits right after the window moved. Yours is carried over.

## 0.8.5 (2026-12-13)

- Programs on PATH through a link, such as the ones WinGet installs (fnm and others), run again in the terminal on Windows. After an update, Grit's terminals could not start them and showed "untrusted mount point".
- Enter and Tab work in the terminal on macOS.
- Git finds git-lfs and other Homebrew tools when Grit is opened from the Finder.

## 0.8.4 (2026-12-13)

- Ctrl (Cmd) with plus, minus and zero sizes the UI the same way as in the other DG apps. When it is not 100%, the status bar shows the size; click it to put it back. Your size is carried over.

## 0.8.3 (2026-12-12)

- **Clean up** also lists your local branches that are merged and not on the remote, tagged local only, such as ones whose remote branch was deleted when its pull request was merged. Ticked ones are deleted here.
- Removing the worktree that is open switches to its repo first, so Grit no longer reads the folder while git deletes it.
- When the selected branch, tag or stash is deleted, the selection moves to the next one, or the one above.

## 0.8.2 (2026-12-12)

- The status bar is laid out as in periscope, model-viewer and winnow: the version and the update offer at the left, then what Grit is doing, and the theme button at the right, moved there from above the repo list. Ctrl+Shift+T still opens the theme list.
- The Stats tab leaves out commits by the GitHub Actions bot, such as version bumps from a release workflow.

## 0.8.1 (2026-12-12)

- The status bar always shows Grit's version, with a **Check for updates** button; on macOS the Grit menu has **Check for Updates…** and **Quit Grit** (⌘Q). A check you ask for says what it found.
- Grit looks for a new version every 6 hours instead of every 5 minutes.
- A failed update can be tried again, and the offer has a **What's new** link to the release notes.
- The update offer, the colour themes and the theme list look and read the same as in periscope and winnow.
- Without a dark theme picked, the dark theme is GitHub Dark.
- The theme list starts with **Match the system**, to go back to following the system's light or dark after picking a theme.
- The theme is kept in `theme.json` next to `settings.json`, where periscope and winnow keep theirs; the one picked before is carried over.

## 0.8.0 (2026-12-11)

- The Mac app is signed by Directive Games and notarized by Apple, so it opens without a warning.
- The macOS version is for Apple silicon only: Intel Macs are no longer supported. The disk image is now `grit-VERSION-macos-arm64.dmg`, and Macs with Apple silicon update to it as before.
- On macOS, Update now only downloads the new version; Restart to update installs it, as on Windows. The download is checked again just before it is installed.
- Only builds made by `cargo xtask dist` look for updates; a local `--release` build no longer does.
- Updates and packaging come from dg-app-kit, shared with periscope and model-viewer.

## 0.7.19 (2026-12-11)

- Ctrl+C (Cmd+C on macOS) copies the name of the picked repo or worktree in the repo list, or of the picked branch in the refs, as Copy name does.

## 0.7.18 (2026-12-11)

- A new app icon: a dark G on lime green, so Grit no longer looks like other orange icons in the taskbar.
- The window title is just Grit, without the version number. `grit --version` still prints it.

## 0.7.17 (2026-12-10)

- A cancelled CI check, such as one a newer push replaced, no longer counts as a failure. The repo shows a tick or a dot if nothing else failed, and the CI list folds cancelled jobs with the skipped ones.

## 0.7.16 (2026-12-09)

- The app shows its name as Grit: in the window title, menus, the update banner, the Start menu, Add or Remove Programs, Task Manager and the macOS menu bar. File and folder names stay `grit`.

## 0.7.15 (2026-12-07)

- A line with a spinner under the header says the diff tool is opening while it starts.
- The Pinned list is sorted by name, folders first, as the Repos tab is, instead of in the order things were pinned.

## 0.7.14 (2026-12-07)

- Press Ctrl+D (Cmd+D on macOS), or right-click a file and choose Open in diff tool, to compare it in your own diff tool. This works in Local changes and in a commit's files. grit uses the tool set in git (`diff.tool`), or else one it finds on your computer, such as p4merge, WinMerge, Beyond Compare, VS Code or FileMerge.

## 0.7.13 (2026-12-07)

- The Repos and Pinned lists keep themselves up to date. Repos and worktrees you add or delete outside grit show up or go when you come back to grit, and every minute while it is in front. If the worktree you have open is deleted, its repo opens instead.

## 0.7.12 (2026-12-07)

- Copy the paths of several files in Local changes: pick them and choose Copy N paths in the right-click menu, or press Ctrl+C (Cmd+C on macOS).
- Right-click a repo or worktree for Copy name, and a branch for Copy name.
- Up, Down and Enter move through the right-click menus in the repo list and the refs, instead of moving the list behind the menu.

## 0.7.11 (2026-12-06)

- grit has a new orange app icon with a git branch.

## 0.7.10 (2026-12-06)

- Right-click a folder in the Files tab and choose Show history to see the commits that changed any file in it.
- In a file's or folder's history, right-click a commit for the same menu as in the commit list: create a branch or tag, check out, revert, reset and copy. Ctrl-click and Shift-click pick several commits, and Ctrl+C copies them.
- The Website tab is gone. The globe button and Ctrl+Shift+G still open the repo's page, and CI checks open in your own browser. Stats is now Ctrl+4.

## 0.7.9 (2026-12-05)

- The Website tab's address is a text box: select it to copy the page's address, or type an address and press Enter to go there.

## 0.7.8 (2026-12-05)

- The Stats tab has a Commits per week chart under the total: each bar is a week's commits, with the AI-assisted ones at the bottom. Hover a bar for its numbers.
- A range shorter than 8 weeks, such as a new repo's, shows days instead of weeks, so a repo a few days old now has a graph.

## 0.7.7 (2026-12-05)

- A Stats tab (Ctrl+5) charts the running total of commits on the checked-out branch, with the AI-assisted ones in the same chart, and lists the authors by commits with their AI-assisted share. Pick 3 months, 6 months, 1 year or All, and hover the chart for a week's numbers. Authors are merged through `.mailmap`.
- A commit counts as AI-assisted when a `Co-authored-by`, `Made-with` or `Model` line names an AI tool or model (Claude, Copilot, Cursor, Gemini, Grok, GPT and others), a line such as `Claude-Session:` is named after one, it says "Generated with Claude Code", aider made it, or an AI bot wrote it. A summary in the form `type(scope): text`, such as `fix(editor): keep the toolbar`, counts too.
- Tab and Shift+Tab go to the next or previous tab of the repo. Text boxes and the terminal keep Tab.
- The Website tab's page takes the keys only when you click it.

## 0.7.6 (2026-12-05)

- CI status: each repo in the list shows whether GitHub's checks on its branch passed (a tick), failed (a cross) or are still running (a dot). It is the commit you last fetched from the branch's upstream. grit uses the GitHub sign-in you already have, from `gh auth login` or the one git keeps for HTTPS, and never asks for one; the token is not saved. GitHub and GitHub Enterprise only.
- The CI button in the repo header lists the checks: failed and running jobs first, then passed jobs folded under their workflow, then skipped jobs. Each job shows how long it ran, and each workflow how long it took. Click a job, or press Enter on it, to see its log in the Website tab. Up, Down, Enter, Right, Left and Esc work in the list.
- grit reads every repo's CI status every 5 minutes, and the open repo's every 20 seconds while its checks run or just after you push.
- Commits to pull and push now show the number first, as `2↓ 1↑`, with the number in the main text colour.

## 0.7.5 (2026-12-05)

- A Website tab (Ctrl+4) shows the repo's page on its remote's website in a browser inside grit, with Back, Forward, Reload, a button back to the repo's page, and one to open the page in your own browser. Sign-ins are kept in grit, apart from your own browser. On Windows it uses the Microsoft Edge WebView2 Runtime, which Windows 11 has. The page hides while a dialog is open.
- Each remote's default branch has a `default` tag in the refs. A clone knows it; for a remote you added yourself, run `git remote set-head <remote> --auto` once.
- The README starts with the highlights, groups the features by area, and has screenshots of Clean up, Files and Website.

## 0.7.4 (2026-12-05)

- Clean up merged branches: the Clean up button in the repo header, or right-click a remote, lists the remote's branches that are already merged, with when each was merged and the commit that did it. Pick the remote to delete from and the branch to compare against; in a fork it starts on `upstream`'s default branch. Every branch starts ticked: untick the ones to keep with a click, or with Up, Down and Enter or Space. A checkbox deletes your local copies too. Branches checked out in a worktree are never listed. The dialog stays open until git is done, and shows git's message if it fails. Drag its corner to make it bigger.

## 0.7.3 (2026-12-05)

- Coming back to a repo in the list shows its Local changes when it has some, else its Commits, as when it was first opened. Checking out another branch does the same.
- Clicking the checked-out branch in the refs keeps Local changes in view while there are any. Other branches show their commits as before.
- Double-clicking a branch that another worktree has checked out opens that worktree, instead of asking to check it out here.

## 0.7.2 (2026-12-04)

- Stashes: Stash all, over the Unstaged list, stashes your local changes. To stash only some files, pick them, right-click and choose Stash; the other changes stay. The Stash button left the repo header.
- Local changes: Shift+Up and Shift+Down pick a range of files, as in the commit list. With several files picked, the right-click menu has only Stage, Discard and Stash, with the count. The list headers have only Stash all, Stage all and Unstage all, with arrows saying where the changes go.
- Copy commits: pick several commits with Ctrl-click, Shift-click or Shift+arrows, then Ctrl+C copies their hashes and messages.
- One branch: the picker at the left of the search box over the commits shows every branch, the current one, or one you pick. Or right-click a branch in the refs for Show only this branch. grit remembers it for each repo.
- Submodules join the repo list when you open them: double-click one in the refs, or right-click it and choose Show in the repo list. Hover a submodule's row and click the eye, or right-click it, to hide it again. The repo filter still finds them all.
- The tabs over a repo and over the repo list are bigger, with icons, and the open one is bold. Repositories is now Repos.
- The Files tab's search box sits over the folder header, as in Commits.

## 0.7.1 (2026-12-04)

- Worktrees: right-click a repo or worktree for New worktree…, or a branch in the refs for New worktree for…. Right-click a worktree to lock, unlock or remove it; removing deletes its folder but keeps the branch. Prune worktrees forgets ones whose folder is gone.
- Files: a third tab (Ctrl+3) shows every file and folder in the work folder. Click a file to see its text or its preview. Ignored files are dimmed and changed files show their status letter. The search box (Ctrl+F) finds files by name anywhere in the folder.

## 0.7.0 (2026-12-04)

- Hunks and lines: stage, unstage or discard one hunk with the buttons on its header in the diff. Or click changed lines to pick them (Shift-click for a range, Ctrl-click for one more) and use the buttons over the diff.
- Commit actions: right-click a commit to cherry-pick or revert it, reset the current branch to it (Soft, Mixed or Hard), check it out, or copy its hash or message.
- Stashes: the archive button in the header stashes your local changes, with a message and, if you like, untracked files. Right-click a stash to apply, pop or drop it, or make a branch from it. Click a stash to see its changes.
- Conflicts: when a merge, rebase, cherry-pick or revert stops on conflicts, a banner over Local changes says so, with Continue, Skip and Abort. Right-click a conflicted file to use your version or theirs, open it in your merge tool, or mark it as resolved.
- Search: the box over the commits finds them by message, author, email or hash. Turn on Changes to find the commits that add or remove a piece of text. Ctrl+F searches the commits when the commit list has the keys.
- Local changes update by themselves when you save, add or delete a file in another app. Files git ignores, such as a build's output, don't cause a refresh.

## 0.6.10 (2026-12-04)

- Worktrees fold under their repo again, as before 0.6.9.

## 0.6.9 (2026-12-04)

- grit fetches in the background: pinned repos every 5 minutes, the others every 30, counted from the last fetch from anywhere. It never asks for a password; a remote that needs one waits until you fetch it yourself.
- The repo list and the refs tree show the commits to pull and push, such as `↓2 ↑1`.
- Ctrl+Left and Ctrl+Right (⌘ on macOS) move the keys between the repo list, the refs and Local changes or Commits. Ctrl+Up and Ctrl+Down move in the repo list and the refs like Up and Down. Space no longer hides the repo list.
- Worktrees have rows of their own right after their repo, not folded under it.
- HTML previews show the page's inline SVG drawings, in the page's colours.
- A file over 10 MB shows "Too large to diff here" instead of freezing grit, and very long lines are cut short.

## 0.6.8 (2026-12-04)

- grit checks for a new release every 5 minutes while it runs.
- The repo list's header tint covers only the tabs and buttons, with room before the filter box, and the row is no taller at the bottom than at the top.

## 0.6.7 (2026-12-03)

- Local changes shows each file's whole path, such as `crates/grit/src/app.rs`. A path too long for the row loses its start, so the file name stays in view.
- The repo list slides in and out more smoothly, and turning it back mid-slide no longer jumps.

## 0.6.6 (2026-12-03)

- Space hides or shows the repo list when you are not typing. The list slides in and out. Showing it gives it the keys; hiding it gives them back to the panel you were in, or else to the open tab's list.
- Enter stages or unstages the picked files. Space no longer does.
- The panel with the keys has a tinted header, and its selected row is blue. Selected rows in the other panels are grey.

## 0.6.5 (2026-12-03)

- grit checks for a new release every 30 minutes while it runs, not only when it starts.
- In Local changes, a file's folder uses the whole row. The Stage or Unstage button shows only on the row under the mouse.
- The buttons above the repo list stay inside it: the list can't be dragged narrower than they need.

## 0.6.4 (2026-12-03)

- The window opens where it was when grit last closed, maximized if it was.
- Panels keep the size you dragged them to when the window is resized or maximized, so they come back the same at the next start.

## 0.6.3 (2026-12-03)

- Hot keys: Ctrl+Shift+F, L, R and P fetch, pull, rebase and push (Push still asks). Ctrl+P goes to a repo: type its name and press Enter. Ctrl+F filters the repo list or the refs. Ctrl+Tab goes back to the repo open before. F5 reads the repo again. Ctrl+Shift+T opens the themes, Ctrl+Shift+E shows the folder in Explorer (Finder), Ctrl+Shift+G opens the remote's website. Ctrl+/ lists every shortcut. On macOS use ⌘ for Ctrl.
- Buttons with a shortcut show it in their tooltip, and small buttons are a size bigger.
- grit draws its own title bar, with the open folder in it. Under a skin, the skin's picture shows through it.
- A button above the repo list, or Ctrl+Shift+H, hides or shows submodules.
- The theme list goes into columns when it is taller than the window. Right-click a skin to open its folder.
- Glitter is no longer built in. Skins all come from the `skins` folder next to grit's repo list.
- A worktree with local changes opens on them.

## 0.6.2 (2026-12-03)

- grit opens the repo, worktree or submodule you had open last when it starts.

## 0.6.1 (2026-12-03)

- Skins: a skin adds a background picture, glowing frames around the panels, stickers and lines of text that show the open repo's branch, commits, pulls and local changes. Pick Glitter under Skins in the theme list. Pick any other theme to turn it off.
- Make your own skin as a folder with a `skin.json` in the `skins` folder next to grit's repo list. See docs/skins.md for the format. Mistakes in a skin show in the status bar.

## 0.6.0 (2026-12-03)

- Pinned repos: right-click a repo or folder and choose Pin. The repo list has two tabs, Repositories and Pinned, and grit remembers which one was open. Pinned rows show a pin on the Repositories tab. Delete on the Pinned tab unpins.
- Ctrl+1 and Ctrl+2 (⌘1, ⌘2) switch the repo list's tabs while it has the focus, and Local changes and Commits otherwise.
- Commits, checkouts, fetches and branches made outside grit, such as in a terminal, show up by themselves.
- A message that an action worked, such as after a push, goes away after 5 seconds. Errors stay until you close them.
- Show in Explorer (Finder) in the menu of every row in the repo list.
- The refresh button above the repo list takes off repos that no longer exist, and folders with no repos left. Nothing on disk is deleted.
- Rows in the repo list that fold have a chevron, and a repo's submodules come before its worktrees.
- README screenshots all use one theme.

## 0.5.0 (2026-12-03)

- Preview: a Diff / Preview switch over a file's diff, in both tabs. Markdown and HTML show as a page, with pictures the page links to. Images show the old version beside the new one, with their size. PDFs, Office and design files and other binary files show the system's thumbnail (Explorer's on Windows, Quick Look on macOS). grit remembers your pick for each kind of file.
- An Open button over a file opens it in its app. An older version opens from a copy.
- Right-click a file in Local changes or in a commit for Show history, Open, Show in Explorer (Finder) and Copy path. Local changes also has Stage or Unstage and Discard there.
- Show history lists only the commits that changed the file, following renames. Click one to see that commit with the file picked. Esc goes back to every commit.

## 0.4.0 (2026-12-03)

- Local changes and Commits are now two tabs beside the refs. Switch with Ctrl+1 and Ctrl+2 (⌘1, ⌘2). A repo with local changes opens on Local changes.
- Themes: 20 of them, with colours copied from the most popular VS Code themes (GitHub, One Dark Pro, Dracula, Monokai, Ayu, Night Owl, Tokyo Night, Catppuccin, Nord, Gruvbox, Solarized), plus grit's own Neon. The theme list shows each theme as you move through it. Follow the system is gone from the list.
- Remotes: right-click **Remotes** to add one, or a remote to fetch, edit or remove it.
- Remove any repo or folder from the repo list, including ones inside an added folder, with the menu or the Delete key. Nothing on disk is deleted.
- Delete in the refs tree asks to delete or remove the picked branch, tag, remote or submodule.
- Push asks first, and says what it sends where.
- Questions start on the OK button. Left and Right move between the buttons.
- The commit graph column fits the graph on screen. Drag its edge to set a width; double-click to fit again.
- Down or Enter in a filter box goes to the list under it, and Up on the top row goes back.
- The current branch in the refs tree is in the accent colour, and submodule icons are purple.
- A shorter README with screenshots.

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

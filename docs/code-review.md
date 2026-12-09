# Code review, December 2026

A review of the whole repo on 2026-12-09, at commit bc291a3. Five reviewers each read one area in full: the git writes in grit-core, the reads and the updater in grit-core, the window and repo view, the panels, and the build and release setup. The high-severity items were checked against the code again afterwards.

None of these are fixed yet. When you fix one, take it off this list in the same change. When the list is empty, delete the file.

Severity:

- **High**: data loss, or a write that hits more than the user chose.
- **Medium**: wrong state, a lost action, or a break of a rule in AGENTS.md.
- **Low**: rare, cosmetic, or only a cost.

## High

### File names are read as patterns

`status.rs:477` (`with_paths`), `conflict.rs:325` (`take_side`), `submodule.rs:129`, and the diffs at `status.rs:389` and `patch.rs:91`.

Paths go to git as pathspecs, and git reads `[`, `*` and `?` in them as glob characters. With `data[1].csv` and `data1.csv` both changed, discarding only `data[1].csv` discards both. Stage and "take theirs" do the same. The diff of such a file holds both files, so a partial stage builds its patch from mixed hunks.

Fix: set `GIT_LITERAL_PATHSPECS=1` in `status::command` for every call, as `stash_push_paths` already does. The `.` in `unstage_all` still works with it.

### A tag with a branch's name changes what the branch commands do

`branch.rs:87` (`is_merged`), `branch.rs:42` (`merge`), `remote.rs:88` (`push`).

Git resolves a short name to the tag before the branch. With tag `feature` on an old commit and branch `feature` ahead of HEAD, the merged check says nothing is lost, and Delete runs `branch -D` and drops the commits. Merge merges the tag. Push fails with "src refspec feature matches more than one".

Fix: pass `refs/heads/<name>` (and `refs/heads/<name>@{upstream}`), and push `refs/heads/<b>:refs/heads/<b>` as `push_branch` does.

### Partial stage, unstage and discard corrupt bytes that are not UTF-8

`patch.rs:93`, applied at `patch.rs:72`.

The raw diff goes through `String::from_utf8_lossy` before it is sent to `git apply`. Staging a line from a GBK or Latin-1 file writes `EF BF BD` into the index. Discarding such a line writes it into the file. The "changed since shown" check misses it, because both sides are lossy.

Fix: keep the diff as bytes through `parse_raw` and `build_patch`. Use the lossy text only to compare with what was shown.

### Clean up deletes remote branches using the state of the last fetch

`cleanup.rs:230`.

"Merged" is judged from the local `refs/remotes/*`, and the delete is a plain `git push --delete`. If someone pushed to the branch since the last fetch, their commits are deleted from the server.

Fix: fetch the remote before listing, or delete with `--force-with-lease=refs/heads/<name>:<tip seen>`, which needs `Merged` to carry the tip.

### A failed Clean up ticks every branch again

`cleanup_dialog.rs:333` (`deleted`) and `:239` (`show`).

After an error the dialog reads the list again, and `show` clears `unpicked`. The branches the user unticked come back ticked, so a retry deletes them, and their local copies too when that box is ticked.

Fix: keep `unpicked` across a reload after a failure. Clear it only when the remote or target changes.

### The repo list can be lost

- `library.rs:76` with `app.rs:240`: when `library.json` cannot be read or parsed (a BOM from Notepad, an empty file after a power loss, a sharing violation), the app starts with an empty library and the next save writes it over the file. `settings.rs` strips a BOM; `library.rs` does not. `save` does not `sync_all` before the rename.
- `library.rs:178` (`rescan`), saved at `app.rs:935`: the automatic scan takes off repos and groups whose folder is missing, so an unplugged USB or network drive removes them and their pins for good.
- `app.rs:794` (`add_paths`) and `app.rs:879` (manual scan): both work on a copy of the library and then replace it. A pin, a removal or a second drop made while the scan runs is undone, in memory and on disk. Only the automatic scan checks `this.library != start`.

Fix: on a load error, keep the bad file as `library.json.bad-<time>` before the first save, and strip a BOM. Drop an entry only when its drive is reachable and the folder is no longer a repo. Apply scan results as a change to the current library.

### One bad value resets every setting

`settings.rs:135`, saved from `prefs.rs:34`.

Any parse error gives `Settings::default()`, and the next `prefs::update` writes that back. A wrong type from a hand edit, or a value written by a newer grit, loses the theme, panel sizes, window place and per-repo choices.

Fix: keep a copy of a file that does not parse before the first save. Better, let each field fall back on its own.

## Medium

### Git writes

- `repo_view.rs:1120` (`run_git_then`): a write asked for while another runs is dropped with no message, after the user confirmed it. This covers rename, delete branch, checkout, tag, stash, reset, apply stash, cherry-pick, revert, and Abort and Skip in `conflicts.rs`. Only `open_cleanup` checks `busy` first. Fix: have `run_git` say whether it started, show "Another git command is running" when not, and keep the dialog open.
- `repo_view.rs:1120` and `changes_panel.rs:449`: the repo view and the changes panel each have their own `busy` flag, so a pull and a commit can run in one repo at once. The background fetch at `app.rs:743` does not skip a busy repo either. Fix: one busy flag per repo; skip busy repos in `fetch_due`.
- `conflicts.rs:282`: the merge tool runs through `run_git`, so the view stays busy, the watchers skip their refreshes, and other actions are dropped for as long as the tool is open. Fix: run it like `open_diff_tool`, then refresh when it ends.
- `repo_view.rs:1185` with `worktree_form.rs:74`: "New worktree" runs `git worktree add` in its own task, past `run_git`, with no busy check.
- `branch.rs:50` (`create_tag`): the name is checked before it is trimmed, so ` -f` becomes the option `-f`. `worktree.rs:32` and `:41` do not check branch names at all, and `remote.rs:214` does not check `old`. Fix: trim, then check; or put `--end-of-options` before positional arguments.
- `refs.rs:107` and `:170`: `trim_start_matches` strips the prefix more than once. A branch made by mistake as `refs/heads/foo` is listed as `foo`, and Delete on that row deletes the real `foo`. Fix: `strip_prefix`.
- `stash.rs:54`: `stash_push_paths` puts missing paths on the command line, which can pass the Windows 32k limit, and it unstages them before the stash, so a failed stash leaves deletions unstaged. Fix: pass paths on stdin and re-stage on failure.

### Wrong state in the UI

- `repo_view.rs:747` (`reload_history`): every reload clears the selection and picks and jumps to HEAD. It runs after each write and when the background fetch moves a ref. Fix: keep the selected id as `pending_jump` and restore picks that still exist.
- `commit_panel.rs:70`: re-selecting the commit already shown returns early, so a slower load of another commit still lands, and an old error stays. Fix: drop `_details_task` and clear `error` in that branch.
- `commit_panel.rs:91` and `:139`: a commit with no files does not cancel the diff task of the commit before, so that diff can appear under it. Fix: set `_diff_task = None` in `show`.
- `diff_view.rs:272` and `:366`: a file that changes while Diff mode shows keeps its old preview. Fix: mark the preview as loading in `update()` when not in Preview mode.
- `changes_panel.rs:488` and `:496`: Stage or Unstage during a running write moves the picks but stages nothing, with no message. Fix: check `busy` first.
- `changes_panel.rs:693`: a commit clears whatever is in the message box when it ends, including a message typed while the hook ran.
- `cleanup_dialog.rs:198`: a "Merged into" choice made while the first read runs is overwritten when it ends.
- `refs_panel.rs:444`: stash rows are keyed by index, so after a drop the row highlights the next stash while the details still show the dropped one. Fix: key them by commit id.
- `app.rs:835`: after a drop, `selected` is set without opening a view. On the Pinned tab, or with a filter that hides the repo, the right pane shows "Select a repo". Fix: call `go_to`.
- `app.rs:385`: `open_after_load` is taken by whichever `load_worktrees` ends first, so a new worktree may not open. Fix: keep the load task in a field, or take the path only when its node exists.
- `files_panel.rs:151`: a search that ends after a refresh stores its old file list back in the cache.
- `file_history.rs:80`: commits with no name-status line, such as merges, get today's name instead of the name at that commit, so showing the file there fails after a rename.

### Work on the UI thread

These break "the UI thread never waits on git":

- `changes_panel.rs:654`: ticking Amend runs `git log` through `status::head_message`.
- `app.rs:1834`: `path.is_dir()` for every repo on every filter keystroke. Also `scan::classify` at `repo_view.rs:1186`, `library.save` at `app.rs:831`, `:1287` and `:1713`, and `settings.save` on every `prefs::update`.

### Previews and diffs

- `preview.rs:157`: `cat-file --filters` output is read in full before the 64 MB check, so a 5 GB LFS video is pulled into memory first. Fix: check the size first, or stop reading past the limit.
- `preview.rs:196`: the temp copy is trusted if it exists, so a write cut off midway is reused, and an edit saved from the diff tool shows in later previews. The folder is never emptied. Fix: write to a temp name and rename, and clear old copies at startup.
- `diff_tool.rs:20`: a terminal tool set as `diff.tool` (vimdiff) is started with no window. Fix: give a clear error for tools in `TERMINAL_TOOLS`.
- `diff.rs:317`: a change in line endings only, or a missing final newline, shows as the same line removed and added. Fix: a marker for both.

## Low

- `cleanup.rs:155`: `merged_by` fails on a shallow clone, where the parent at the boundary is missing.
- `status.rs:423` (`parse_unified`): the `---` and `+++` lines of a second file section count as content.
- `stats.rs:66`, `diff.rs:116`: one commit with a date gix cannot parse fails the whole Stats tab or the commit details.
- `inline_svg.rs:345`: `fill_vars` fills at most 8 `var()` per rule.
- `inline_svg.rs:177`: page CSS goes into `<style>` without CDATA, so `<` or `&` makes the SVG invalid; a self-closing `<svg/>` has no `</svg>`.
- `update/install.rs:70`: per-user or all-users is decided by a raw string prefix on a path that is not canonical, so a profile behind a junction updates with `/ALLUSERS`.
- `cleanup_dialog.rs:306` and `:677`: `px` where the rules want `upx`.
- `commit_panel.rs:318`, `stats_panel.rs:242` and `:652`: the details and stats are cloned on every render.
- `repo_view.rs:2675`: `&target.commit[..7]` has no length guard, unlike `ci_list`.

## Build and release

- `release.yml`, the `release` job: a tag publishes without tests or clippy on that commit, and the tag is not checked to be on master. Fix: run the tests in the tag run, or check the commit's CI with `gh`.
- `release.yml`, "Restore the dependency cache" (lines 111 and 260): the cache key has no Rust version. After a new stable Rust the cache still hits, everything rebuilds, and the save is skipped, until `Cargo.lock` changes. Fix: add `rustc -V` to the key.
- `release.yml`, the update part of both smoke tests (line 177 and its macOS twin): the update smoke test is skipped on the GitHub rate limit, which is the usual result on macOS. The next release changes the Mac asset name and signature with no update test. Fix: let the updater send a token from an env var, and fail on tag runs.
- `ci.yml:60`: the repo holds about 9.7 GiB of caches against the 10 GB limit, mostly whole `target` folders from CI, so a release cache can be evicted before the tag run reads it.
- `release.yml` and `xtask`: no `timeout-minutes`, and `notarytool submit --wait` has no `--timeout`.
- `release.yml`: actions are pinned by major version only, and the Inno Setup fallback is an unpinned `choco install`.
- `xtask/src/main.rs:204`: `GRIT_SIGN` is split on whitespace, so a path with spaces breaks. CI does not use it yet.
- `platform/windows/installer.iss:80`: each upgrade deletes `{autodesktop}\grit.lnk`, which matches `Grit.lnk`, so a desktop shortcut the user made by hand disappears.
- `platform/macos/Info.plist:24`: `CFBundleVersion` gets a pre-release suffix such as `-beta.1`, which is not a valid value.

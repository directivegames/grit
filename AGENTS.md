# AGENTS.md

Notes for coding agents working on grit. Humans: start with [README.md](README.md) (users) and [docs/development.md](docs/development.md) (developers).

grit is a desktop git GUI in the style of Fork, in Rust with GPUI and GPUI Kit. It ships for Windows and macOS. The main platform for development is Windows.

## Where things are

- `crates/grit-core`: git and storage. No UI code and no GPUI dependency; the app uses `grit_core::ObjectId` instead of depending on `gix` itself.
- `crates/grit`: the GPUI app. `app.rs` is the window (repo tree on the left, a `RepoView` on the right). `repo_view.rs` is one repo: refs on the left, and two tabs beside them (local changes with a diff, and history with a detail pane under it). Each panel has its own module.
- `xtask`, `platform/`, `.github/`: packaging and releases. See [docs/development.md](docs/development.md).
- Updates (the status bar's line), the colour themes and packaging (`xtask`) use `dg-ui`, `dg-update` and `dg-dist` from [dg-app-kit](https://github.com/directivegames/dg-app-kit), shared with periscope, model-viewer and winnow. The theme button, its list and the saved theme (`theme.json`) are dg-ui's too; grit only adds its Skins section. Change the themes, the theme list or what the update line says there, not here. `app-spec.rs` holds the release names, bundle and AppId that installed copies look for: do not change them.
- [docs/requirements.md](docs/requirements.md): what grit must do, a table of what is done and which files do it, and a list of what is not done yet.

## Commands

Run all three before saying a change is done; CI fails on any of them:

```powershell
cargo fmt --all
```

```powershell
cargo clippy --workspace --all-targets --locked -- -D warnings
```

```powershell
cargo test --workspace --locked
```

`cargo run -p grit` starts the app. Set `GRIT_LIBRARY` to a temp file so testing does not change the user's own repo list.

## Rules

- **The UI thread never waits on git.** Every git read runs in `cx.background_spawn` (or, for the history walk, its own thread that streams chunks over a channel). Results come back through `cx.spawn` and `this.update`. Keep the returned `Task` in a field when dropping it should cancel the work.
- **Long lists draw only the rows on screen** (`uniform_list` and similar). Never build one element per commit or file.
- **Reads use gix; writes use the git CLI.** Staging, committing, fetch, pull and push go through `grit_core::status::git` so the user's hooks, filters (LFS, line endings), signing, credential helpers and config apply. That helper also sets `GIT_OPTIONAL_LOCKS=0`, `GIT_TERMINAL_PROMPT=0`, and on Windows `CREATE_NO_WINDOW`. It also takes a slot of the app-wide limit on git processes (`grit_core::limit`); wrap work grit starts by itself in `limit::background`. App code uses it rather than `Command::new("git")`; tests may call git directly to set up a repo.
- **Paths:** compare them without regard to case on Windows, and normalize them with `scan::normalize` (it uses `dunce`, so no `\\?\` prefixes).
- **Errors:** `anyhow` in grit-core, with `.with_context` naming the path. The UI shows `format!("{err:#}")`.
- **Ask before a change that is hard to undo** (discard, checkout, merge, deleting a tag) with `confirm::confirm`, and run git writes from the repo view through `RepoView::run_git`, which shows the result and reloads the history, refs and status.
- **Sizes scale.** Fixed sizes in the UI go through `dg_ui::zoom::upx`, not `px`, so Ctrl+plus and minus scale them with the text. Window and panel default sizes may stay in `px`.
- **Keys:** a view that handles text input must not stop the propagation of keys that type text: on Windows a stopped key never becomes a character. Window-wide shortcuts live in `GritApp::on_app_key`.
- **Panels talk through events.** A panel emits an event (`ChangesEvent`, `RefsEvent`, `TerminalEvent`) and `RepoView` subscribes; panels do not reach into each other.

## Tests

- Tests live next to the code in `#[cfg(test)] mod tests`, mostly in grit-core. UI code is kept thin, so logic that can be tested belongs in grit-core.
- Tests that need a repo make one in a `tempfile` folder and run real `git`. A test that commits must set `user.name` and `user.email` in that repo; CI runners have no git identity. It must also set `commit.gpgsign` to `false` (and `tag.gpgsign`, if it makes tags): a developer's global config may sign, and many tests signing at once make gpg fail.
- Name tests after the behaviour they check, as a sentence: `push_sets_upstream_then_fetch_and_pull_bring_it_back`.

## Writing style

Code comments, docs, UI text and commit messages use short, plain sentences.

- Doc comments say what a thing is for and why, not how the code works line by line.
- UI text names things the way Fork and git do (Fetch, Pull, Push, Stage, Unstage, Amend).
- Commit messages: one summary line in sentence case with no prefix or trailing period, saying what changed for the user, such as `Fetch, pull, rebase and push buttons in the repo header`.

## Keep the docs current

When a change adds or changes a feature, update in the same change:

- `docs/requirements.md`: add a row to "Done in the first version" with the files that do it, or take the item off "Not done yet".
- `README.md`, if users would notice: what you can do, shortcuts, or limits. It is written for people who use grit, not people who build it.
- `docs/development.md`, for build, test, packaging or release changes.
- `CHANGELOG.md`, when preparing a release. Each release needs a `## <version> (<date>)` section, and the release workflow fails without it.

## History

grit was called twig until 0.1.0. `Library::default_file` copies an old `twig/library.json` to `grit/library.json` once. Keep that until it is clear nobody upgrades from twig.

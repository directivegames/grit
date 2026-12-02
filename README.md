<img src="crates/grit/resources/grit.png" width="96" alt="grit icon">

# grit

A desktop git GUI client in the style of [Fork](https://git-fork.com), written in Rust with [GPUI](https://www.gpui.rs) and [GPUI Kit](https://gpui-kit.com). It keeps every tracked repo and its worktrees on the left and the selected one on the right, so moving between repos is one click. It must stay fast on large repos with Git LFS, submodules and worktrees.

Requirements: [docs/requirements.md](docs/requirements.md). Backlog item: B-017.

## Layout

| Crate | What it holds |
| --- | --- |
| `crates/grit-core` | git and storage: folder scan, tracked repo list, worktrees, history with graph lanes, commit diffs, local status. No UI. Reads use [gitoxide](https://github.com/GitoxideLabs/gitoxide) (`gix`); status, staging and committing call the `git` CLI, so hooks run. |
| `crates/grit` | the GPUI app. `resources/` holds the app icon; `build.rs` embeds it in the Windows executable. |
| `xtask` | packaging: `cargo xtask dist` |
| `platform/` | the Windows installer script (Inno Setup) and the macOS app bundle script |

## Run

```powershell
cargo run -p grit
```

Drop a repo, or a folder of repos, on the window. Paths on the command line are added the same way:

```powershell
cargo run -p grit -- D:\code
```

`GRIT_LIBRARY` points grit at another repo list file, for tests. The default is `%APPDATA%\grit\library.json`.

`grit --version` prints the version; `grit --update` installs the latest release if it is newer.

## Test

```powershell
cargo test -p grit-core
```

`probe` times the reads grit makes, on real folders:

```powershell
cargo run --release -p grit-core --example probe -- D:\code D:\code\big-repo
```

`details` prints what the details panel shows for one commit, and times it:

```powershell
cargo run --release -p grit-core --example details -- D:\code\big-repo HEAD
```

Results on 2026-12-02 (Windows, release build):

| Step | Time | Result |
| --- | --- | --- |
| Scan `D:\code` | 14–45 ms | 57 repos |
| Worktrees of the large repo | 6 ms | 5 work folders |
| History of the large repo, all branches, with graph lanes | 500 ms | 9,526 commits; first 500 after 310 ms, since date order reads the history before the first row; at most 13 lanes |
| Details of a large repo merge | 15 ms | 128 files, same as `git diff --shortstat` |
| Diffs of all 128 files in that merge | 640 ms | +13,026 −116, same as git; one file takes a few ms |

## Packages and releases

`cargo xtask dist` builds the installer for the platform it runs on, in `target/dist/`:

- Windows: `grit-<version>-windows-x64-setup.exe`. Needs [Inno Setup 6](https://jrsoftware.org/isinfo.php) (`winget install JRSoftware.InnoSetup`); `--no-installer` stops after staging `grit.exe`.
- macOS: `grit-<version>-macos-<arch>.dmg`, from `platform/macos/bundle.sh`. `--universal` builds for Apple silicon and Intel.

GitHub Actions:

- `ci.yml`, on every pull request and push to `master`: `cargo fmt --check`, then clippy with warnings as errors and the tests, on Windows and macOS.
- `release.yml`, on a `v*` tag (and by hand, or on pull requests that touch packaging): builds both packages and smoke-tests them as a user installs them: `--version`, the app started on the checkout, a self-update to the latest release, and on Windows the uninstaller. For a tag it then publishes a GitHub release with `SHA256SUMS.txt` and the notes from `CHANGELOG.md`.

To release: set `version` in `[workspace.package]` of `Cargo.toml`, add a `## <version> (<date>)` section to `CHANGELOG.md`, then:

```powershell
git tag v0.1.0
git push origin v0.1.0
```

The builds are not code-signed (macOS: ad hoc), so SmartScreen and Gatekeeper warn on first start; the `README.txt` in each package says how to open them anyway.

## Updates

A release build asks GitHub for the latest release when it starts (`crates/grit-core/src/update`, `crates/grit/src/updater.rs`). A newer one shows in the status bar: **Update** downloads the installer for this platform and checks it against the release's `SHA256SUMS.txt`, then **Restart to update** installs it. On Windows the downloaded setup runs silently in the same mode (just me or all users) and starts grit again; on macOS the app bundle is swapped for the one on the disk image. Only installed copies update themselves; others link to the release page.

The check calls the GitHub API without a token, so it only finds releases of a public repository. `GRIT_CHECK_UPDATES=1` makes a debug build check too, and `GRIT_FAKE_VERSION=0.0.1` makes grit think it is older, to test an update against a real release.

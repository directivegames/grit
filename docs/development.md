# Developing grit

How grit is built, tested and released. What grit must do, and what is done so far, is in [requirements.md](requirements.md). Backlog item: B-017.

## Layout

| Path | What it holds |
| --- | --- |
| `crates/grit-core` | git and storage: folder scan, tracked repo list, worktrees, history with graph lanes, commit diffs, refs, local status, remotes, updates. No UI. Reads use [gitoxide](https://github.com/GitoxideLabs/gitoxide) (`gix`); status, staging, committing and remote commands call the `git` CLI, so hooks, filters and credential helpers run. |
| `crates/grit` | the [GPUI](https://www.gpui.rs) app, built on [GPUI Kit](https://gpui-kit.com). `resources/` holds the app icon, which `build.rs` embeds in the Windows executable, and `themes.json`, the bundled themes. `resources/gen_themes.py` writes `themes.json`: it downloads each theme's published VS Code theme file and maps its colours onto GPUI Kit's theme keys. Run it with `python crates/grit/resources/gen_themes.py` after a build; edit its `SOURCES` list to add a theme or move one to a newer version. |
| `xtask` | packaging: `cargo xtask dist` |
| `platform/` | the Windows installer script (Inno Setup) and the macOS app bundle script, with the `README.txt` that goes in each package |
| `.github/` | CI and release workflows, and the scripts they call |

## Run

```powershell
cargo run -p grit
```

Paths on the command line are added as if they were dropped on the window:

```powershell
cargo run -p grit -- D:\code
```

`GRIT_LIBRARY` points grit at another repo list file, for tests. The default is `%APPDATA%\grit\library.json` (`~/Library/Application Support/grit/library.json` on macOS).

## Test

```powershell
cargo test -p grit-core
```

Several tests make real repos in a temp folder and run `git` on them, so `git` must be on PATH. A test that commits in a fresh clone must give that clone a git identity, since CI runners have none.

CI also runs these; run them before pushing:

```powershell
cargo fmt --all --check
```

```powershell
cargo clippy --workspace --all-targets --locked -- -D warnings
```

### Timing on real repos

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

## Packages

`cargo xtask dist` builds the installer for the platform it runs on, in `target/dist/`:

- Windows: `grit-<version>-windows-x64-setup.exe`. Needs [Inno Setup 6](https://jrsoftware.org/isinfo.php) (`winget install JRSoftware.InnoSetup`); `--no-installer` stops after staging `grit.exe`.
- macOS: `grit-<version>-macos-<arch>.dmg`, from `platform/macos/bundle.sh`, for Apple silicon only.

The macOS app is signed with Directive Games Limited's Developer ID, with the hardened runtime, and notarized: `cargo xtask dist` sends the app and then the disk image to Apple's notary service and staples the tickets to both. The release workflow takes the certificate and the notary account from organization secrets shared with this repository: `APPLE_CERTIFICATE` (the `.p12`, base64), `APPLE_CERTIFICATE_PASSWORD`, `APPLE_TEAM_ID`, `APPLE_ID` and `APPLE_APP_SPECIFIC_PASSWORD`. A tag fails without them, and every signed build is checked for the team's signature, the hardened runtime and the stapled tickets. To sign a local build the same way, set `SIGN_IDENTITY` to the identity's full name, and the three notary variables to notarize it. The Windows build is not code-signed, so SmartScreen warns on first start; its `README.txt` says how to open it anyway.

### App icon

Edit `crates/grit/resources/grit.svg` to change the icon. From that directory, use ImageMagick with librsvg and Python with Pillow to regenerate the README image and the Windows and macOS icons.

```powershell
magick -background none RSVG:grit.svg -strip PNG32:grit.png
python -c "from PIL import Image; icon = Image.open('grit.png'); icon.save('grit.ico', sizes=[(n, n) for n in (16, 20, 24, 32, 40, 48, 64, 128, 256)]); icon.save('grit.icns')"
```

## GitHub Actions

- `ci.yml`, on every pull request and push to `master`: `cargo fmt --check`, then clippy with warnings as errors and the tests, on Windows and macOS.
- `release.yml`, on a `v*` tag (and by hand, or on pull requests that touch packaging): builds both packages and smoke-tests them as a user installs them: `--version`, the app started on the checkout, a self-update to the latest release, and on Windows the uninstaller. For a tag it then publishes a GitHub release with `SHA256SUMS.txt` and the notes from `CHANGELOG.md`. A tag with a hyphen (`v0.2.0-beta.1`) makes a pre-release. Compiled dependencies come from a cache that runs on master save (on a push that changes packaging or `Cargo.lock`, and every Monday so it does not expire); a tag can only read caches made on master. If a release seems slow, check that the last master run of the Release workflow saved one, or start it from Actions on master.

## Releasing

1. Set `version` in `[workspace.package]` of `Cargo.toml`.
2. Add a `## <version> (<date>)` section to `CHANGELOG.md`. It becomes the release notes; the release fails without it.
3. Tag and push:

```powershell
git tag v0.1.0
```

```powershell
git push origin v0.1.0
```

## Updates

A build made by `cargo xtask dist` asks GitHub for the latest release when it starts and every 5 minutes after (`crates/grit/src/updater.rs`). A newer one shows in the status bar: **Update** downloads the installer for this platform and checks it against the release's `SHA256SUMS.txt`, then **Restart to update** checks it again and installs it. On Windows the downloaded setup runs silently in the same mode (just me or all users) and starts grit again; on macOS the app bundle is swapped for the one on the disk image. Only installed copies update themselves; others link to the release page.

The updater and the packaging are the [`dg-update`](https://crates.io/crates/dg-update) and [`dg-dist`](https://crates.io/crates/dg-dist) crates of [dg-app-kit](https://github.com/directivegames/dg-app-kit), shared with periscope and model-viewer. `app-spec.rs` holds grit's release file names, bundle name and installer AppId, which installed copies look for. The kit's README says how to try a change to it here before it is published.

The check calls the GitHub API without a token, so it only finds releases of a public repository.

- `GRIT_CHECK_UPDATES=1` makes another build check too: `cargo xtask dist` sets `GRIT_DIST` at build time, and only such builds check by themselves. A plain `cargo build --release` is a development build.
- `GRIT_FAKE_VERSION=0.0.1` makes grit think it is older, to test an update against a real release.

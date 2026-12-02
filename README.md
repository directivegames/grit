<img src="crates/twig/resources/twig.png" width="96" alt="twig icon">

# twig

A desktop git GUI client in the style of [Fork](https://git-fork.com), written in Rust with [GPUI](https://www.gpui.rs) and [GPUI Kit](https://gpui-kit.com). It keeps every tracked repo and its worktrees on the left and the selected one on the right, so moving between repos is one click. It must stay fast on large repos with Git LFS, submodules and worktrees.

Requirements: [docs/requirements.md](docs/requirements.md). Backlog item: B-017.

## Layout

| Crate | What it holds |
| --- | --- |
| `crates/twig-core` | git and storage: folder scan, tracked repo list, worktrees, history with graph lanes, commit diffs, local status. No UI. Reads use [gitoxide](https://github.com/GitoxideLabs/gitoxide) (`gix`); status, staging and committing call the `git` CLI, so hooks run. |
| `crates/twig` | the GPUI app. `resources/` holds the app icon; `build.rs` embeds it in the Windows executable. |

## Run

```powershell
cargo run -p twig
```

Drop a repo, or a folder of repos, on the window. Paths on the command line are added the same way:

```powershell
cargo run -p twig -- D:\code
```

`TWIG_LIBRARY` points twig at another repo list file, for tests. The default is `%APPDATA%\twig\library.json`.

## Test

```powershell
cargo test -p twig-core
```

`probe` times the reads twig makes, on real folders:

```powershell
cargo run --release -p twig-core --example probe -- D:\code D:\code\big-repo
```

`details` prints what the details panel shows for one commit, and times it:

```powershell
cargo run --release -p twig-core --example details -- D:\code\big-repo HEAD
```

Results on 2026-12-02 (Windows, release build):

| Step | Time | Result |
| --- | --- | --- |
| Scan `D:\code` | 14–45 ms | 57 repos |
| Worktrees of the large repo | 6 ms | 5 work folders |
| History of the large repo, all branches, with graph lanes | 500 ms | 9,526 commits; first 500 after 310 ms, since date order reads the history before the first row; at most 13 lanes |
| Details of a large repo merge | 15 ms | 128 files, same as `git diff --shortstat` |
| Diffs of all 128 files in that merge | 640 ms | +13,026 −116, same as git; one file takes a few ms |

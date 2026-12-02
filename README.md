# twig

A desktop git GUI client in the style of [Fork](https://git-fork.com), written in Rust with [GPUI](https://www.gpui.rs) and [GPUI Kit](https://gpui-kit.com). It keeps every tracked repo and its worktrees on the left and the selected one on the right, so moving between repos is one click. It must stay fast on large repos with Git LFS, submodules and worktrees.

Requirements: [docs/requirements.md](docs/requirements.md). Backlog item: B-017.

## Layout

| Crate | What it holds |
| --- | --- |
| `crates/twig-core` | git and storage: folder scan, tracked repo list, worktrees, history. No UI. Uses [gitoxide](https://github.com/GitoxideLabs/gitoxide) (`gix`). |
| `crates/twig` | the GPUI app |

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

Results on 2026-12-02 (Windows, release build):

| Step | Time | Result |
| --- | --- | --- |
| Scan `D:\code` | 14–45 ms | 57 repos |
| Worktrees of the large repo | 6 ms | 5 work folders |
| History of the large repo, all branches | 240 ms | 9,492 commits; first 500 after 95 ms |

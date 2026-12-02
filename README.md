# twig

A desktop git GUI client in the style of [Fork](https://git-fork.com), written in Rust. It is shaped around one person's workflow and must stay fast on large repos with Git LFS, submodules and worktrees.

Backlog item: B-017.

## Status

Spike. `src/main.rs` opens a repo with [gitoxide](https://github.com/GitoxideLabs/gitoxide) (`gix`) and times the first reads a GUI needs.

```powershell
cargo run --release -- D:\code\big-repo
```

First result on a large repo (2026-12-02, Windows, release build):

| Step | Time | Result |
| --- | --- | --- |
| open | 4.9 ms | |
| HEAD | 1.3 ms | `develop` |
| refs | 4.0 ms | 7 local, 101 remote, 937 tags |
| history walk | 54 ms | 8,354 commits |

`git rev-list --count HEAD` takes about 135 ms on the same repo, process start included.

## Open decisions

- UI toolkit: GPUI, egui, Iced or Tauri.
- Git backend: `gix` for reads. Writes (commit, rebase, merge) may go to `gix`, libgit2 or the `git` CLI.
- Fork an existing client (GitComet, rgitui) or keep building from scratch.

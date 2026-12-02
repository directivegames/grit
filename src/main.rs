//! Spike: open a repo with gitoxide and time the reads a git GUI needs first.

use std::time::Instant;

use anyhow::{Context, Result};

fn main() -> Result<()> {
    let path = std::env::args().nth(1).unwrap_or_else(|| ".".into());

    let t = Instant::now();
    let repo = gix::discover(&path).with_context(|| format!("no git repo at {path}"))?;
    println!("open        {:>8.1?}  {}", t.elapsed(), repo.workdir().unwrap_or(repo.git_dir()).display());

    let t = Instant::now();
    let head = repo.head_id().context("HEAD does not point to a commit")?;
    let branch = repo
        .head_name()?
        .map(|name| name.shorten().to_string())
        .unwrap_or_else(|| "(detached)".into());
    println!("head        {:>8.1?}  {branch} @ {}", t.elapsed(), head.shorten_or_id());

    let t = Instant::now();
    let refs = repo.references()?;
    let local = refs.local_branches()?.count();
    let remote = refs.remote_branches()?.count();
    let tags = refs.tags()?.count();
    println!("refs        {:>8.1?}  {local} local, {remote} remote, {tags} tags", t.elapsed());

    let t = Instant::now();
    let mut commits = 0usize;
    for info in head.ancestors().all()? {
        info?;
        commits += 1;
    }
    println!("history     {:>8.1?}  {commits} commits reachable from HEAD", t.elapsed());

    Ok(())
}

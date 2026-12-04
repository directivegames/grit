//! Times the reads grit makes, on real folders.
//!
//! cargo run --release -p grit-core --example probe -- <folder to scan> <repo>

use std::path::PathBuf;
use std::time::Instant;

use anyhow::Result;
use grit_core::{repo, scan};

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1).map(PathBuf::from);
    let root = args.next().unwrap_or_else(|| ".".into());
    let repo_path = args.next().unwrap_or_else(|| root.clone());

    let t = Instant::now();
    let found = scan::scan(&root, scan::DEFAULT_MAX_DEPTH);
    println!(
        "scan        {:>8.1?}  {} repos under {}",
        t.elapsed(),
        found.len(),
        root.display()
    );
    for path in &found {
        println!("              {}", path.display());
    }

    let t = Instant::now();
    let worktrees = repo::worktrees(&repo_path)?;
    println!("worktrees   {:>8.1?}", t.elapsed());
    for w in &worktrees {
        let flags = if w.is_main {
            " (main)"
        } else if w.missing {
            " (missing)"
        } else {
            ""
        };
        println!(
            "              {:<28} {}{flags}",
            w.name,
            w.branch.as_deref().unwrap_or("(detached)")
        );
    }

    let t = Instant::now();
    let mut first_chunk = None;
    let mut rows = Vec::new();
    repo::history(&repo_path, &repo::Scope::All, usize::MAX, 500, |chunk| {
        first_chunk.get_or_insert(t.elapsed());
        rows.extend(chunk);
        true
    })?;
    println!(
        "history     {:>8.1?}  {} commits, first 500 after {:.1?}",
        t.elapsed(),
        rows.len(),
        first_chunk.unwrap_or_default()
    );
    let widths: Vec<u16> = rows.iter().map(|r| r.graph.width).collect();
    let mut sorted = widths.clone();
    sorted.sort_unstable();
    println!(
        "graph       widest {} lanes, median {}, 99th percentile {}",
        sorted.last().copied().unwrap_or(0),
        sorted.get(sorted.len() / 2).copied().unwrap_or(0),
        sorted.get(sorted.len() * 99 / 100).copied().unwrap_or(0)
    );
    for row in rows.iter().take(5) {
        let refs: Vec<_> = row.refs.iter().map(|r| r.name.as_str()).collect();
        println!(
            "              {} {} {:<16} {} {:?}",
            row.short_id, row.date, row.author, row.summary, refs
        );
    }
    Ok(())
}

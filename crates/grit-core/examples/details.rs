//! Prints what grit shows for one commit, and how long it took.
//!
//! cargo run --release -p grit-core --example details -- <repo> <rev>

use std::path::PathBuf;
use std::time::Instant;

use anyhow::Result;
use grit_core::diff::{self, FileDiff};

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let repo_path = PathBuf::from(args.next().unwrap_or_else(|| ".".into()));
    let rev = args.next().unwrap_or_else(|| "HEAD".into());
    let id = gix::open(&repo_path)?
        .rev_parse_single(rev.as_str())?
        .detach();

    let t = Instant::now();
    let details = diff::commit_details(&repo_path, id)?;
    println!(
        "details  {:>8.1?}  {} files, {} parents",
        t.elapsed(),
        details.files.len(),
        details.parents.len()
    );
    for file in details.files.iter().take(6) {
        let from = file
            .old_path
            .as_deref()
            .map(|p| format!("{p} -> "))
            .unwrap_or_default();
        println!("           {} {from}{}", file.kind.letter(), file.path);
    }

    let t = Instant::now();
    let (mut added, mut removed) = (0, 0);
    for file in &details.files {
        if let FileDiff::Text {
            added: a,
            removed: r,
            ..
        } = diff::file_diff(&repo_path, file)?
        {
            added += a;
            removed += r;
        }
    }
    println!("all diffs{:>8.1?}  +{added} -{removed}", t.elapsed());
    Ok(())
}

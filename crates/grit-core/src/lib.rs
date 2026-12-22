//! grit's git and storage layer. Knows nothing about the UI.

pub mod branch;
pub mod ci;
pub mod cleanup;
pub mod conflict;
pub mod diff;
pub mod diff_tool;
pub mod file_history;
pub mod files;
pub mod graph;
pub mod inline_svg;
pub mod library;
pub mod limit;
pub mod patch;
pub mod pick;
pub mod preview;
pub mod refs;
pub mod remote;
pub mod repo;
pub mod scan;
pub mod search;
pub mod settings;
pub mod shell_path;
pub mod skin;
pub mod stash;
pub mod stats;
pub mod status;
pub mod submodule;
pub mod watch;
pub mod worktree;

/// Commit and blob ids, so the app does not depend on gix directly.
pub use gix::ObjectId;

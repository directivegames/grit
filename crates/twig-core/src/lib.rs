//! twig's git and storage layer. Knows nothing about the UI.

pub mod diff;
pub mod graph;
pub mod library;
pub mod refs;
pub mod remote;
pub mod repo;
pub mod scan;
pub mod status;
pub mod update;

/// Commit and blob ids, so the app does not depend on gix directly.
pub use gix::ObjectId;

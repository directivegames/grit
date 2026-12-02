//! twig's git and storage layer. Knows nothing about the UI.

pub mod diff;
pub mod library;
pub mod repo;
pub mod scan;

/// Commit and blob ids, so the app does not depend on gix directly.
pub use gix::ObjectId;

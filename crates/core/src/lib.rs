//! TwoLibrary core: the vendor-neutral model and the sync algorithm.
//!
//! Nothing in this crate touches a vendor database or the filesystem. Adapters
//! (`twolibrary-rekordbox`, `twolibrary-djay`) produce [`model::LibrarySnapshot`]s;
//! the engine ([`sync`]) compares them against the last verified baseline and
//! produces a [`plan::Plan`] of minimal, idempotent, capability-checked
//! operations. Applying a plan is the adapters' job.

pub mod compat;
pub mod cue;
pub mod digest;
pub mod matching;
pub mod merge;
pub mod model;
pub mod paths;
pub mod plan;
pub mod sync;

pub use model::{LibrarySnapshot, Side};

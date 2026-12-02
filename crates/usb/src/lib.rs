//! USB export: convert a OneLibrary stick (as djay Pro writes it) in place so
//! that players which only read the legacy Device Library (e.g. XDJ-RR) can
//! use it too.
//!
//! The conversion writes exactly two files, `PIONEER/rekordbox/export.pdb` and
//! (when absent or previously written by TwoLibrary) `exportExt.pdb`, plus
//! TwoLibrary's own manifest. Audio, ANLZ analysis files, artwork and the
//! OneLibrary database are reused in place and never modified.

pub mod apply;
pub mod convert;
pub mod plan;
pub mod stick;
pub mod testkit;
pub mod verify;

pub use apply::{apply, recover, ApplyError, ApplyReport, FaultPoint, RecoveryOutcome};
pub use plan::{plan_onelibrary_to_legacy, ExistingPolicy, PlanError, PlanOptions, UsbPlan};
pub use stick::Stick;
pub use verify::{verify_stick, StickVerification};

pub const GENERATOR: &str = concat!("TwoLibrary ", env!("CARGO_PKG_VERSION"));

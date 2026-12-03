//! TwoLibrary orchestration, shared by the `twolibrary` CLI and the native
//! apps (through `twolibrary-bridge`).
//!
//! Everything here composes the lower crates: discover libraries, read
//! snapshots, reconcile, plan, apply through the capability-gated adapters,
//! advance baselines, and drive the USB converter. Nothing in this crate talks
//! to a network.

pub mod browse;
pub mod config;
pub mod demo;
pub mod diagnostics;
pub mod doctor;
pub mod keys;
pub mod switch;
pub mod sync;
pub mod usb;

pub use config::{Config, Paths};

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("{0}")]
    Config(String),
    #[error("Performance Lock is on: no database writes, USB changes or heavy scans until it is turned off")]
    PerformanceLock,
    #[error("{0}")]
    Blocked(String),
    #[error(transparent)]
    State(#[from] twolibrary_state::StateError),
    #[error(transparent)]
    Rekordbox(#[from] twolibrary_rekordbox::reader::RbError),
    #[error(transparent)]
    Djay(#[from] twolibrary_djay::library::DjayError),
    #[error(transparent)]
    RbWrite(#[from] twolibrary_rekordbox::writer::RbWriteError),
    #[error(transparent)]
    DjayWrite(#[from] twolibrary_djay::writer::WriteError),
    #[error(transparent)]
    Txn(#[from] twolibrary_platform::txn::TxnError),
    #[error(transparent)]
    UsbPlan(#[from] twolibrary_usb::PlanError),
    #[error(transparent)]
    UsbApply(#[from] twolibrary_usb::ApplyError),
    #[error(transparent)]
    Registry(#[from] twolibrary_core::compat::RegistryError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, AppError>;

//! Platform services. Everything that differs between macOS and Windows, or
//! that touches the filesystem durably, lives here.

pub mod apps;
pub mod fsio;
pub mod lock;
pub mod process;
pub mod sqlite;
pub mod txn;
pub mod volume;
pub mod watch;

use std::path::PathBuf;

/// `macos-aarch64`, `windows-x86_64`, `linux-x86_64`, ...
pub fn platform_id() -> String {
    let os = match std::env::consts::OS {
        "macos" => "macos",
        "windows" => "windows",
        o => o,
    };
    format!("{os}-{}", std::env::consts::ARCH)
}

/// TwoLibrary's own data directory (state database, backups, logs).
/// `~/Library/Application Support/TwoLibrary` on macOS,
/// `%LOCALAPPDATA%\TwoLibrary` on Windows. `TWOLIBRARY_HOME` overrides it
/// (used by tests and portable setups).
pub fn data_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("TWOLIBRARY_HOME") {
        return PathBuf::from(p);
    }
    dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join("TwoLibrary")
}

pub fn home_dir() -> Option<PathBuf> {
    dirs::home_dir()
}

//! djay Pro adapter.
//!
//! Algoriddim documents that direct third-party writes to the Media Library
//! are not a supported workflow. TwoLibrary therefore reads djay libraries
//! freely (read-only, never checkpointing) but writes only through
//! capabilities validated for an exact djay build — currently none.

pub mod index;
pub mod library;
pub mod synth;
pub mod tsaf;
pub mod writer;

use std::path::Path;
use twolibrary_core::model::SourceInfo;

/// Identify the library and the installed app. The schema fingerprint is
/// filled in by [`library::read`].
pub fn source_info(db: &Path) -> SourceInfo {
    let install = twolibrary_platform::apps::find_djay().into_iter().next();
    let canonical = db.canonicalize().unwrap_or_else(|_| db.to_path_buf());
    SourceInfo {
        app: "djay".into(),
        app_version: install.as_ref().and_then(|i| i.version.clone()),
        app_build: install.as_ref().and_then(|i| i.build.clone()),
        platform: twolibrary_platform::platform_id(),
        schema_fingerprint: String::new(),
        db_path: canonical.to_string_lossy().into_owned(),
        instance_id: twolibrary_core::digest::sha256_hex(canonical.to_string_lossy().as_bytes())
            [..16]
            .to_string(),
    }
}

/// Read a library from disk (read-only, one consistent transaction).
pub fn read_library(db: &Path) -> Result<library::DjayRead, library::DjayError> {
    library::read_path(db, source_info(db))
}

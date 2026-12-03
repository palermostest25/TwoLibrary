//! rekordbox adapter.
//!
//! `master.db` is a SQLCipher 4 database in rekordbox 6 and 7. The passphrase
//! is not part of TwoLibrary; the user supplies it (environment variable
//! `TWOLIBRARY_REKORDBOX_KEY` or a key file chosen in settings). Plain SQLite
//! libraries (test fixtures, decrypted copies) open without one.

pub mod reader;
pub mod schema;
pub mod synth;
pub mod writer;
pub mod xml;

use std::path::Path;
use twolibrary_core::model::{LibrarySnapshot, SourceInfo};
use twolibrary_platform::sqlite::{is_plain_sqlite, open_read_only, Passphrase};

pub fn source_info(db: &Path) -> SourceInfo {
    let install = twolibrary_platform::apps::find_rekordbox()
        .into_iter()
        .last();
    let canonical = db.canonicalize().unwrap_or_else(|_| db.to_path_buf());
    SourceInfo {
        app: "rekordbox".into(),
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

/// The passphrase to use for `db`: none for plain SQLite, otherwise the
/// user-supplied one.
pub fn key_for(db: &Path, configured: Option<&Passphrase>) -> Result<Option<Passphrase>, String> {
    match is_plain_sqlite(db) {
        Ok(true) => Ok(None),
        Ok(false) => Ok(Some(
            configured
                .cloned()
                .or_else(|| {
                    std::env::var("TWOLIBRARY_REKORDBOX_KEY")
                        .ok()
                        .filter(|v| !v.is_empty())
                        .map(Passphrase)
                })
                .unwrap_or_else(|| {
                    Passphrase(twolibrary_platform::known_keys::REKORDBOX_MASTER_DB.into())
                }),
        )),
        Err(e) => Err(e.to_string()),
    }
}

pub fn read_library(
    db: &Path,
    key: Option<&Passphrase>,
) -> Result<LibrarySnapshot, reader::RbError> {
    let conn = open_read_only(db, key)?;
    reader::read(&conn, source_info(db))
}

//! OneLibrary (`PIONEER/rekordbox/exportLibrary.db`).
//!
//! The database is SQLCipher 4 with default parameters and a string
//! passphrase (see the OneLibrary reverse-engineering notes by v1vendi). The
//! passphrase is **not** shipped with TwoLibrary; the user supplies it.
//!
//! Reading never touches the stick's files through SQLite: the db/-wal/-shm
//! set is copied byte-for-byte into a private directory first, so a WAL left
//! behind by the exporter is honoured without being checkpointed or
//! truncated on the stick.

pub mod reader;
pub mod schema;
pub mod synth;

pub use reader::{read, OlPlaylist, OlTrack, OneLibrary, ReadError};

/// File name inside `PIONEER/rekordbox/`.
pub const DB_FILE: &str = "exportLibrary.db";

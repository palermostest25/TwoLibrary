//! Layout of a Pioneer stick and TwoLibrary's bookkeeping files on it.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize)]
pub struct Stick {
    pub root: PathBuf,
    /// `PIONEER` or `.PIONEER`.
    pub pioneer: String,
}

pub const MANIFEST: &str = ".twolibrary-manifest.json";
pub const JOURNAL: &str = ".twolibrary-journal.json";
pub const STAGING: &str = ".twolibrary-staging";
pub const BACKUPS: &str = ".twolibrary-backup";

impl Stick {
    /// Find the library folder on a mounted volume. Prefers the folder that
    /// holds a OneLibrary database.
    pub fn detect(root: &Path) -> Option<Stick> {
        let mut found = None;
        for dir in ["PIONEER", ".PIONEER"] {
            let rb = root.join(dir).join("rekordbox");
            if rb.join(twolibrary_usb_onelibrary::DB_FILE).is_file() {
                return Some(Stick {
                    root: root.to_path_buf(),
                    pioneer: dir.into(),
                });
            }
            if rb.is_dir() && found.is_none() {
                found = Some(Stick {
                    root: root.to_path_buf(),
                    pioneer: dir.into(),
                });
            }
        }
        found
    }

    pub fn pioneer_dir(&self) -> PathBuf {
        self.root.join(&self.pioneer)
    }
    pub fn rekordbox_dir(&self) -> PathBuf {
        self.pioneer_dir().join("rekordbox")
    }
    pub fn export_pdb(&self) -> PathBuf {
        self.rekordbox_dir().join("export.pdb")
    }
    pub fn export_ext_pdb(&self) -> PathBuf {
        self.rekordbox_dir().join("exportExt.pdb")
    }
    pub fn onelibrary_db(&self) -> PathBuf {
        self.rekordbox_dir()
            .join(twolibrary_usb_onelibrary::DB_FILE)
    }
    pub fn manifest(&self) -> PathBuf {
        self.rekordbox_dir().join(MANIFEST)
    }
    pub fn journal(&self) -> PathBuf {
        self.rekordbox_dir().join(JOURNAL)
    }
    pub fn staging(&self) -> PathBuf {
        self.rekordbox_dir().join(STAGING)
    }
    pub fn backups(&self) -> PathBuf {
        self.rekordbox_dir().join(BACKUPS)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileState {
    pub size: u64,
    pub sha256: String,
}

pub fn file_state(p: &Path) -> std::io::Result<Option<FileState>> {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.file_type().is_file() => Ok(Some(FileState {
            size: m.len(),
            sha256: twolibrary_platform::fsio::sha256_file(p)?,
        })),
        Ok(_) => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("{} is not a regular file", p.display()),
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Written next to the generated files after a verified conversion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub generator: String,
    pub plan_id: String,
    pub created_at: String,
    /// Digest of the OneLibrary files the output was generated from.
    pub source_file_digest: String,
    pub source_logical_digest: String,
    pub export_pdb: FileState,
    pub export_ext_pdb: Option<FileState>,
    pub tracks: usize,
    pub playlists: usize,
}

pub fn read_manifest(stick: &Stick) -> Option<Manifest> {
    let text = std::fs::read_to_string(stick.manifest()).ok()?;
    serde_json::from_str(&text).ok()
}

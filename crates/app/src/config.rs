//! User configuration, stored as settings in the state database.

use crate::{AppError, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use twolibrary_core::model::Side;
use twolibrary_core::plan::Direction;
use twolibrary_core::sync::SyncOptions;
use twolibrary_state::Store;
use uuid::Uuid;

/// Where TwoLibrary keeps its own files.
#[derive(Debug, Clone, Serialize)]
pub struct Paths {
    pub data: PathBuf,
}

impl Paths {
    pub fn new(data: PathBuf) -> Self {
        Paths { data }
    }
    pub fn default_location() -> Self {
        Paths {
            data: twolibrary_platform::data_dir(),
        }
    }
    pub fn state_db(&self) -> PathBuf {
        self.data.join("state.db")
    }
    pub fn backups(&self, side: &str) -> PathBuf {
        self.data.join("backups").join(side)
    }
    pub fn journal_dir(&self) -> PathBuf {
        self.data.join("journal")
    }
    pub fn keys_dir(&self) -> PathBuf {
        self.data.join("keys")
    }
    pub fn agent_lock(&self) -> PathBuf {
        self.data.join("agent.lock")
    }
    pub fn logs(&self) -> PathBuf {
        self.data.join("logs")
    }
    pub fn open_store(&self) -> Result<Store> {
        std::fs::create_dir_all(&self.data)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.data, std::fs::Permissions::from_mode(0o700));
        }
        Ok(Store::open(&self.state_db())?)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct Config {
    /// Explicitly selected rekordbox `master.db`.
    pub rekordbox_db: Option<PathBuf>,
    /// Explicitly selected djay `MediaLibrary.db`.
    pub djay_db: Option<PathBuf>,
    /// Sync automatically after an app quits (only validated capabilities).
    pub auto_sync: bool,
    /// Direction for cues and loops (and for playlists unless
    /// `playlist_direction` is set).
    pub direction: Direction,
    /// Direction for playlists; `None` follows `direction`.
    #[serde(default)]
    pub playlist_direction: Option<Direction>,
    /// Which app wins where cues differ and were never synced (both ways).
    #[serde(default)]
    pub initial_cues: Option<Side>,
    /// Which app wins where playlists differ and were never synced.
    #[serde(default)]
    pub initial_playlists: Option<Side>,
    /// With no playlist winner: combine both apps' tracks instead of asking.
    #[serde(default)]
    pub merge_playlists: bool,
    pub excluded_playlists: BTreeSet<Uuid>,
    pub create_missing_playlists: bool,
    pub performance_lock: bool,
    /// Writes need explicit consent after a verified backup was made.
    pub writes_consented: bool,
    /// Testing mode: allow every write path TwoLibrary implements for the
    /// detected app builds, even though no build is validated in the
    /// compatibility registry. Writes still need an explicit apply (or
    /// opt-in auto-sync), the target app closed, a verified backup and a
    /// journal. On by default in 0.x test builds.
    #[serde(default = "default_true")]
    pub experimental_writes: bool,
    /// Pair tracks automatically when title, artist and length agree and the
    /// pair is unique on both sides (for libraries whose files live in
    /// different places in each app).
    #[serde(default = "default_true")]
    pub match_by_metadata: bool,
    /// Backups older than this many days are pruned (pinned ones are kept).
    pub backup_retention_days: u32,
    pub start_at_login: bool,
}

fn default_true() -> bool {
    true
}

impl Config {
    /// May plans be written at all (explicit consent or testing mode)?
    pub fn writes_allowed(&self) -> bool {
        self.writes_consented || self.experimental_writes
    }

    pub fn load(store: &Store) -> Result<Config> {
        let mut c = store.get_setting::<Config>("config")?.unwrap_or(Config {
            backup_retention_days: 30,
            match_by_metadata: true,
            ..Default::default()
        });
        // No longer settings: writes happen only when the user presses Sync
        // (or turns on automatic sync), always after a verified backup; and
        // a playlist in one app is always offered to the other.
        c.experimental_writes = true;
        c.create_missing_playlists = true;
        Ok(c)
    }
    pub fn save(&self, store: &Store) -> Result<()> {
        Ok(store.set_setting("config", self)?)
    }
    pub fn playlist_direction(&self) -> Direction {
        self.playlist_direction.unwrap_or(self.direction)
    }

    pub fn sync_options(&self) -> SyncOptions {
        // One-way sync: the source app wins the first comparison too.
        let source = |d: Direction| match d {
            Direction::RekordboxToDjay => Some(Side::Rekordbox),
            Direction::DjayToRekordbox => Some(Side::Djay),
            Direction::Both => None,
        };
        let pdir = self.playlist_direction();
        let playlist_source = source(pdir).or(self.initial_playlists);
        SyncOptions {
            direction: self.direction,
            initial_source_cues: source(self.direction).or(self.initial_cues),
            initial_source_playlists: playlist_source,
            excluded_playlists: self.excluded_playlists.clone(),
            create_missing_playlists: self.create_missing_playlists,
            playlist_direction: Some(pdir),
            merge_playlists: playlist_source.is_none() && self.merge_playlists,
            decisions: Default::default(),
        }
    }
    pub fn rekordbox_db_or_err(&self) -> Result<&Path> {
        self.rekordbox_db.as_deref().ok_or_else(|| {
            AppError::Config(
                "No rekordbox library found — choose it on the Home page (the USB Converter works without it).".into(),
            )
        })
    }
    pub fn djay_db_or_err(&self) -> Result<&Path> {
        self.djay_db.as_deref().ok_or_else(|| {
            AppError::Config(
                "No djay library found — choose it on the Home page (the USB Converter works without it).".into(),
            )
        })
    }
    pub fn check_lock(&self) -> Result<()> {
        if self.performance_lock {
            Err(AppError::PerformanceLock)
        } else {
            Ok(())
        }
    }
}

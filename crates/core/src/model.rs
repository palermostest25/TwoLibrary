//! Vendor-neutral library model.
//!
//! A [`LibrarySnapshot`] is what an adapter read from one committed state of a
//! native database. Native identifiers are kept verbatim; TwoLibrary's own
//! canonical identifiers live in the state database, never in a vendor file.

use crate::cue::Cue;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// The two desktop applications TwoLibrary keeps in step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Rekordbox,
    Djay,
}

impl Side {
    pub fn other(self) -> Side {
        match self {
            Side::Rekordbox => Side::Djay,
            Side::Djay => Side::Rekordbox,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Side::Rekordbox => "rekordbox",
            Side::Djay => "djay",
        }
    }
    pub fn display_name(self) -> &'static str {
        match self {
            Side::Rekordbox => "rekordbox",
            Side::Djay => "djay Pro",
        }
    }
    pub const BOTH: [Side; 2] = [Side::Rekordbox, Side::Djay];
}

impl fmt::Display for Side {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Identity of the application build a snapshot was read from. Every field
/// participates in the compatibility check; nothing is matched by wildcard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SourceInfo {
    /// `rekordbox` or `djay`.
    pub app: String,
    /// Marketing version, e.g. `7.2.19`. `None` when it could not be read.
    pub app_version: Option<String>,
    /// Build number where the platform exposes one.
    pub app_build: Option<String>,
    /// `macos-aarch64`, `windows-x86_64`, ...
    pub platform: String,
    /// Digest of the table/column layout (names and declared types only, no
    /// user data). Two libraries with identical schema have identical digests.
    pub schema_fingerprint: String,
    /// Absolute path of the native database file.
    pub db_path: String,
    /// Stable identifier of this library instance (hash of canonical path plus
    /// the database's own identifier where one exists).
    pub instance_id: String,
}

/// Whether the snapshot reflects the whole library. An unavailable library is
/// *not* an empty one: the engine never derives deletions from a snapshot that
/// is not [`Availability::Complete`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Availability {
    Complete,
    /// Some records could not be decoded; the listed ones are absent.
    Partial,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Track {
    /// Native primary key, verbatim (`djmdContent.ID`, djay item key, ...).
    pub native_id: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_ms: Option<u64>,
    pub file_size: Option<u64>,
    /// Location as the app stores it (path, `file://` URL, provider URI).
    pub location_raw: Option<String>,
    /// Normalised local path when the location is a local file.
    pub local_path: Option<String>,
    /// Streaming/provider items are matched for reference only.
    pub is_streaming: bool,
    /// Opaque reference to native analysis (ANLZ path, analysis record key).
    /// Recorded so that verification can prove it did not change.
    pub analysis_ref: Option<String>,
    /// The app marked this record deleted (soft delete).
    pub deleted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaylistKind {
    Folder,
    Static,
    Smart,
    /// Anything the adapter could not classify. Always read-only.
    Other,
}

/// One occurrence of a track in a playlist. Playlists are ordered lists with
/// possible repeats, never sets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistEntry {
    /// Native identifier of this occurrence (`djmdSongPlaylist.ID`, djay
    /// playlist item UUID). Empty when the format has none.
    pub occurrence_id: String,
    pub track_native_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Playlist {
    pub native_id: String,
    /// `None` for top level.
    pub parent_native_id: Option<String>,
    pub kind: PlaylistKind,
    pub name: String,
    /// Sibling order as stored natively.
    pub sort_index: i64,
    pub entries: Vec<PlaylistEntry>,
    /// Why the adapter treats this playlist as read-only, if it does.
    pub read_only_reason: Option<String>,
}

impl Playlist {
    pub fn is_writable(&self) -> bool {
        self.read_only_reason.is_none()
            && matches!(self.kind, PlaylistKind::Static | PlaylistKind::Folder)
    }
}

/// The native playlist browser can have a different membership from the
/// underlying record store. Keep the records for recovery, never as deletions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistIndex {
    pub problem: Option<String>,
    pub unlisted: std::collections::BTreeSet<String>,
    pub inconsistent: std::collections::BTreeSet<String>,
    /// Track native IDs that exist in auxiliary records (titleID / location /
    /// userData) without a collection record (`mediaItems`), so playlist rows
    /// pointing at them render blank in djay Pro until materialized.
    #[serde(default)]
    pub missing_media_items: std::collections::BTreeSet<String>,
    /// Listed playlists whose items lack `mediaItems` rows, missing track
    /// edges (`mediaItemPlaylistItemMediaItem`), or missing root `childUUIDs`
    /// entries, causing blank rows or lost items on view rebuild.
    #[serde(default)]
    pub incomplete_playlists: std::collections::BTreeSet<String>,
    /// `mediaItems` native IDs whose `NSOrderedSet` collection fields
    /// (`artistUUIDs`, `genreUUIDs`, `albumArtistUUIDs`) were encoded with a
    /// wrong TSAF tag (such as v0.6.0's `NSSet` `0x0b`), which crashes djay
    /// Pro 6's search indexer until rewritten as `0x0c`.
    #[serde(default)]
    pub repairable_media_items: std::collections::BTreeSet<String>,
    /// `mediaItems` native IDs in a bookmark-using djay library whose
    /// `localMediaItemLocations` record has a `file://` URI without either a
    /// macOS `urlBookmarkData` or a `third-party:rekordbox:` URI.
    #[serde(default)]
    pub unlinked_local_tracks: std::collections::BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibrarySnapshot {
    pub side: Side,
    pub source: SourceInfo,
    pub availability: Availability,
    /// Digest over the normalised content of this snapshot.
    pub revision_digest: String,
    pub tracks: BTreeMap<String, Track>,
    /// Cues by track native id. Absent key = the adapter has no cue record for
    /// the track (distinct from an empty list when cue support is unknown).
    pub cues: BTreeMap<String, Vec<Cue>>,
    pub playlists: BTreeMap<String, Playlist>,
    #[serde(default)]
    pub playlist_index: Option<PlaylistIndex>,
    /// Human-readable notes about anything skipped while reading.
    pub warnings: Vec<String>,
}

impl LibrarySnapshot {
    pub fn empty(side: Side, source: SourceInfo) -> Self {
        LibrarySnapshot {
            side,
            source,
            availability: Availability::Complete,
            revision_digest: String::new(),
            tracks: BTreeMap::new(),
            cues: BTreeMap::new(),
            playlists: BTreeMap::new(),
            playlist_index: None,
            warnings: Vec::new(),
        }
    }

    /// Recompute [`LibrarySnapshot::revision_digest`] from content.
    pub fn seal(&mut self) {
        self.revision_digest = crate::digest::snapshot_digest(self);
    }

    pub fn listed(&self, id: &str) -> bool {
        self.playlist_index
            .as_ref()
            .is_none_or(|i| i.problem.is_none() && !i.unlisted.contains(id))
    }

    pub fn live_tracks(&self) -> impl Iterator<Item = &Track> {
        self.tracks.values().filter(|t| !t.deleted)
    }

    /// Path from the root to this playlist, by name. Used for display and as
    /// a weak hint only; same-named lists are never conflated.
    pub fn playlist_path(&self, native_id: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut cur = self.playlists.get(native_id);
        let mut guard = 0;
        while let Some(p) = cur {
            out.push(p.name.clone());
            guard += 1;
            if guard > 256 {
                break;
            }
            cur = p
                .parent_native_id
                .as_deref()
                .and_then(|id| self.playlists.get(id));
        }
        out.reverse();
        out
    }
}

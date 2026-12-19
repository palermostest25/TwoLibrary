//! Operation plans.
//!
//! A plan is computed from two snapshots and a baseline. It is fully
//! determined by its inputs, contains exact expected pre-states for every
//! operation (so an apply against a changed target refuses), and can be
//! displayed, stored and applied later. Computing a plan never touches a live
//! database.

use crate::compat::Capability;
use crate::cue::{Cue, CueSlotKey};
use crate::model::{PlaylistKind, Side};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    #[default]
    Both,
    RekordboxToDjay,
    DjayToRekordbox,
    Off,
}

impl Direction {
    /// May changes made on `from` be written into the other app?
    pub fn allows_from(self, from: Side) -> bool {
        match self {
            Direction::Both => true,
            Direction::RekordboxToDjay => from == Side::Rekordbox,
            Direction::DjayToRekordbox => from == Side::Djay,
            Direction::Off => false,
        }
    }

    /// For one-way sync, the authoritative source side.
    pub fn source_side(self) -> Option<Side> {
        match self {
            Direction::RekordboxToDjay => Some(Side::Rekordbox),
            Direction::DjayToRekordbox => Some(Side::Djay),
            Direction::Both | Direction::Off => None,
        }
    }
}

/// What a plan entry refers to.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EntityRef {
    TrackCue { track: Uuid, slot: CueSlotKey },
    Playlist { playlist: Uuid },
    PlaylistEntries { playlist: Uuid },
    Track { track: Uuid },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CueChange {
    pub key: CueSlotKey,
    /// The target's current cue in this slot (precondition).
    pub before: Option<Cue>,
    /// Desired cue in neutral form; `None` removes the cue.
    pub after: Option<Cue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    /// Ensure a local track exists in the target app's collection (`mediaItems`
    /// + location + titleID in djay Pro) so playlists and cues can reference it.
    RegisterTrack {
        canonical: Uuid,
        /// Source native track key on the other side, when known.
        #[serde(default)]
        source_native_id: Option<String>,
        /// Target native key (existing key when materializing a missing
        /// `mediaItems` record, or deterministic 32-hex key for a new track).
        target_native_id: String,
        /// True when the track already existed on this side (e.g. in
        /// `mediaItemTitleIDs`) and only needed its `mediaItems` collection row.
        #[serde(default)]
        materialize_only: bool,
        title: String,
        artist: Option<String>,
        album: Option<String>,
        duration_ms: Option<u64>,
        local_path: Option<String>,
    },
    /// Change some cue slots of one existing track.
    UpdateCues {
        track_native_id: String,
        canonical: Uuid,
        changes: Vec<CueChange>,
    },
    /// Replace the ordered entries of a static playlist.
    SetPlaylistEntries {
        playlist_native_id: String,
        canonical: Uuid,
        /// Track native ids currently in the playlist, in order.
        expected: Vec<String>,
        desired: Vec<String>,
    },
    RenamePlaylist {
        playlist_native_id: String,
        canonical: Uuid,
        expected: String,
        desired: String,
    },
    MovePlaylist {
        playlist_native_id: String,
        canonical: Uuid,
        expected_parent: Option<String>,
        desired_parent: Option<String>,
    },
    CreatePlaylist {
        canonical: Uuid,
        parent_native_id: Option<String>,
        name: String,
        kind: PlaylistKind,
        entries: Vec<String>,
    },
    /// Reconnect an existing, previously synced static playlist to djay's browser.
    RepairPlaylist {
        playlist_native_id: String,
        canonical: Uuid,
        expected_name: String,
        expected_entries: Vec<String>,
    },
    DeletePlaylist {
        playlist_native_id: String,
        canonical: Uuid,
        expected_name: String,
        expected_entries: Vec<String>,
    },
}

impl Action {
    pub fn summary(&self) -> String {
        match self {
            Action::RegisterTrack {
                title,
                artist,
                materialize_only,
                ..
            } => {
                let name = match artist.as_deref().filter(|a| !a.is_empty()) {
                    Some(a) => format!("{a} – {title}"),
                    None => title.clone(),
                };
                if *materialize_only {
                    format!("Add collection entry for {name}")
                } else {
                    format!("Import {name}")
                }
            }
            Action::UpdateCues {
                track_native_id,
                changes,
                ..
            } => {
                let parts: Vec<String> = changes
                    .iter()
                    .map(|c| match (&c.before, &c.after) {
                        (None, Some(_)) => format!("add {}", c.key),
                        (Some(_), None) => format!("remove {}", c.key),
                        _ => format!("update {}", c.key),
                    })
                    .collect();
                format!("track {track_native_id}: {}", parts.join(", "))
            }
            Action::SetPlaylistEntries {
                playlist_native_id,
                expected,
                desired,
                ..
            } => {
                format!(
                    "playlist {playlist_native_id}: {} -> {} entries",
                    expected.len(),
                    desired.len()
                )
            }
            Action::RenamePlaylist {
                expected, desired, ..
            } => format!("rename playlist {expected:?} -> {desired:?}"),
            Action::MovePlaylist {
                playlist_native_id, ..
            } => format!("move playlist {playlist_native_id}"),
            Action::CreatePlaylist {
                name,
                entries,
                kind,
                ..
            } => {
                format!(
                    "create {} {name:?} with {} entries",
                    if *kind == PlaylistKind::Folder {
                        "folder"
                    } else {
                        "playlist"
                    },
                    entries.len()
                )
            }
            Action::RepairPlaylist {
                expected_name,
                expected_entries,
                ..
            } => format!(
                "Reconnect {expected_name:?} in djay Pro · {} tracks",
                expected_entries.len()
            ),
            Action::DeletePlaylist { expected_name, .. } => {
                format!("delete playlist {expected_name:?}")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Op {
    pub op_id: String,
    pub target: Side,
    pub requires: Vec<Capability>,
    pub action: Action,
    /// Ops that must be applied first (e.g. create parent folder).
    pub depends_on: Vec<String>,
    pub reason: String,
    /// Human-readable description using track/playlist titles when available.
    #[serde(default)]
    pub label: String,
}

impl Op {
    pub fn display_summary(&self) -> String {
        if !self.label.is_empty() {
            self.label.clone()
        } else {
            self.action.summary()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Conflict {
    pub conflict_id: String,
    pub entity: EntityRef,
    pub description: String,
    pub base: serde_json::Value,
    pub rekordbox: serde_json::Value,
    pub djay: serde_json::Value,
    /// The entity has no baseline yet (first comparison): it is settled by
    /// choosing an initial source for the plan, not one by one.
    #[serde(default)]
    pub initial: bool,
    /// What is in conflict, for people: "Artist – Title · hot cue A".
    #[serde(default)]
    pub label: String,
    /// Each app's version, for people: "1:23.4, “Drop”", "34 tracks".
    #[serde(default)]
    pub rekordbox_text: String,
    #[serde(default)]
    pub djay_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blocked {
    pub entity: EntityRef,
    pub target: Side,
    pub reason: String,
    pub missing: Vec<Capability>,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub plan_id: String,
    pub direction: Direction,
    /// Revision digests of the snapshots this plan was computed from.
    pub source_revisions: BTreeMap<Side, String>,
    pub ops: Vec<Op>,
    pub conflicts: Vec<Conflict>,
    pub blocked: Vec<Blocked>,
    /// Changes held because the chosen sync direction excludes them.
    pub held: Vec<Blocked>,
    /// Notes for the preview (pairings made, initial differences, ...).
    pub notes: Vec<String>,
}

impl Plan {
    pub fn is_noop(&self) -> bool {
        self.ops.is_empty()
    }
    pub fn ops_for(&self, side: Side) -> impl Iterator<Item = &Op> {
        self.ops.iter().filter(move |o| o.target == side)
    }
    /// Recompute the content-derived identifier.
    pub fn seal(&mut self) {
        self.plan_id = String::new();
        let d = crate::digest::json_digest(self);
        self.plan_id = d[..16].to_string();
    }
}

//! Reading a djay `MediaLibrary.db` (YapDatabase on SQLite, TSAF values) into
//! the vendor-neutral model.
//!
//! Collections and classes used (observed in djay Pro 5 records published by
//! djay-connect and setlist-sync; **hypotheses for djay Pro 6** until the
//! real-app validation in `docs/COMPATIBILITY.md` is recorded):
//!
//! | collection | class | fields used |
//! |---|---|---|
//! | `mediaItemTitleIDs` | `ADCMediaItemTitleID` | `title`, `artist`, `duration` |
//! | `localMediaItemLocations`, `mediaItemLocations`, `globalMediaItemLocations` | `ADCMediaItemLocation` | `sourceURIs` |
//! | `mediaItemPlaylists` | `ADCMediaItemPlaylist` | `uuid`, `name`, `parentUUID`, `type`, `itemUUIDs` |
//! | `mediaItemPlaylistItems` | `ADCMediaItemPlaylistItem` | `uuid`, `playlistUUID`, `mediaItemUUID` |
//! | `mediaItemUserData` | `ADCMediaItemUserData` | `cuePoints` (`ADCCuePoint`: `time`, `endTime`, `comment`, `number`, `colorIndex`) |

use crate::tsaf::{self, Object, Value};
use rusqlite::Connection;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use twolibrary_core::cue::{Cue, CueColor, CueKind};
use twolibrary_core::model::{
    Availability, LibrarySnapshot, Playlist, PlaylistEntry, PlaylistKind, Side, SourceInfo, Track,
};
use twolibrary_core::paths::normalize_location;
use twolibrary_platform::sqlite::{has_table, schema_fingerprint, table_columns, DbError};

pub const TITLE_IDS: &str = "mediaItemTitleIDs";
pub const LOCATIONS: [&str; 3] = [
    "localMediaItemLocations",
    "mediaItemLocations",
    "globalMediaItemLocations",
];
pub const ANALYZED: &str = "mediaItemAnalyzedData";
pub const PLAYLISTS: &str = "mediaItemPlaylists";
pub const PLAYLIST_ITEMS: &str = "mediaItemPlaylistItems";
pub const USER_DATA: &str = "mediaItemUserData";

pub const PLAYLIST_FIELDS: [&str; 5] = ["uuid", "name", "parentUUID", "type", "itemUUIDs"];
pub const ITEM_FIELDS: [&str; 3] = ["uuid", "playlistUUID", "mediaItemUUID"];
pub const CUE_FIELDS: [&str; 5] = ["time", "endTime", "comment", "number", "colorIndex"];

#[derive(Debug, thiserror::Error)]
pub enum DjayError {
    #[error("not a djay library: {0}")]
    NotALibrary(String),
    #[error(transparent)]
    Db(#[from] DbError),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
}

/// Per-record facts the writer needs.
#[derive(Debug, Clone, Default, Serialize)]
pub struct RecordFacts {
    /// Track keys whose user-data record exists and re-encodes byte-exactly.
    pub editable_user_data: BTreeSet<String>,
    pub user_data_present: BTreeSet<String>,
    /// Playlist uuid -> raw parentUUID (may reference a root container).
    pub raw_parent: BTreeMap<String, String>,
    /// YapDatabase extensions registered in `yap2` (views, indexes, ...).
    pub extensions: Vec<String>,
    pub yap_snapshot: Option<i64>,
    pub records_undecodable: usize,
}

pub struct DjayRead {
    pub snapshot: LibrarySnapshot,
    pub facts: RecordFacts,
}

fn rows(conn: &Connection, collection: &str) -> rusqlite::Result<Vec<(String, Vec<u8>)>> {
    conn.prepare("SELECT key, data FROM database2 WHERE collection = ?1")?
        .query_map([collection], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<Vec<u8>>>(1)?.unwrap_or_default(),
            ))
        })?
        .collect()
}

pub fn validate_schema(conn: &Connection) -> Result<(), DjayError> {
    if !has_table(conn, "database2")? {
        return Err(DjayError::NotALibrary(
            "no database2 table (not a YapDatabase store)".into(),
        ));
    }
    let cols = table_columns(conn, "database2")?;
    for c in ["rowid", "collection", "key", "data", "metadata"] {
        if !cols.iter().any(|x| x == c) {
            return Err(DjayError::NotALibrary(format!(
                "database2 lacks column {c}"
            )));
        }
    }
    Ok(())
}

/// Convert an `ADCCuePoint` into the neutral model. `None` for shapes this
/// adapter does not understand.
pub fn cue_from_object(o: &Object) -> Option<Cue> {
    if o.class != "ADCCuePoint" {
        return None;
    }
    let time = o.get("time")?.as_f64()?;
    let end = o.get("endTime").and_then(|v| v.as_f64()).unwrap_or(-1.0);
    let number = o.get("number")?.as_int()?;
    if !(0..=255).contains(&number) || !time.is_finite() {
        return None;
    }
    let mut native = BTreeMap::new();
    for (k, v) in &o.fields {
        let known = k.as_deref().is_some_and(|k| CUE_FIELDS.contains(&k));
        if !known {
            native.insert(
                format!("djay.{}", k.as_deref().unwrap_or("_")),
                format!("{v:?}"),
            );
        }
    }
    let is_loop = end >= 0.0 && end > time;
    Some(Cue {
        kind: if is_loop {
            CueKind::HotLoop
        } else {
            CueKind::HotCue
        },
        slot: Some(number as u8),
        start_us: (time * 1e6).round() as i64,
        end_us: is_loop.then(|| (end * 1e6).round() as i64),
        label: o.str("comment").map(String::from).filter(|s| !s.is_empty()),
        color: o
            .get("colorIndex")
            .and_then(|v| v.as_int())
            .map(|i| CueColor {
                palette: "djay.colorIndex".into(),
                value: i,
                rgb: None,
            }),
        source_key: None,
        native,
    })
}

pub fn cues_of(doc: &tsaf::Document) -> Option<Vec<Cue>> {
    let root = doc.root.as_object()?;
    if root.class != "ADCMediaItemUserData" {
        return None;
    }
    match root.get("cuePoints") {
        None => Some(vec![]),
        Some(v) => v
            .as_items()?
            .iter()
            .map(|c| c.as_object().and_then(cue_from_object))
            .collect(),
    }
}

fn first_file_url(o: &Object) -> (Option<String>, bool) {
    let mut provider = false;
    if let Some(items) = o.get("sourceURIs").and_then(|v| v.as_items()) {
        for u in items {
            if let Some(s) = u.as_str() {
                if s.to_ascii_lowercase().starts_with("file:") {
                    return (Some(s.to_string()), false);
                }
                provider = true;
            }
        }
    }
    (None, provider)
}

pub fn read(conn: &Connection, mut source: SourceInfo) -> Result<DjayRead, DjayError> {
    validate_schema(conn)?;
    let tx = conn.unchecked_transaction()?; // one consistent committed state
    source.schema_fingerprint = schema_fingerprint(conn)?;
    let mut snap = LibrarySnapshot::empty(Side::Djay, source);
    let mut facts = RecordFacts::default();
    let mut bad = 0usize;
    let mut decode = |coll: &str, key: &str, b: &[u8]| -> Option<tsaf::Document> {
        match tsaf::decode(b) {
            Ok(d) => Some(d),
            Err(e) => {
                bad += 1;
                if bad <= 20 {
                    tracing::warn!("{coll}/{key}: {e}");
                }
                None
            }
        }
    };

    // Tracks
    let mut tracks: BTreeMap<String, Track> = BTreeMap::new();
    for (key, b) in rows(conn, TITLE_IDS)? {
        if let Some(d) = decode(TITLE_IDS, &key, &b) {
            if let Some(o) = d.root.as_object() {
                let t = tracks.entry(key.clone()).or_insert_with(|| Track {
                    native_id: key.clone(),
                    ..Default::default()
                });
                t.title = o.str("title").map(String::from);
                t.artist = o.str("artist").map(String::from);
                t.album = o.str("album").map(String::from);
                t.duration_ms = o
                    .get("duration")
                    .and_then(|v| v.as_f64())
                    .filter(|d| d.is_finite() && *d >= 0.0)
                    .map(|d| (d * 1000.0).round() as u64);
            }
        }
    }
    for coll in LOCATIONS {
        for (key, b) in rows(conn, coll)? {
            let Some(d) = decode(coll, &key, &b) else {
                continue;
            };
            let Some(o) = d.root.as_object() else {
                continue;
            };
            let t = tracks.entry(key.clone()).or_insert_with(|| Track {
                native_id: key.clone(),
                ..Default::default()
            });
            if t.title.is_none() {
                if let Some(tid) = o
                    .get("titleIDs")
                    .and_then(|v| v.as_items())
                    .and_then(|i| i.first())
                    .and_then(|v| v.as_object())
                {
                    t.title = tid.str("title").map(String::from);
                    t.artist = tid.str("artist").map(String::from);
                    t.duration_ms = tid
                        .get("duration")
                        .and_then(|v| v.as_f64())
                        .map(|d| (d * 1000.0).round() as u64);
                }
            }
            let (url, provider) = first_file_url(o);
            if let Some(u) = url {
                if t.location_raw.is_none() || coll == "localMediaItemLocations" {
                    t.local_path = normalize_location(&u);
                    t.location_raw = Some(u);
                    t.is_streaming = false;
                }
            } else if provider && t.location_raw.is_none() {
                t.is_streaming = true;
                t.location_raw = o
                    .get("sourceURIs")
                    .and_then(|v| v.as_items())
                    .and_then(|i| i.first())
                    .and_then(|v| v.as_str())
                    .map(String::from);
            }
        }
    }
    let analyzed: BTreeSet<String> = conn
        .prepare("SELECT key FROM database2 WHERE collection = ?1")?
        .query_map([ANALYZED], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for t in tracks.values_mut() {
        if analyzed.contains(&t.native_id) {
            t.analysis_ref = Some(format!("{ANALYZED}/{}", t.native_id));
        }
        if let Some(p) = &t.local_path {
            if let Ok(m) = std::fs::metadata(p) {
                t.file_size = Some(m.len());
            }
        }
    }

    // Cues
    let mut cues: BTreeMap<String, Vec<Cue>> = tracks.keys().map(|k| (k.clone(), vec![])).collect();
    for (key, b) in rows(conn, USER_DATA)? {
        facts.user_data_present.insert(key.clone());
        let Some(d) = decode(USER_DATA, &key, &b) else {
            cues.remove(&key);
            continue;
        };
        match cues_of(&d) {
            Some(list) => {
                if tsaf::is_canonical(&b) {
                    facts.editable_user_data.insert(key.clone());
                }
                cues.insert(key, list);
            }
            None => {
                snap.warnings.push(format!(
                    "cue record {key} has an unknown shape; its cues are not synced"
                ));
                cues.remove(&key);
            }
        }
    }

    // Playlists
    let mut items: HashMap<String, (String, String, bool)> = HashMap::new(); // uuid -> (playlist, track, canonical)
    for (key, b) in rows(conn, PLAYLIST_ITEMS)? {
        let Some(d) = decode(PLAYLIST_ITEMS, &key, &b) else {
            continue;
        };
        if let Some(o) = d.root.as_object() {
            if let (Some(p), Some(t)) = (o.str("playlistUUID"), o.str("mediaItemUUID")) {
                let known = o
                    .fields
                    .iter()
                    .all(|(k, _)| k.as_deref().is_some_and(|k| ITEM_FIELDS.contains(&k)));
                items.insert(
                    key.clone(),
                    (
                        p.to_string(),
                        t.to_string(),
                        known && tsaf::is_canonical(&b),
                    ),
                );
            }
        }
    }
    let mut raw: Vec<(String, Object, bool)> = Vec::new();
    for (key, b) in rows(conn, PLAYLISTS)? {
        let Some(d) = decode(PLAYLISTS, &key, &b) else {
            continue;
        };
        if let Value::Object(o) = d.root {
            let canonical = tsaf::is_canonical(&b);
            raw.push((key, o, canonical));
        }
    }
    let ids: BTreeSet<String> = raw.iter().map(|(k, _, _)| k.clone()).collect();
    let parents: BTreeSet<String> = raw
        .iter()
        .filter_map(|(_, o, _)| o.str("parentUUID").map(String::from))
        .collect();
    for (i, (key, o, canonical)) in raw.iter().enumerate() {
        let parent_raw = o.str("parentUUID").map(String::from);
        if let Some(p) = &parent_raw {
            facts.raw_parent.insert(key.clone(), p.clone());
        }
        let ty = o.get("type").and_then(|v| v.as_int());
        let mut reason = None;
        let unknown: Vec<String> = o
            .fields
            .iter()
            .filter_map(|(k, _)| k.clone())
            .filter(|k| !PLAYLIST_FIELDS.contains(&k.as_str()))
            .collect();
        if !unknown.is_empty() {
            reason = Some(format!("unknown fields {}", unknown.join(", ")));
        }
        if !canonical {
            reason = Some("record does not re-encode byte-exactly".into());
        }
        let has_children = parents.contains(key);
        let kind = match ty {
            Some(1) => PlaylistKind::Static,
            _ if has_children => {
                reason.get_or_insert_with(|| "folder representation not validated".into());
                PlaylistKind::Folder
            }
            other => {
                reason.get_or_insert_with(|| format!("playlist type {other:?} is not understood"));
                PlaylistKind::Other
            }
        };
        let mut entries = Vec::new();
        if let Some(list) = o.get("itemUUIDs").and_then(|v| v.as_items()) {
            for it in list {
                let Some(u) = it.as_str() else { continue };
                match items.get(u) {
                    Some((p, t, ok)) if p == key => {
                        if !ok {
                            reason.get_or_insert_with(|| {
                                "an entry record has an unknown shape".into()
                            });
                        }
                        entries.push(PlaylistEntry {
                            occurrence_id: u.to_string(),
                            track_native_id: t.clone(),
                        });
                    }
                    _ => {
                        reason.get_or_insert_with(|| {
                            "an entry refers to a missing item record".into()
                        });
                    }
                }
            }
        }
        snap.playlists.insert(
            key.clone(),
            Playlist {
                native_id: key.clone(),
                parent_native_id: parent_raw.filter(|p| ids.contains(p)),
                kind,
                name: o.str("name").unwrap_or_default().to_string(),
                sort_index: i as i64,
                entries,
                read_only_reason: reason,
            },
        );
    }

    // YapDatabase bookkeeping
    if has_table(conn, "yap2")? {
        facts.extensions = conn
            .prepare("SELECT DISTINCT extension FROM yap2 WHERE extension != ''")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        facts.yap_snapshot = conn
            .query_row(
                "SELECT data FROM yap2 WHERE extension = '' AND key = 'snapshot'",
                [],
                |r| r.get::<_, rusqlite::types::Value>(0),
            )
            .ok()
            .and_then(|v| match v {
                rusqlite::types::Value::Integer(i) => Some(i),
                _ => None,
            });
    }
    if !facts.extensions.is_empty() {
        snap.warnings.push(format!(
            "YapDatabase extensions present ({}); TwoLibrary does not update extension tables",
            facts.extensions.join(", ")
        ));
    }
    facts.records_undecodable = bad;
    if bad > 0 {
        snap.availability = Availability::Partial;
        snap.warnings.push(format!(
            "{bad} records could not be decoded and were skipped (library treated as partial)"
        ));
    }
    snap.tracks = tracks;
    snap.cues = cues;
    tx.finish()?;
    snap.seal();
    Ok(DjayRead {
        snapshot: snap,
        facts,
    })
}

/// Read from a path: live library opened read-only.
pub fn read_path(db: &Path, source: SourceInfo) -> Result<DjayRead, DjayError> {
    let conn = twolibrary_platform::sqlite::open_read_only(db, None)?;
    read(&conn, source)
}

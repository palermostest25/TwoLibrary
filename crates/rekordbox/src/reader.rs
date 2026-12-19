//! Reading `master.db` into the neutral model.

use crate::schema::REQUIRED;
use rusqlite::{Connection, Row};
use std::collections::{BTreeMap, BTreeSet};
use twolibrary_core::cue::{Cue, CueColor, CueKind};
use twolibrary_core::model::{
    LibrarySnapshot, Playlist, PlaylistEntry, PlaylistKind, Side, SourceInfo, Track,
};
use twolibrary_core::paths::normalize_location;
use twolibrary_platform::sqlite::{schema_fingerprint, table_columns, DbError};

#[derive(Debug, thiserror::Error)]
pub enum RbError {
    #[error("not a rekordbox library: table {table} lacks column {column}")]
    Schema { table: String, column: String },
    #[error(transparent)]
    Db(#[from] DbError),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
}

/// `djmdCue.Kind` to pad index (A = 0).
///
/// HYPOTHESIS H-RB-1 (unverified, see docs/COMPATIBILITY.md): Kind 0 is a
/// memory cue; hot cues A-C use Kind 1-3 and D-H use Kind 5-9 (Kind 4 is not
/// a pad). Reads use this mapping for display; writes that depend on it stay
/// disabled until a real rekordbox round trip confirms it.
pub fn kind_to_slot(kind: i64) -> Option<u8> {
    match kind {
        1..=3 => Some(kind as u8 - 1),
        5..=9 => Some(kind as u8 - 2),
        _ => None,
    }
}

pub fn slot_to_kind(slot: u8) -> Option<i64> {
    match slot {
        0..=2 => Some(slot as i64 + 1),
        3..=7 => Some(slot as i64 + 2),
        _ => None,
    }
}

fn opt_s(r: &Row, i: usize) -> rusqlite::Result<Option<String>> {
    Ok(match r.get_ref(i)? {
        rusqlite::types::ValueRef::Null => None,
        rusqlite::types::ValueRef::Text(t) => Some(String::from_utf8_lossy(t).into_owned()),
        rusqlite::types::ValueRef::Integer(n) => Some(n.to_string()),
        rusqlite::types::ValueRef::Real(f) => Some(f.to_string()),
        rusqlite::types::ValueRef::Blob(_) => None,
    })
}

fn opt_i(r: &Row, i: usize) -> rusqlite::Result<Option<i64>> {
    Ok(match r.get_ref(i)? {
        rusqlite::types::ValueRef::Integer(n) => Some(n),
        rusqlite::types::ValueRef::Real(f) => Some(f as i64),
        rusqlite::types::ValueRef::Text(t) => std::str::from_utf8(t)
            .ok()
            .and_then(|s| s.trim().parse().ok()),
        _ => None,
    })
}

pub fn validate_schema(conn: &Connection) -> Result<(), RbError> {
    for (t, cols) in REQUIRED {
        let have: BTreeSet<String> = table_columns(conn, t)?.into_iter().collect();
        for c in *cols {
            if !have.contains(*c) {
                return Err(RbError::Schema {
                    table: t.to_string(),
                    column: c.to_string(),
                });
            }
        }
    }
    Ok(())
}

/// Convert a `djmdCue` row (`InMsec, OutMsec, Kind, Color, ColorTableIndex,
/// ActiveLoop, Comment, BeatLoopSize, CueMicrosec, ID`).
fn cue_from_row(r: &Row) -> rusqlite::Result<Option<Cue>> {
    let in_ms = opt_i(r, 0)?.unwrap_or(0);
    let out_ms = opt_i(r, 1)?.unwrap_or(-1);
    let kind = opt_i(r, 2)?.unwrap_or(0);
    let color = opt_i(r, 3)?;
    let cti = opt_i(r, 4)?;
    let mut native = BTreeMap::new();
    native.insert("rekordbox.Kind".into(), kind.to_string());
    for (name, idx) in [
        ("ActiveLoop", 5usize),
        ("BeatLoopSize", 7),
        ("CueMicrosec", 8),
        ("Color", 3),
    ] {
        if let Some(v) = opt_i(r, idx)? {
            native.insert(format!("rekordbox.{name}"), v.to_string());
        }
    }
    let is_loop = out_ms >= 0 && out_ms > in_ms;
    let (ck, slot) = if kind == 0 {
        (
            if is_loop {
                CueKind::MemoryLoop
            } else {
                CueKind::MemoryCue
            },
            None,
        )
    } else {
        match kind_to_slot(kind) {
            Some(s) => (
                if is_loop {
                    CueKind::HotLoop
                } else {
                    CueKind::HotCue
                },
                Some(s),
            ),
            None => return Ok(None),
        }
    };
    Ok(Some(Cue {
        kind: ck,
        slot,
        start_us: in_ms * 1000,
        end_us: is_loop.then_some(out_ms * 1000),
        label: opt_s(r, 6)?.filter(|s| !s.is_empty()),
        color: cti
            .filter(|c| *c > 0)
            .map(|v| CueColor {
                palette: "rekordbox.ColorTableIndex".into(),
                value: v,
                rgb: None,
            })
            .or_else(|| {
                color.filter(|c| *c >= 0).map(|v| CueColor {
                    palette: "rekordbox.Color".into(),
                    value: v,
                    rgb: None,
                })
            }),
        source_key: opt_s(r, 9)?,
        native,
    }))
}

/// Cues of one track in reader order; `None` when a cue cannot be mapped.
pub fn cues_for(conn: &Connection, content: &str) -> Result<Option<Vec<Cue>>, RbError> {
    let mut st = conn.prepare(
        "SELECT InMsec, OutMsec, Kind, Color, ColorTableIndex, ActiveLoop, Comment, BeatLoopSize, CueMicrosec, ID, ContentID \
         FROM djmdCue WHERE ContentID = ?1 AND COALESCE(rb_local_deleted, 0) = 0 ORDER BY Kind, InMsec",
    )?;
    let mut rows = st.query([content])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        match cue_from_row(r)? {
            Some(c) => out.push(c),
            None => return Ok(None),
        }
    }
    Ok(Some(out))
}

pub fn read(conn: &Connection, mut source: SourceInfo) -> Result<LibrarySnapshot, RbError> {
    validate_schema(conn)?;
    let tx = conn.unchecked_transaction()?;
    source.schema_fingerprint = schema_fingerprint(conn)?;
    let mut snap = LibrarySnapshot::empty(Side::Rekordbox, source);

    let has_service_id = table_columns(conn, "djmdContent")?
        .iter()
        .any(|c| c == "ServiceID");
    let query = if has_service_id {
        "SELECT c.ID, c.Title, a.Name, al.Name, c.Length, c.FileSize, c.FolderPath, c.AnalysisDataPath, c.rb_local_deleted, c.ServiceID \
         FROM djmdContent c LEFT JOIN djmdArtist a ON a.ID = c.ArtistID LEFT JOIN djmdAlbum al ON al.ID = c.AlbumID"
    } else {
        "SELECT c.ID, c.Title, a.Name, al.Name, c.Length, c.FileSize, c.FolderPath, c.AnalysisDataPath, c.rb_local_deleted, 0 \
         FROM djmdContent c LEFT JOIN djmdArtist a ON a.ID = c.ArtistID LEFT JOIN djmdAlbum al ON al.ID = c.AlbumID"
    };
    let mut st = conn.prepare(query)?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        let id: String = opt_s(r, 0)?.unwrap_or_default();
        let loc = opt_s(r, 6)?;
        let service_id = opt_i(r, 9)?.unwrap_or(0);
        let is_service_stream = service_id != 0;
        let local = if is_service_stream {
            None
        } else {
            loc.as_deref().and_then(normalize_location)
        };
        snap.tracks.insert(
            id.clone(),
            Track {
                native_id: id,
                title: opt_s(r, 1)?,
                artist: opt_s(r, 2)?,
                album: opt_s(r, 3)?,
                duration_ms: opt_i(r, 4)?.filter(|v| *v >= 0).map(|v| v as u64 * 1000),
                file_size: opt_i(r, 5)?.filter(|v| *v > 0).map(|v| v as u64),
                is_streaming: is_service_stream || (loc.is_some() && local.is_none()),
                local_path: local,
                location_raw: loc,
                analysis_ref: opt_s(r, 7)?.filter(|s| !s.is_empty()),
                deleted: opt_i(r, 8)?.unwrap_or(0) != 0,
            },
        );
    }
    drop(rows);
    drop(st);

    for id in snap.tracks.keys() {
        snap.cues.insert(id.clone(), vec![]);
    }
    let mut st = conn.prepare(
        "SELECT InMsec, OutMsec, Kind, Color, ColorTableIndex, ActiveLoop, Comment, BeatLoopSize, CueMicrosec, ID, ContentID \
         FROM djmdCue WHERE COALESCE(rb_local_deleted, 0) = 0 ORDER BY ContentID, Kind, InMsec",
    )?;
    let mut rows = st.query([])?;
    let mut odd = 0;
    let mut unknown_tracks = BTreeSet::new();
    while let Some(r) = rows.next()? {
        let content = opt_s(r, 10)?.unwrap_or_default();
        match cue_from_row(r)? {
            Some(c) => match snap.cues.get_mut(&content) {
                Some(list) => list.push(c),
                None => {
                    unknown_tracks.insert(content);
                }
            },
            None => {
                odd += 1;
                // A cue we cannot classify: the track's cue set is not fully
                // known, so it is excluded from cue sync.
                snap.cues.remove(&content);
            }
        }
    }
    drop(rows);
    drop(st);
    if odd > 0 {
        snap.warnings.push(format!("{odd} cues have a Kind TwoLibrary does not map; those tracks are excluded from cue sync"));
    }
    if !unknown_tracks.is_empty() {
        snap.warnings.push(format!(
            "{} cue rows refer to missing tracks",
            unknown_tracks.len()
        ));
    }

    let mut st = conn.prepare("SELECT ID, Seq, Name, Attribute, ParentID FROM djmdPlaylist WHERE COALESCE(rb_local_deleted, 0) = 0")?;
    let mut rows = st.query([])?;
    let mut lists = Vec::new();
    while let Some(r) = rows.next()? {
        lists.push((
            opt_s(r, 0)?.unwrap_or_default(),
            opt_i(r, 1)?.unwrap_or(0),
            opt_s(r, 2)?.unwrap_or_default(),
            opt_i(r, 3)?.unwrap_or(-1),
            opt_s(r, 4)?,
        ));
    }
    drop(rows);
    drop(st);
    let ids: BTreeSet<String> = lists.iter().map(|l| l.0.clone()).collect();
    let mut entries: BTreeMap<String, Vec<(i64, String, String)>> = BTreeMap::new();
    let mut st = conn.prepare("SELECT ID, PlaylistID, ContentID, TrackNo FROM djmdSongPlaylist WHERE COALESCE(rb_local_deleted, 0) = 0")?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        entries
            .entry(opt_s(r, 1)?.unwrap_or_default())
            .or_default()
            .push((
                opt_i(r, 3)?.unwrap_or(0),
                opt_s(r, 0)?.unwrap_or_default(),
                opt_s(r, 2)?.unwrap_or_default(),
            ));
    }
    drop(rows);
    drop(st);
    for (id, seq, name, attr, parent) in lists {
        let (kind, reason) = match attr {
            0 => (PlaylistKind::Static, None),
            1 => (PlaylistKind::Folder, None),
            4 => (
                PlaylistKind::Smart,
                Some("smart playlist (read-only)".to_string()),
            ),
            other => (
                PlaylistKind::Other,
                Some(format!("playlist attribute {other} is not understood")),
            ),
        };
        let mut e = entries.remove(&id).unwrap_or_default();
        e.sort_by_key(|x| x.0);
        let mut reason = reason;
        let nos: Vec<i64> = e.iter().map(|x| x.0).collect();
        if nos.windows(2).any(|w| w[0] == w[1]) {
            reason.get_or_insert_with(|| "duplicate track positions in playlist".into());
        }
        snap.playlists.insert(
            id.clone(),
            Playlist {
                native_id: id,
                parent_native_id: parent.filter(|p| p != "root" && ids.contains(p)),
                kind,
                name,
                sort_index: seq,
                entries: e
                    .into_iter()
                    .map(|(_, occ, t)| PlaylistEntry {
                        occurrence_id: occ,
                        track_native_id: t,
                    })
                    .collect(),
                read_only_reason: reason,
            },
        );
    }
    tx.finish()?;
    snap.seal();
    Ok(snap)
}

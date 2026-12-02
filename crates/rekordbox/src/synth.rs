//! Synthetic `master.db` files for tests, using the recorded table layout.

use rusqlite::{params, Connection};
use std::path::Path;

const T: &str = "2026-01-01 00:00:00.000 +00:00";

pub struct SynthTrack<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub path: &'a str,
    pub length_s: i64,
}

/// Create a library with the given tracks, no cues and no playlists.
pub fn create(
    path: &Path,
    key: Option<&str>,
    tracks: &[SynthTrack],
) -> rusqlite::Result<Connection> {
    let c = Connection::open(path)?;
    if let Some(k) = key {
        c.pragma_update(None, "key", k)?;
    }
    c.execute_batch(&crate::schema::ddl())?;
    c.execute("INSERT INTO agentRegistry(registry_id, int_1, created_at, updated_at) VALUES ('localUpdateCount', 100, ?1, ?1)", [T])?;
    c.execute("INSERT INTO djmdProperty(DBID, DBVersion, created_at, updated_at) VALUES ('1', '7000', ?1, ?1)", [T])?;
    c.execute("INSERT INTO djmdArtist(ID, Name, created_at, updated_at) VALUES ('1', 'Tone Generator', ?1, ?1)", [T])?;
    for t in tracks {
        c.execute(
            "INSERT INTO djmdContent(ID, FolderPath, Title, ArtistID, Length, AnalysisDataPath, UUID, created_at, updated_at) VALUES (?1, ?2, ?3, '1', ?4, ?5, ?6, ?7, ?7)",
            params![t.id, t.path, t.title, t.length_s, format!("/PIONEER/USBANLZ/syn/{}/ANLZ0000.DAT", t.id), format!("uuid-{}", t.id), T],
        )?;
    }
    Ok(c)
}

pub fn add_cue(
    c: &Connection,
    id: &str,
    content: &str,
    kind: i64,
    in_ms: i64,
    out_ms: i64,
    comment: &str,
) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO djmdCue(ID, ContentID, InMsec, OutMsec, Kind, Color, ColorTableIndex, ActiveLoop, Comment, BeatLoopSize, CueMicrosec, ContentUUID, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, -1, 0, 0, ?6, 0, ?7, ?8, ?9, ?9)",
        params![id, content, in_ms, out_ms, kind, comment, in_ms * 1000, format!("uuid-{content}"), T],
    )?;
    Ok(())
}

pub fn add_playlist(
    c: &Connection,
    id: &str,
    name: &str,
    attribute: i64,
    parent: &str,
    entries: &[&str],
) -> rusqlite::Result<()> {
    c.execute("INSERT INTO djmdPlaylist(ID, Seq, Name, Attribute, ParentID, created_at, updated_at) VALUES (?1, 1, ?2, ?3, ?4, ?5, ?5)", params![id, name, attribute, parent, T])?;
    for (i, t) in entries.iter().enumerate() {
        c.execute(
            "INSERT INTO djmdSongPlaylist(ID, PlaylistID, ContentID, TrackNo, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            params![format!("{id}-{i}"), id, t, i as i64 + 1, T],
        )?;
    }
    Ok(())
}

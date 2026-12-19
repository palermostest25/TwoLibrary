//! Capability-gated writes to `master.db`.
//!
//! Implemented: cue add/update/remove on existing tracks, playlist entry
//! replacement and playlist rename, with rekordbox's update-sequence
//! bookkeeping as documented by pyrekordbox (each changed row gets
//! `rb_local_usn` = the incremented `agentRegistry.localUpdateCount`, and
//! `updated_at`). Creating, deleting and moving playlists also requires
//! maintaining `masterPlaylists6.xml`, which is not implemented, so those
//! operations are refused even if a capability were granted.
//!
//! Analysis references, analysis files and content rows are never touched.
//! **No capability is enabled in the shipped registry.**

use crate::reader::{self, slot_to_kind};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::BTreeSet;
use std::path::Path;
use twolibrary_core::compat::CapabilitySet;
use twolibrary_core::cue::{Cue, CueKind};
use twolibrary_core::model::{Side, SourceInfo};

use twolibrary_core::plan::{Action, CueChange, Op};
use twolibrary_platform::process::{DjApp, ProcessProbe};
use twolibrary_platform::sqlite::Passphrase;
use twolibrary_platform::txn::{guarded_write, TxnError, WriteContext, WriteJournal};

#[derive(Debug, thiserror::Error)]
pub enum RbWriteError {
    #[error("operation {op} needs capabilities that are not validated for this rekordbox build: {missing}")]
    NotValidated { op: String, missing: String },
    #[error("operation {0} is not supported by the rekordbox writer: {1}")]
    Unsupported(String, String),
    #[error(transparent)]
    Txn(#[from] TxnError),
}

pub struct RbWriteSetup<'a> {
    pub db_path: &'a Path,
    pub key: Option<&'a Passphrase>,
    pub probe: &'a dyn ProcessProbe,
    pub backup_root: &'a Path,
    pub journal_dir: &'a Path,
    pub plan_id: &'a str,
    pub capabilities: &'a CapabilitySet,
}

fn pre(m: impl Into<String>) -> TxnError {
    TxnError::Precondition(m.into())
}

fn now() -> String {
    let t = time::OffsetDateTime::now_utc();
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} +00:00",
        t.year(),
        t.month() as u8,
        t.day(),
        t.hour(),
        t.minute(),
        t.second(),
        t.millisecond()
    )
}

struct Usn<'c> {
    conn: &'c Connection,
}

impl Usn<'_> {
    fn next(&self) -> Result<i64, TxnError> {
        let cur: Option<i64> = self
            .conn
            .query_row(
                "SELECT int_1 FROM agentRegistry WHERE registry_id = 'localUpdateCount'",
                [],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        let cur = cur.ok_or_else(|| pre("agentRegistry.localUpdateCount is missing"))?;
        let n = cur + 1;
        self.conn.execute("UPDATE agentRegistry SET int_1 = ?1, updated_at = ?2 WHERE registry_id = 'localUpdateCount'", params![n, now()])?;
        Ok(n)
    }
}

fn unused_id(conn: &Connection, table: &str) -> Result<String, TxnError> {
    // rekordbox uses decimal string ids; pick an unused random 32-bit value
    // as pyrekordbox does.
    for _ in 0..64 {
        let v = (uuid::Uuid::new_v4().as_u128() % 4_000_000_000 + 100) as u64;
        let id = v.to_string();
        let exists: i64 = conn.query_row(
            &format!("SELECT count(*) FROM \"{table}\" WHERE ID = ?1"),
            [&id],
            |r| r.get(0),
        )?;
        if exists == 0 {
            return Ok(id);
        }
    }
    Err(pre("could not allocate an id"))
}

fn read_one_track_cues(conn: &Connection, content: &str) -> Result<Vec<Cue>, TxnError> {
    reader::cues_for(conn, content)
        .map_err(|e| pre(e.to_string()))?
        .ok_or_else(|| pre(format!("cues of track {content} are not fully understood")))
}

fn apply_cue_changes(
    conn: &Connection,
    usn: &Usn,
    content: &str,
    changes: &[CueChange],
    touched: &mut BTreeSet<(String, String)>,
) -> Result<(), TxnError> {
    let content_uuid: Option<String> = conn
        .query_row(
            "SELECT UUID FROM djmdContent WHERE ID = ?1 AND COALESCE(rb_local_deleted,0) = 0",
            [content],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| pre(format!("track {content} is not in the rekordbox library")))?;
    let cur = read_one_track_cues(conn, content)?;
    for c in changes {
        let found: Vec<&Cue> = cur.iter().filter(|x| x.key() == c.key).collect();
        if found.len() > 1 {
            return Err(pre(format!("{} has duplicate rows", c.key)));
        }
        let now_cue = found.first().map(|x| Cue {
            source_key: None,
            ..(*x).clone()
        });
        let expect = c.before.clone().map(|b| Cue {
            source_key: None,
            ..b
        });
        if now_cue != expect {
            return Err(pre(format!(
                "{} on track {content} changed since planning",
                c.key
            )));
        }
        let row_id = found.first().and_then(|x| x.source_key.clone());
        match (&c.after, row_id) {
            (None, Some(id)) => {
                conn.execute("DELETE FROM djmdCue WHERE ID = ?1", [&id])?;
                touched.insert(("djmdCue".into(), id));
            }
            (None, None) => {}
            (Some(a), id) => {
                let (kind, out_ms) = match (a.kind, a.slot) {
                    (CueKind::HotCue | CueKind::HotLoop, Some(s)) => (
                        slot_to_kind(s).ok_or_else(|| pre("pad out of range"))?,
                        a.end_us,
                    ),
                    (CueKind::MemoryCue | CueKind::MemoryLoop, _) => (0, a.end_us),
                    _ => return Err(pre("hot cue without pad")),
                };
                let in_ms = twolibrary_core::cue::div_round(a.start_us, 1000);
                let out_ms = match (a.kind.is_loop(), out_ms) {
                    (true, Some(e)) => twolibrary_core::cue::div_round(e, 1000),
                    (true, None) => return Err(pre("loop without end")),
                    _ => -1,
                };
                let color_index = a
                    .color
                    .as_ref()
                    .filter(|c| c.palette == "rekordbox.ColorTableIndex")
                    .map(|c| c.value);
                let n = usn.next()?;
                match id {
                    Some(id) => {
                        conn.execute(
                            "UPDATE djmdCue SET InMsec=?2, OutMsec=?3, CueMicrosec=?4, Comment=?5, ColorTableIndex=COALESCE(?6, ColorTableIndex), \
                             InFrame=NULL, InMpegFrame=NULL, InMpegAbs=NULL, OutFrame=NULL, OutMpegFrame=NULL, OutMpegAbs=NULL, \
                             rb_local_usn=?7, updated_at=?8 WHERE ID=?1",
                            params![id, in_ms, out_ms, a.start_us, a.label.clone().unwrap_or_default(), color_index, n, now()],
                        )?;
                        touched.insert(("djmdCue".into(), id));
                    }
                    None => {
                        let id = unused_id(conn, "djmdCue")?;
                        conn.execute(
                            "INSERT INTO djmdCue (ID, ContentID, InMsec, OutMsec, Kind, Color, ColorTableIndex, ActiveLoop, Comment, BeatLoopSize, CueMicrosec, ContentUUID, UUID, rb_local_usn, created_at, updated_at) \
                             VALUES (?1, ?2, ?3, ?4, ?5, -1, ?6, 0, ?7, 0, ?8, ?9, ?10, ?11, ?12, ?12)",
                            params![id, content, in_ms, out_ms, kind, color_index.unwrap_or(0), a.label.clone().unwrap_or_default(), a.start_us, content_uuid, uuid::Uuid::new_v4().to_string(), n, now()],
                        )?;
                        touched.insert(("djmdCue".into(), id));
                    }
                }
            }
        }
    }
    Ok(())
}

fn set_entries(
    conn: &Connection,
    usn: &Usn,
    pid: &str,
    expected: &[String],
    desired: &[String],
    touched: &mut BTreeSet<(String, String)>,
) -> Result<(), TxnError> {
    let attr: Option<i64> = conn
        .query_row(
            "SELECT Attribute FROM djmdPlaylist WHERE ID = ?1 AND COALESCE(rb_local_deleted,0) = 0",
            [pid],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    if attr != Some(0) {
        return Err(pre(format!("playlist {pid} is not a static playlist")));
    }
    let cur: Vec<(String, String, i64)> = conn
        .prepare("SELECT ID, ContentID, TrackNo FROM djmdSongPlaylist WHERE PlaylistID = ?1 AND COALESCE(rb_local_deleted,0) = 0 ORDER BY TrackNo")?
        .query_map([pid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    if cur.iter().map(|c| &c.1).collect::<Vec<_>>() != expected.iter().collect::<Vec<_>>() {
        return Err(pre(format!(
            "entries of playlist {pid} changed since planning"
        )));
    }
    for t in desired {
        let ok: i64 = conn.query_row(
            "SELECT count(*) FROM djmdContent WHERE ID = ?1 AND COALESCE(rb_local_deleted,0) = 0",
            [t],
            |r| r.get(0),
        )?;
        if ok == 0 {
            return Err(pre(format!("track {t} is not in the rekordbox library")));
        }
    }
    let mut pool: Vec<Option<(String, String, i64)>> = cur.into_iter().map(Some).collect();
    for (i, t) in desired.iter().enumerate() {
        let no = i as i64 + 1;
        match pool
            .iter_mut()
            .find(|p| p.as_ref().is_some_and(|(_, c, _)| c == t))
        {
            Some(slot) => {
                let (id, _, old_no) = slot.take().unwrap();
                if old_no != no {
                    conn.execute("UPDATE djmdSongPlaylist SET TrackNo=?2, rb_local_usn=?3, updated_at=?4 WHERE ID=?1", params![id, no, usn.next()?, now()])?;
                    touched.insert(("djmdSongPlaylist".into(), id));
                }
            }
            None => {
                let id = unused_id(conn, "djmdSongPlaylist")?;
                conn.execute(
                    "INSERT INTO djmdSongPlaylist (ID, PlaylistID, ContentID, TrackNo, UUID, rb_local_usn, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                    params![id, pid, t, no, uuid::Uuid::new_v4().to_string(), usn.next()?, now()],
                )?;
                touched.insert(("djmdSongPlaylist".into(), id));
            }
        }
    }
    for (id, _, _) in pool.into_iter().flatten() {
        conn.execute("DELETE FROM djmdSongPlaylist WHERE ID = ?1", [&id])?;
        touched.insert(("djmdSongPlaylist".into(), id));
    }
    Ok(())
}

pub fn apply_ops(setup: &RbWriteSetup, ops: &[Op]) -> Result<WriteJournal, RbWriteError> {
    let mine: Vec<&Op> = ops.iter().filter(|o| o.target == Side::Rekordbox).collect();
    for op in &mine {
        let missing: Vec<String> = op
            .requires
            .iter()
            .filter(|c| !setup.capabilities.contains(c))
            .map(|c| format!("{c:?}"))
            .collect();
        if !missing.is_empty() {
            return Err(RbWriteError::NotValidated {
                op: op.op_id.clone(),
                missing: missing.join(", "),
            });
        }
        if matches!(
            op.action,
            Action::RegisterTrack { .. }
                | Action::CreatePlaylist { .. }
                | Action::RepairPlaylist { .. }
                | Action::DeletePlaylist { .. }
                | Action::MovePlaylist { .. }
        ) {
            let why = if matches!(op.action, Action::RegisterTrack { .. }) {
                "registering new tracks in rekordbox is not implemented yet"
            } else {
                "playlist tree changes need masterPlaylists6.xml maintenance, which is not implemented"
            };
            return Err(RbWriteError::Unsupported(op.op_id.clone(), why.into()));
        }
    }
    let ctx = WriteContext {
        app: DjApp::Rekordbox,
        db_path: setup.db_path,
        key: setup.key,
        probe: setup.probe,
        backup_root: setup.backup_root,
        journal_dir: setup.journal_dir,
        plan_id: setup.plan_id,
        ops: mine
            .iter()
            .map(|o| format!("{} {}", o.op_id, o.action.summary()))
            .collect(),
    };
    // Rows that may change. Pre-existing rows are known up front; rows
    // created during the write are added as they are inserted.
    let pre_conn = twolibrary_platform::sqlite::open_read_only(setup.db_path, setup.key)
        .map_err(TxnError::from)?;
    let mut initial = BTreeSet::new();
    for op in &mine {
        match &op.action {
            Action::UpdateCues {
                track_native_id, ..
            } => {
                let ids: Vec<String> = pre_conn
                    .prepare("SELECT ID FROM djmdCue WHERE ContentID = ?1")
                    .and_then(|mut s| s.query_map([track_native_id], |r| r.get(0))?.collect())
                    .map_err(TxnError::from)?;
                initial.extend(ids.into_iter().map(|i| ("djmdCue".to_string(), i)));
            }
            Action::SetPlaylistEntries {
                playlist_native_id, ..
            } => {
                let ids: Vec<String> = pre_conn
                    .prepare("SELECT ID FROM djmdSongPlaylist WHERE PlaylistID = ?1")
                    .and_then(|mut s| s.query_map([playlist_native_id], |r| r.get(0))?.collect())
                    .map_err(TxnError::from)?;
                initial.extend(ids.into_iter().map(|i| ("djmdSongPlaylist".to_string(), i)));
            }
            Action::RenamePlaylist {
                playlist_native_id, ..
            } => {
                initial.insert(("djmdPlaylist".to_string(), playlist_native_id.clone()));
            }
            _ => {}
        }
    }
    drop(pre_conn);
    let touched = std::cell::RefCell::new(initial);
    let skip = |table: &str, v: &[rusqlite::types::Value]| -> bool {
        use rusqlite::types::Value as V;
        match (table, v.first()) {
            ("agentRegistry", Some(V::Text(k))) => k == "localUpdateCount",
            (t, Some(V::Text(id))) => touched.borrow().contains(&(t.to_string(), id.clone())),
            _ => false,
        }
    };
    let journal = guarded_write(
        &ctx,
        &skip,
        |conn| {
            let usn = Usn { conn };
            let mut t = touched.borrow_mut();
            for op in &mine {
                match &op.action {
                    Action::UpdateCues {
                        track_native_id,
                        changes,
                        ..
                    } => apply_cue_changes(conn, &usn, track_native_id, changes, &mut t)?,
                    Action::SetPlaylistEntries {
                        playlist_native_id,
                        expected,
                        desired,
                        ..
                    } => set_entries(conn, &usn, playlist_native_id, expected, desired, &mut t)?,
                    Action::RenamePlaylist {
                        playlist_native_id,
                        expected,
                        desired,
                        ..
                    } => {
                        let n = conn.execute(
                            "UPDATE djmdPlaylist SET Name=?3, rb_local_usn=?4, updated_at=?5 WHERE ID=?1 AND Name=?2 AND COALESCE(rb_local_deleted,0)=0",
                            params![playlist_native_id, expected, desired, usn.next()?, now()],
                        )?;
                        if n != 1 {
                            return Err(pre("playlist was renamed or removed since planning"));
                        }
                    }
                    _ => unreachable!("refused above"),
                }
            }
            Ok(())
        },
        |ro| {
            let snap = reader::read(ro, SourceInfo::default())
                .map_err(|e| TxnError::Verify(e.to_string()))?;
            for op in &mine {
                match &op.action {
                    Action::UpdateCues {
                        track_native_id,
                        changes,
                        ..
                    } => {
                        let cues = snap.cues.get(track_native_id).ok_or_else(|| {
                            TxnError::Verify("cues unreadable after write".into())
                        })?;
                        for c in changes {
                            let got = cues.iter().find(|x| x.key() == c.key);
                            let ok = match (&c.after, got) {
                                (None, None) => true,
                                (Some(a), Some(g)) => {
                                    g.start_us.abs_diff(a.start_us) < 1000 && g.kind == a.kind
                                }
                                _ => false,
                            };
                            if !ok {
                                return Err(TxnError::Verify(format!(
                                    "{} did not read back",
                                    c.key
                                )));
                            }
                        }
                    }
                    Action::SetPlaylistEntries {
                        playlist_native_id,
                        desired,
                        ..
                    } => {
                        let p = snap
                            .playlists
                            .get(playlist_native_id)
                            .ok_or_else(|| TxnError::Verify("playlist vanished".into()))?;
                        if p.entries
                            .iter()
                            .map(|e| &e.track_native_id)
                            .collect::<Vec<_>>()
                            != desired.iter().collect::<Vec<_>>()
                        {
                            return Err(TxnError::Verify("entries did not read back".into()));
                        }
                    }
                    Action::RenamePlaylist {
                        playlist_native_id,
                        desired,
                        ..
                    } if snap.playlists.get(playlist_native_id).map(|p| &p.name)
                        != Some(desired) =>
                    {
                        return Err(TxnError::Verify("rename did not read back".into()));
                    }
                    _ => {}
                }
            }
            Ok(())
        },
    )?;
    Ok(journal)
}

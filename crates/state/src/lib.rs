//! TwoLibrary's sidecar database (`state.db`, SQLite in WAL mode) under the
//! application data directory. Nothing here is ever written into a vendor
//! database; vendor databases never get TwoLibrary tables or triggers.
//!
//! Stored: library instances, canonical track ids and their native keys,
//! per-entity baselines (last verified reconciled state), playlist mappings,
//! plans, pending operations, conflicts, tombstones, an append-only journal,
//! USB manifests, capability snapshots and settings. No audio, no caches.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::path::Path;
use twolibrary_core::matching::{MatchMethod, TrackMapping};
use twolibrary_core::model::{Side, SourceInfo};
use twolibrary_core::plan::{Conflict, Plan};
use twolibrary_core::sync::{Baseline, CueBaseline, PlaylistBaseline, PlaylistMapping};
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum StateError {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("state database version {0} is newer than this TwoLibrary build supports")]
    TooNew(i64),
}

pub type Result<T> = std::result::Result<T, StateError>;

const SCHEMA_VERSION: i64 = 1;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS source_instances (
    side TEXT NOT NULL, instance_id TEXT NOT NULL, db_path TEXT NOT NULL, app_version TEXT, app_build TEXT,
    platform TEXT NOT NULL, schema_fingerprint TEXT NOT NULL, last_seen TEXT NOT NULL,
    PRIMARY KEY (side, instance_id));
CREATE TABLE IF NOT EXISTS tracks (canonical TEXT PRIMARY KEY, created_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS native_track_map (
    canonical TEXT NOT NULL REFERENCES tracks(canonical), side TEXT NOT NULL, native_id TEXT NOT NULL,
    verified INTEGER NOT NULL DEFAULT 0, method TEXT NOT NULL,
    PRIMARY KEY (side, native_id));
CREATE INDEX IF NOT EXISTS native_track_map_canonical ON native_track_map(canonical);
CREATE TABLE IF NOT EXISTS file_aliases (canonical TEXT NOT NULL, path_key TEXT NOT NULL, PRIMARY KEY (canonical, path_key));
CREATE TABLE IF NOT EXISTS cue_baselines (canonical TEXT PRIMARY KEY, json TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS playlists (canonical TEXT PRIMARY KEY, rekordbox TEXT, djay TEXT, confirmed INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS playlist_entries (canonical TEXT PRIMARY KEY, json TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS snapshots (side TEXT NOT NULL, instance_id TEXT NOT NULL, revision_digest TEXT NOT NULL, taken_at TEXT NOT NULL, PRIMARY KEY (side, instance_id));
CREATE TABLE IF NOT EXISTS plans (plan_id TEXT PRIMARY KEY, kind TEXT NOT NULL, created_at TEXT NOT NULL, json TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'planned');
CREATE TABLE IF NOT EXISTS pending_ops (plan_id TEXT NOT NULL, op_id TEXT NOT NULL, side TEXT NOT NULL, json TEXT NOT NULL, status TEXT NOT NULL, detail TEXT, PRIMARY KEY (plan_id, op_id));
CREATE TABLE IF NOT EXISTS tombstones (kind TEXT NOT NULL, canonical TEXT NOT NULL, side TEXT NOT NULL, native_id TEXT, deleted_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS conflict_records (conflict_id TEXT PRIMARY KEY, plan_id TEXT NOT NULL, json TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'open', resolution TEXT, updated_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS journal (id INTEGER PRIMARY KEY AUTOINCREMENT, at TEXT NOT NULL, kind TEXT NOT NULL, json TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS usb_manifests (volume_identity TEXT NOT NULL, plan_id TEXT NOT NULL, json TEXT NOT NULL, at TEXT NOT NULL, PRIMARY KEY (volume_identity, plan_id));
CREATE TABLE IF NOT EXISTS compatibility_caps (side TEXT NOT NULL, instance_id TEXT NOT NULL, json TEXT NOT NULL, at TEXT NOT NULL, PRIMARY KEY (side, instance_id));
";

pub fn now() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

pub struct Store {
    conn: Connection,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JournalEntry {
    pub id: i64,
    pub at: String,
    pub kind: String,
    pub json: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredConflict {
    pub conflict: Conflict,
    pub plan_id: String,
    pub status: String,
    pub resolution: Option<String>,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "journal_mode", "wal")?;
        conn.pragma_update(None, "synchronous", "full")?;
        conn.pragma_update(None, "foreign_keys", "on")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if v > SCHEMA_VERSION {
            return Err(StateError::TooNew(v));
        }
        conn.execute_batch(SCHEMA)?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        Ok(Store { conn })
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    // Settings ---------------------------------------------------------------
    pub fn get_setting<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let v: Option<String> = self
            .conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(match v {
            Some(s) => Some(serde_json::from_str(&s)?),
            None => None,
        })
    }
    pub fn set_setting<T: Serialize>(&self, key: &str, v: &T) -> Result<()> {
        self.conn.execute("INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![key, serde_json::to_string(v)?])?;
        Ok(())
    }

    // Sources ----------------------------------------------------------------
    pub fn record_source(&self, side: Side, s: &SourceInfo) -> Result<()> {
        self.conn.execute(
            "INSERT INTO source_instances VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) ON CONFLICT(side, instance_id) DO UPDATE SET \
             db_path=excluded.db_path, app_version=excluded.app_version, app_build=excluded.app_build, platform=excluded.platform, \
             schema_fingerprint=excluded.schema_fingerprint, last_seen=excluded.last_seen",
            params![side.as_str(), s.instance_id, s.db_path, s.app_version, s.app_build, s.platform, s.schema_fingerprint, now()],
        )?;
        Ok(())
    }

    pub fn record_snapshot(&self, side: Side, instance: &str, digest: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO snapshots VALUES (?1, ?2, ?3, ?4) ON CONFLICT(side, instance_id) DO UPDATE SET revision_digest=excluded.revision_digest, taken_at=excluded.taken_at",
            params![side.as_str(), instance, digest, now()],
        )?;
        Ok(())
    }

    pub fn last_snapshot(&self, side: Side, instance: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT revision_digest FROM snapshots WHERE side=?1 AND instance_id=?2",
                params![side.as_str(), instance],
                |r| r.get(0),
            )
            .optional()?)
    }

    // Track mappings ---------------------------------------------------------
    pub fn track_mappings(&self) -> Result<Vec<TrackMapping>> {
        let mut st = self.conn.prepare("SELECT canonical, side, native_id, verified, method FROM native_track_map ORDER BY canonical")?;
        let rows: Vec<(String, String, String, i64, String)> = st
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<std::result::Result<_, _>>()?;
        let mut out: Vec<TrackMapping> = Vec::new();
        for (c, side, native, verified, method) in rows {
            let id = Uuid::parse_str(&c).unwrap_or_default();
            if out.last().map(|m| m.canonical_id) != Some(id) {
                out.push(TrackMapping {
                    canonical_id: id,
                    rekordbox: None,
                    djay: None,
                    verified: verified != 0,
                    method: serde_json::from_str(&format!("\"{method}\""))
                        .unwrap_or(MatchMethod::ExistingMapping),
                });
            }
            let m = out.last_mut().unwrap();
            m.verified &= verified != 0;
            match side.as_str() {
                "rekordbox" => m.rekordbox = Some(native),
                _ => m.djay = Some(native),
            }
        }
        Ok(out)
    }

    pub fn save_track_mappings(&mut self, maps: &[TrackMapping]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for m in maps {
            tx.execute(
                "INSERT OR IGNORE INTO tracks VALUES (?1, ?2)",
                params![m.canonical_id.to_string(), now()],
            )?;
            let method = serde_json::to_string(&m.method)?
                .trim_matches('"')
                .to_string();
            for (side, native) in [(Side::Rekordbox, &m.rekordbox), (Side::Djay, &m.djay)] {
                if let Some(n) = native {
                    tx.execute(
                        "INSERT INTO native_track_map VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(side, native_id) DO UPDATE SET canonical=excluded.canonical, verified=excluded.verified, method=excluded.method",
                        params![m.canonical_id.to_string(), side.as_str(), n, m.verified as i64, method],
                    )?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn add_file_alias(&self, canonical: Uuid, path_key: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO file_aliases VALUES (?1, ?2)",
            params![canonical.to_string(), path_key],
        )?;
        Ok(())
    }

    // Playlist mappings ------------------------------------------------------
    pub fn playlist_mappings(&self) -> Result<Vec<PlaylistMapping>> {
        let mut st = self.conn.prepare(
            "SELECT canonical, rekordbox, djay, confirmed FROM playlists ORDER BY canonical",
        )?;
        let v = st
            .query_map([], |r| {
                Ok(PlaylistMapping {
                    canonical_id: Uuid::parse_str(&r.get::<_, String>(0)?).unwrap_or_default(),
                    rekordbox: r.get(1)?,
                    djay: r.get(2)?,
                    confirmed: r.get::<_, i64>(3)? != 0,
                })
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(v)
    }

    pub fn save_playlist_mappings(&mut self, maps: &[PlaylistMapping]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for m in maps {
            tx.execute(
                "INSERT INTO playlists VALUES (?1, ?2, ?3, ?4) ON CONFLICT(canonical) DO UPDATE SET rekordbox=excluded.rekordbox, djay=excluded.djay, confirmed=excluded.confirmed",
                params![m.canonical_id.to_string(), m.rekordbox, m.djay, m.confirmed as i64],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    // Baselines --------------------------------------------------------------
    pub fn baseline(&self) -> Result<Baseline> {
        let mut b = Baseline::default();
        let mut st = self
            .conn
            .prepare("SELECT canonical, json FROM cue_baselines")?;
        for r in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (c, j) = r?;
            b.cues.insert(
                Uuid::parse_str(&c).unwrap_or_default(),
                serde_json::from_str::<CueBaseline>(&j)?,
            );
        }
        let mut st = self
            .conn
            .prepare("SELECT canonical, json FROM playlist_entries")?;
        for r in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (c, j) = r?;
            b.playlists.insert(
                Uuid::parse_str(&c).unwrap_or_default(),
                serde_json::from_str::<PlaylistBaseline>(&j)?,
            );
        }
        Ok(b)
    }

    /// Replace the baseline. Entities missing from `b` are removed.
    pub fn save_baseline(&mut self, b: &Baseline) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM cue_baselines", [])?;
        tx.execute("DELETE FROM playlist_entries", [])?;
        let t = now();
        for (c, v) in &b.cues {
            tx.execute(
                "INSERT INTO cue_baselines VALUES (?1, ?2, ?3)",
                params![c.to_string(), serde_json::to_string(v)?, t],
            )?;
        }
        for (c, v) in &b.playlists {
            tx.execute(
                "INSERT INTO playlist_entries VALUES (?1, ?2, ?3)",
                params![c.to_string(), serde_json::to_string(v)?, t],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    // Plans, ops, conflicts --------------------------------------------------
    pub fn save_plan_json(&self, plan_id: &str, kind: &str, json: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO plans(plan_id, kind, created_at, json) VALUES (?1, ?2, ?3, ?4) ON CONFLICT(plan_id) DO UPDATE SET json=excluded.json",
            params![plan_id, kind, now(), json],
        )?;
        Ok(())
    }

    pub fn load_plan_json(&self, plan_id: &str) -> Result<Option<(String, String, String)>> {
        Ok(self
            .conn
            .query_row(
                "SELECT kind, json, status FROM plans WHERE plan_id = ?1",
                [plan_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?)
    }

    pub fn set_plan_status(&self, plan_id: &str, status: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE plans SET status=?2 WHERE plan_id=?1",
            params![plan_id, status],
        )?;
        Ok(())
    }

    pub fn save_sync_plan(&mut self, plan: &Plan) -> Result<()> {
        self.save_plan_json(&plan.plan_id, "sync", &serde_json::to_string(plan)?)?;
        let tx = self.conn.transaction()?;
        for op in &plan.ops {
            tx.execute(
                "INSERT OR REPLACE INTO pending_ops VALUES (?1, ?2, ?3, ?4, 'pending', NULL)",
                params![
                    plan.plan_id,
                    op.op_id,
                    op.target.as_str(),
                    serde_json::to_string(op)?
                ],
            )?;
        }
        let t = now();
        for c in &plan.conflicts {
            tx.execute(
                "INSERT INTO conflict_records VALUES (?1, ?2, ?3, 'open', NULL, ?4) ON CONFLICT(conflict_id) DO UPDATE SET json=excluded.json, plan_id=excluded.plan_id, updated_at=excluded.updated_at",
                params![c.conflict_id, plan.plan_id, serde_json::to_string(c)?, t],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn load_sync_plan(&self, plan_id: &str) -> Result<Option<Plan>> {
        match self.load_plan_json(plan_id)? {
            Some((k, j, _)) if k == "sync" => Ok(Some(serde_json::from_str(&j)?)),
            _ => Ok(None),
        }
    }

    pub fn set_op_status(
        &self,
        plan_id: &str,
        op_id: &str,
        status: &str,
        detail: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE pending_ops SET status=?3, detail=?4 WHERE plan_id=?1 AND op_id=?2",
            params![plan_id, op_id, status, detail],
        )?;
        Ok(())
    }

    pub fn set_op_statuses(
        &mut self,
        plan_id: &str,
        updates: &[(&str, &str, Option<&str>)],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut st = tx.prepare(
                "UPDATE pending_ops SET status=?3, detail=?4 WHERE plan_id=?1 AND op_id=?2",
            )?;
            for (op_id, status, detail) in updates {
                st.execute(params![plan_id, op_id, status, detail])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn open_conflicts(&self) -> Result<Vec<StoredConflict>> {
        let mut st = self.conn.prepare("SELECT json, plan_id, status, resolution FROM conflict_records WHERE status = 'open' ORDER BY updated_at")?;
        let v = st
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        v.into_iter()
            .map(|(j, p, s, res)| {
                Ok(StoredConflict {
                    conflict: serde_json::from_str(&j)?,
                    plan_id: p,
                    status: s,
                    resolution: res,
                })
            })
            .collect()
    }

    /// Close conflicts that no longer appear in the latest plan.
    pub fn retire_conflicts_not_in(&self, plan: &Plan) -> Result<usize> {
        let ids: Vec<String> = plan
            .conflicts
            .iter()
            .map(|c| c.conflict_id.clone())
            .collect();
        let open = self.open_conflicts()?;
        let mut n = 0;
        for c in open {
            if !ids.contains(&c.conflict.conflict_id) {
                self.conn.execute(
                    "UPDATE conflict_records SET status='gone', updated_at=?2 WHERE conflict_id=?1",
                    params![c.conflict.conflict_id, now()],
                )?;
                n += 1;
            }
        }
        Ok(n)
    }

    pub fn resolve_conflict(&self, conflict_id: &str, resolution: &str) -> Result<bool> {
        Ok(self.conn.execute("UPDATE conflict_records SET status='resolved', resolution=?2, updated_at=?3 WHERE conflict_id=?1 AND status='open'", params![conflict_id, resolution, now()])? == 1)
    }

    pub fn add_tombstone(
        &self,
        kind: &str,
        canonical: Uuid,
        side: Side,
        native: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO tombstones VALUES (?1, ?2, ?3, ?4, ?5)",
            params![kind, canonical.to_string(), side.as_str(), native, now()],
        )?;
        Ok(())
    }

    // Journal ----------------------------------------------------------------
    pub fn journal<T: Serialize>(&self, kind: &str, v: &T) -> Result<()> {
        self.conn.execute(
            "INSERT INTO journal(at, kind, json) VALUES (?1, ?2, ?3)",
            params![now(), kind, serde_json::to_string(v)?],
        )?;
        Ok(())
    }

    pub fn recent_journal(&self, limit: usize) -> Result<Vec<JournalEntry>> {
        let mut st = self
            .conn
            .prepare("SELECT id, at, kind, json FROM journal ORDER BY id DESC LIMIT ?1")?;
        let v = st
            .query_map([limit as i64], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, String>(3)?))
            })?
            .collect::<std::result::Result<Vec<(i64, String, String, String)>, _>>()?;
        Ok(v.into_iter()
            .map(|(id, at, kind, j)| JournalEntry {
                id,
                at,
                kind,
                json: serde_json::from_str(&j).unwrap_or(serde_json::Value::Null),
            })
            .collect())
    }

    // USB and capabilities ---------------------------------------------------
    pub fn record_usb_manifest<T: Serialize>(
        &self,
        volume: &str,
        plan_id: &str,
        v: &T,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO usb_manifests VALUES (?1, ?2, ?3, ?4)",
            params![volume, plan_id, serde_json::to_string(v)?, now()],
        )?;
        Ok(())
    }

    pub fn record_capabilities<T: Serialize>(
        &self,
        side: Side,
        instance: &str,
        v: &T,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO compatibility_caps VALUES (?1, ?2, ?3, ?4)",
            params![side.as_str(), instance, serde_json::to_string(v)?, now()],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use twolibrary_core::cue::{Cue, CueKind};

    #[test]
    fn round_trips() {
        let d = tempfile::tempdir().unwrap();
        let mut s = Store::open(&d.path().join("state.db")).unwrap();
        let m = TrackMapping {
            canonical_id: Uuid::new_v4(),
            rekordbox: Some("1".into()),
            djay: Some("a".into()),
            verified: true,
            method: MatchMethod::ExactPath,
        };
        s.save_track_mappings(std::slice::from_ref(&m)).unwrap();
        assert_eq!(s.track_mappings().unwrap(), vec![m.clone()]);
        let pm = PlaylistMapping {
            canonical_id: Uuid::new_v4(),
            rekordbox: Some("9".into()),
            djay: None,
            confirmed: false,
        };
        s.save_playlist_mappings(std::slice::from_ref(&pm)).unwrap();
        assert_eq!(s.playlist_mappings().unwrap(), vec![pm]);
        let mut b = Baseline::default();
        b.cues.insert(
            m.canonical_id,
            CueBaseline {
                rekordbox: vec![Cue {
                    kind: CueKind::HotCue,
                    slot: Some(0),
                    start_us: 1,
                    end_us: None,
                    label: None,
                    color: None,
                    source_key: None,
                    native: Default::default(),
                }],
                djay: vec![],
            },
        );
        s.save_baseline(&b).unwrap();
        assert_eq!(s.baseline().unwrap(), b);
        s.set_setting("direction", &"both").unwrap();
        assert_eq!(
            s.get_setting::<String>("direction").unwrap().as_deref(),
            Some("both")
        );
        s.journal("test", &serde_json::json!({"x": 1})).unwrap();
        assert_eq!(s.recent_journal(5).unwrap().len(), 1);
        drop(s);
        // Reopen: data persists, schema version checked.
        let s = Store::open(&d.path().join("state.db")).unwrap();
        assert_eq!(s.track_mappings().unwrap().len(), 1);
    }
}

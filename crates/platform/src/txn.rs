//! Guarded write transactions against a vendor database.
//!
//! Sequence (each step must succeed or nothing is written):
//! 1. the owning application is positively known to be closed;
//! 2. an exclusive per-library lock is taken;
//! 3. the database file set is backed up byte-for-byte and the backup is
//!    opened and integrity-checked;
//! 4. a journal with the pre-state digest is written and fsynced;
//! 5. `BEGIN IMMEDIATE`; the application is probed again;
//! 6. the caller re-checks preconditions and applies its changes;
//! 7. a digest of everything the plan may not touch is compared with the
//!    pre-write digest, `quick_check` runs, the caller verifies read-back;
//! 8. a last probe, then `COMMIT`; the journal records the post-state;
//! 9. the database is reopened read-only and the caller verifies again.
//!
//! Any failure before COMMIT rolls back. Recovery of an unfinished journal
//! classifies the live file as pre-state, post-state or uncertain.

use crate::fsio::{atomic_write, available_space, sha256_file};
use crate::lock::ExclusiveLock;
use crate::process::{DjApp, ProcessProbe};
use crate::sqlite::{
    copy_db_set, open_read_only, open_read_write, quick_check, DbError, DbFileSet, Passphrase,
};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum TxnError {
    #[error("{0:?} is running; close it first (TwoLibrary never writes to a running app)")]
    AppRunning(DjApp),
    #[error("could not confirm that {0:?} is closed ({1}); writes are blocked")]
    ProbeFailed(DjApp, String),
    #[error("another TwoLibrary process is writing to this library")]
    Locked,
    #[error("not enough free space for a backup: {need} bytes needed, {avail} available")]
    Space { need: u64, avail: u64 },
    #[error("an unfinished write was found for this library; recover it first ({0})")]
    PendingJournal(PathBuf),
    #[error("precondition failed: {0}")]
    Precondition(String),
    #[error("verification failed, rolled back: {0}")]
    Verify(String),
    #[error("data outside the plan changed during the write; rolled back")]
    UnrelatedChanged,
    #[error(transparent)]
    Db(#[from] DbError),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JournalStage {
    Intent,
    Committed,
    Verified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteJournal {
    pub app: String,
    pub db_path: PathBuf,
    pub plan_id: String,
    pub stage: JournalStage,
    pub backup: DbFileSet,
    /// SHA-256 of the main database file before the write (after any WAL
    /// content is included the logical digest is what counts).
    pub pre_logical: String,
    pub post_logical: Option<String>,
    pub ops: Vec<String>,
}

pub struct WriteContext<'a> {
    pub app: DjApp,
    pub db_path: &'a Path,
    pub key: Option<&'a Passphrase>,
    pub probe: &'a dyn ProcessProbe,
    /// Directory for backups (`<data>/backups/<app>/`).
    pub backup_root: &'a Path,
    /// Directory for journals (`<data>/journal/`).
    pub journal_dir: &'a Path,
    pub plan_id: &'a str,
    pub ops: Vec<String>,
}

fn ensure_closed(probe: &dyn ProcessProbe, app: DjApp) -> Result<(), TxnError> {
    match probe.is_running(app) {
        Ok(false) => Ok(()),
        Ok(true) => Err(TxnError::AppRunning(app)),
        Err(e) => Err(TxnError::ProbeFailed(app, e.to_string())),
    }
}

/// Logical digest of a database: every table's rows in primary-key order,
/// optionally skipping rows the caller is allowed to change. Independent of
/// page layout, WAL state and free pages.
pub fn logical_digest(
    conn: &Connection,
    skip: &dyn Fn(&str, &[rusqlite::types::Value]) -> bool,
) -> Result<String, TxnError> {
    let tables: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let mut h = Sha256::new();
    for t in tables {
        h.update(t.as_bytes());
        h.update([0]);
        let q = format!("SELECT * FROM \"{}\" ORDER BY 1, 2", t.replace('"', "\"\""));
        let mut st = match conn.prepare(&q) {
            Ok(s) => s,
            // Virtual tables (FTS) may refuse ordering; digest unordered.
            Err(_) => conn.prepare(&format!("SELECT * FROM \"{}\"", t.replace('"', "\"\"")))?,
        };
        let n = st.column_count();
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let vals: Vec<rusqlite::types::Value> = (0..n)
                .map(|i| r.get::<_, rusqlite::types::Value>(i))
                .collect::<Result<_, _>>()?;
            if skip(&t, &vals) {
                continue;
            }
            for v in &vals {
                match v {
                    rusqlite::types::Value::Null => h.update([0u8]),
                    rusqlite::types::Value::Integer(i) => {
                        h.update([1u8]);
                        h.update(i.to_le_bytes())
                    }
                    rusqlite::types::Value::Real(f) => {
                        h.update([2u8]);
                        h.update(f.to_bits().to_le_bytes())
                    }
                    rusqlite::types::Value::Text(s) => {
                        h.update([3u8]);
                        h.update((s.len() as u64).to_le_bytes());
                        h.update(s.as_bytes())
                    }
                    rusqlite::types::Value::Blob(b) => {
                        h.update([4u8]);
                        h.update((b.len() as u64).to_le_bytes());
                        h.update(b)
                    }
                }
            }
        }
    }
    Ok(hex::encode(h.finalize()))
}

fn journal_path(dir: &Path, db: &Path) -> PathBuf {
    let id = hex::encode(&Sha256::digest(db.to_string_lossy().as_bytes())[..8]);
    dir.join(format!("write-{id}.json"))
}

pub fn pending_journal(journal_dir: &Path, db: &Path) -> Option<WriteJournal> {
    let p = journal_path(journal_dir, db);
    serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()
}

/// Run a guarded write. `apply` receives the open transaction and returns
/// the post-state checks to run inside the transaction; `skip` describes the
/// rows `apply` may change (excluded from the unrelated-data digest);
/// `verify_after` runs on a fresh read-only connection after commit.
pub fn guarded_write<A, V>(
    ctx: &WriteContext,
    skip: &dyn Fn(&str, &[rusqlite::types::Value]) -> bool,
    apply: A,
    verify_after: V,
) -> Result<WriteJournal, TxnError>
where
    A: FnOnce(&Connection) -> Result<(), TxnError>,
    V: FnOnce(&Connection) -> Result<(), TxnError>,
{
    ensure_closed(ctx.probe, ctx.app)?;
    std::fs::create_dir_all(ctx.journal_dir)?;
    let jpath = journal_path(ctx.journal_dir, ctx.db_path);
    if jpath.exists() {
        return Err(TxnError::PendingJournal(jpath));
    }
    let lock_path = ctx.journal_dir.join(format!(
        "{}.lock",
        jpath.file_stem().unwrap().to_string_lossy()
    ));
    let _lock = ExclusiveLock::try_acquire(&lock_path)?.ok_or(TxnError::Locked)?;

    // Backup (byte-exact; the app is closed so the set is stable).
    let size: u64 = ["", "-wal", "-shm"]
        .iter()
        .filter_map(|s| std::fs::metadata(crate::fsio::with_suffix(ctx.db_path, s)).ok())
        .map(|m| m.len())
        .sum();
    let avail = available_space(ctx.backup_root)?;
    let need = size + size / 5 + 64 * 1024 * 1024;
    if avail < need {
        return Err(TxnError::Space { need, avail });
    }
    let stamp = format!(
        "{}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        ctx.plan_id
    );
    let backup = copy_db_set(ctx.db_path, &ctx.backup_root.join(stamp), 3)?;
    {
        let b = open_read_only(&backup.db_path(), ctx.key)?;
        quick_check(&b)?;
    }

    let conn = open_read_write(ctx.db_path, ctx.key)?;
    let pre_logical = logical_digest(&conn, &|_, _| false)?;
    let mut journal = WriteJournal {
        app: format!("{:?}", ctx.app).to_lowercase(),
        db_path: ctx.db_path.to_path_buf(),
        plan_id: ctx.plan_id.to_string(),
        stage: JournalStage::Intent,
        backup,
        pre_logical: pre_logical.clone(),
        post_logical: None,
        ops: ctx.ops.clone(),
    };
    atomic_write(&jpath, &serde_json::to_vec_pretty(&journal).unwrap())?;

    let result = (|| -> Result<(), TxnError> {
        conn.execute_batch("BEGIN IMMEDIATE")?;
        ensure_closed(ctx.probe, ctx.app)?;
        let unrelated_before = logical_digest(&conn, skip)?;
        apply(&conn)?;
        let unrelated_after = logical_digest(&conn, skip)?;
        if unrelated_before != unrelated_after {
            return Err(TxnError::UnrelatedChanged);
        }
        quick_check(&conn)?;
        ensure_closed(ctx.probe, ctx.app)?;
        conn.execute_batch("COMMIT")?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = conn.execute_batch("ROLLBACK");
        drop(conn);
        // Nothing was committed: the journal is obsolete.
        let _ = std::fs::remove_file(&jpath);
        return Err(e);
    }
    let post = logical_digest(&conn, &|_, _| false)?;
    drop(conn);
    journal.stage = JournalStage::Committed;
    journal.post_logical = Some(post.clone());
    atomic_write(&jpath, &serde_json::to_vec_pretty(&journal).unwrap())?;

    let ro = open_read_only(ctx.db_path, ctx.key)?;
    quick_check(&ro)?;
    if logical_digest(&ro, &|_, _| false)? != post {
        return Err(TxnError::Verify(
            "database read back differently after commit".into(),
        ));
    }
    verify_after(&ro)?;
    drop(ro);
    journal.stage = JournalStage::Verified;
    std::fs::remove_file(&jpath)?;
    Ok(journal)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum TxnRecovery {
    None,
    /// The live database equals the post-state: the write completed.
    Completed,
    /// The live database equals the pre-state: nothing was applied.
    NotApplied,
    /// Neither. Writes stay blocked until the user restores the backup.
    Uncertain {
        backup: PathBuf,
    },
}

pub fn recover_journal(
    journal_dir: &Path,
    db: &Path,
    key: Option<&Passphrase>,
) -> Result<TxnRecovery, TxnError> {
    let jpath = journal_path(journal_dir, db);
    let Some(j) = pending_journal(journal_dir, db) else {
        return Ok(TxnRecovery::None);
    };
    let conn = open_read_only(db, key)?;
    let now = logical_digest(&conn, &|_, _| false)?;
    drop(conn);
    if Some(&now) == j.post_logical.as_ref() {
        std::fs::remove_file(&jpath)?;
        Ok(TxnRecovery::Completed)
    } else if now == j.pre_logical {
        std::fs::remove_file(&jpath)?;
        Ok(TxnRecovery::NotApplied)
    } else {
        Ok(TxnRecovery::Uncertain {
            backup: j.backup.dir.clone(),
        })
    }
}

/// Restore a backup over the live database. The caller must have the user's
/// explicit confirmation; the application must be closed. A safety copy of
/// the current files is taken first.
pub fn restore_backup(
    app: DjApp,
    probe: &dyn ProcessProbe,
    db: &Path,
    backup: &DbFileSet,
    safety_dir: &Path,
) -> Result<DbFileSet, TxnError> {
    ensure_closed(probe, app)?;
    for f in &backup.files {
        let p = backup.dir.join(&f.name);
        if sha256_file(&p)? != f.sha256 {
            return Err(TxnError::Verify(format!(
                "backup file {} does not match its recorded hash",
                f.name
            )));
        }
    }
    let safety = copy_db_set(db, safety_dir, 3)?;
    let dir = db.parent().unwrap();
    for s in ["-wal", "-shm"] {
        let p = crate::fsio::with_suffix(db, s);
        if p.exists()
            && !backup
                .files
                .iter()
                .any(|f| p.file_name().unwrap().to_string_lossy() == f.name)
        {
            std::fs::remove_file(p)?;
        }
    }
    for f in &backup.files {
        let tmp = dir.join(format!(".{}.twolibrary-restore", f.name));
        let _ = std::fs::remove_file(&tmp);
        crate::fsio::copy_synced(&backup.dir.join(&f.name), &tmp)?;
        let target = if f.name == backup.db_name {
            db.to_path_buf()
        } else {
            dir.join(f.name.replacen(
                &backup.db_name,
                &db.file_name().unwrap().to_string_lossy(),
                1,
            ))
        };
        std::fs::rename(&tmp, target)?;
    }
    crate::fsio::fsync_dir(dir)?;
    Ok(safety)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::FixedProbe;

    fn setup() -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let db = d.path().join("lib.db");
        let c = Connection::open(&db).unwrap();
        c.execute_batch("PRAGMA journal_mode=wal; CREATE TABLE t(id INTEGER PRIMARY KEY, v TEXT); INSERT INTO t VALUES (1,'a'),(2,'b');").unwrap();
        (d, db)
    }

    fn ctx<'a>(d: &'a Path, db: &'a Path, probe: &'a FixedProbe) -> WriteContext<'a> {
        WriteContext {
            app: DjApp::Djay,
            db_path: db,
            key: None,
            probe,
            backup_root: d,
            journal_dir: d,
            plan_id: "p1",
            ops: vec!["test".into()],
        }
    }

    #[test]
    fn write_commits_and_backs_up() {
        let (d, db) = setup();
        let probe = FixedProbe {
            rekordbox: Ok(false),
            djay: Ok(false),
        };
        let skip = |t: &str, v: &[rusqlite::types::Value]| {
            t == "t" && v[0] == rusqlite::types::Value::Integer(1)
        };
        let j = guarded_write(
            &ctx(d.path(), &db, &probe),
            &skip,
            |c| {
                c.execute("UPDATE t SET v='z' WHERE id=1", [])?;
                Ok(())
            },
            |c| {
                let v: String = c.query_row("SELECT v FROM t WHERE id=1", [], |r| r.get(0))?;
                if v == "z" {
                    Ok(())
                } else {
                    Err(TxnError::Verify("no".into()))
                }
            },
        )
        .unwrap();
        assert!(j.backup.db_path().exists());
        let b = open_read_only(&j.backup.db_path(), None).unwrap();
        let v: String = b
            .query_row("SELECT v FROM t WHERE id=1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, "a");
        assert!(pending_journal(d.path(), &db).is_none());
    }

    #[test]
    fn unrelated_change_rolls_back() {
        let (d, db) = setup();
        let probe = FixedProbe {
            rekordbox: Ok(false),
            djay: Ok(false),
        };
        let skip = |t: &str, v: &[rusqlite::types::Value]| {
            t == "t" && v[0] == rusqlite::types::Value::Integer(1)
        };
        let r = guarded_write(
            &ctx(d.path(), &db, &probe),
            &skip,
            |c| {
                c.execute("UPDATE t SET v='z' WHERE id=2", [])?;
                Ok(())
            },
            |_| Ok(()),
        );
        assert!(matches!(r, Err(TxnError::UnrelatedChanged)));
        let c = open_read_only(&db, None).unwrap();
        let v: String = c
            .query_row("SELECT v FROM t WHERE id=2", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, "b");
    }

    #[test]
    fn running_or_unknown_app_blocks() {
        let (d, db) = setup();
        for probe in [
            FixedProbe {
                rekordbox: Ok(false),
                djay: Ok(true),
            },
            FixedProbe {
                rekordbox: Ok(false),
                djay: Err("denied".into()),
            },
        ] {
            let r = guarded_write(
                &ctx(d.path(), &db, &probe),
                &|_, _| true,
                |_| Ok(()),
                |_| Ok(()),
            );
            assert!(matches!(
                r,
                Err(TxnError::AppRunning(_)) | Err(TxnError::ProbeFailed(..))
            ));
        }
    }

    #[test]
    fn recovery_classifies() {
        let (d, db) = setup();
        let c = open_read_only(&db, None).unwrap();
        let pre = logical_digest(&c, &|_, _| false).unwrap();
        drop(c);
        let backup = copy_db_set(&db, &d.path().join("bk"), 2).unwrap();
        let j = WriteJournal {
            app: "djay".into(),
            db_path: db.clone(),
            plan_id: "p".into(),
            stage: JournalStage::Intent,
            backup: backup.clone(),
            pre_logical: pre,
            post_logical: Some("x".into()),
            ops: vec![],
        };
        atomic_write(
            &journal_path(d.path(), &db),
            &serde_json::to_vec(&j).unwrap(),
        )
        .unwrap();
        assert_eq!(
            recover_journal(d.path(), &db, None).unwrap(),
            TxnRecovery::NotApplied
        );
        atomic_write(
            &journal_path(d.path(), &db),
            &serde_json::to_vec(&j).unwrap(),
        )
        .unwrap();
        Connection::open(&db)
            .unwrap()
            .execute("UPDATE t SET v='q'", [])
            .unwrap();
        assert!(matches!(
            recover_journal(d.path(), &db, None).unwrap(),
            TxnRecovery::Uncertain { .. }
        ));
        let probe = FixedProbe {
            rekordbox: Ok(false),
            djay: Ok(false),
        };
        restore_backup(DjApp::Djay, &probe, &db, &backup, &d.path().join("safety")).unwrap();
        let c = open_read_only(&db, None).unwrap();
        let v: String = c
            .query_row("SELECT v FROM t WHERE id=1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, "a");
    }
}

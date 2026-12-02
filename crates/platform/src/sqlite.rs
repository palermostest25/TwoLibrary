//! Safe access to vendor SQLite/SQLCipher databases.
//!
//! * Live vendor databases are opened read-only with `query_only`, never with
//!   `immutable=1`, and are never checkpointed by TwoLibrary.
//! * A consistent read is a single read transaction (WAL gives snapshot
//!   isolation), or a byte-exact copy of the db/-wal/-shm set taken while the
//!   files are stable, which can then be opened and checkpointed privately.
//! * Encrypted files take a SQLCipher passphrase supplied by the user; no
//!   vendor secret is compiled into TwoLibrary.

use crate::fsio::{copy_synced, sha256_file, with_suffix};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("{0} does not exist or is not a regular file")]
    Missing(PathBuf),
    #[error(
        "{0} is not a readable database (wrong passphrase, wrong cipher settings, or not SQLite)"
    )]
    NotADatabase(PathBuf),
    #[error("database files kept changing while being copied; is another program writing to {0}?")]
    Unstable(PathBuf),
    #[error("integrity check failed: {0}")]
    Integrity(String),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// SQLCipher passphrase. `Debug` never prints the value.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Passphrase(pub String);

impl std::fmt::Debug for Passphrase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Passphrase(<{} chars>)", self.0.len())
    }
}

/// SQLite files start with this header; SQLCipher files look random.
pub fn is_plain_sqlite(path: &Path) -> std::io::Result<bool> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut h = [0u8; 16];
    let n = f.read(&mut h)?;
    Ok(n == 16 && &h == b"SQLite format 3\0")
}

fn check_regular(path: &Path) -> Result<(), DbError> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_file() => Ok(()),
        _ => Err(DbError::Missing(path.to_path_buf())),
    }
}

fn apply_key(conn: &Connection, key: Option<&Passphrase>) -> Result<(), DbError> {
    if let Some(k) = key {
        // Keep SQLCipher's own logging off stderr; failures are reported
        // through the returned error instead.
        let _ = conn.pragma_update(None, "cipher_log_level", "NONE");
        // Passphrase (string) form: SQLCipher derives the key with its KDF.
        conn.pragma_update(None, "key", &k.0)?;
    }
    Ok(())
}

fn validate_open(conn: &Connection, path: &Path) -> Result<(), DbError> {
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
        r.get::<_, i64>(0)
    })
    .map(|_| ())
    .map_err(|_| DbError::NotADatabase(path.to_path_buf()))
}

/// Open a vendor database for reading only.
pub fn open_read_only(path: &Path, key: Option<&Passphrase>) -> Result<Connection, DbError> {
    check_regular(path)?;
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    apply_key(&conn, key)?;
    validate_open(&conn, path)?;
    conn.pragma_update(None, "query_only", 1)?;
    Ok(conn)
}

/// Open a database for writing. Callers must have established that the owning
/// application is closed and must hold the per-library write lock.
pub fn open_read_write(path: &Path, key: Option<&Passphrase>) -> Result<Connection, DbError> {
    check_regular(path)?;
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    apply_key(&conn, key)?;
    validate_open(&conn, path)?;
    conn.busy_timeout(std::time::Duration::from_secs(2))?;
    Ok(conn)
}

/// Digest of table/column names and declared types. Contains no user data.
pub fn schema_fingerprint(conn: &Connection) -> Result<String, DbError> {
    let mut objects: Vec<(String, String, String)> = conn
        .prepare("SELECT type, name, tbl_name FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    objects.sort();
    let mut h = Sha256::new();
    for (ty, name, tbl) in &objects {
        h.update(format!("{ty}\x1f{name}\x1f{tbl}\x1e").as_bytes());
        if ty == "table" {
            let cols: Vec<(String, String, i64, i64)> = conn
                .prepare(&format!(
                    "PRAGMA table_info(\"{}\")",
                    name.replace('"', "\"\"")
                ))?
                .query_map([], |r| {
                    Ok((
                        r.get(1)?,
                        r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                        r.get(3)?,
                        r.get(5)?,
                    ))
                })?
                .collect::<Result<_, _>>()?;
            for (c, t, nn, pk) in cols {
                h.update(format!("  {c}\x1f{t}\x1f{nn}\x1f{pk}\x1e").as_bytes());
            }
        }
    }
    Ok(hex::encode(h.finalize()))
}

pub fn table_columns(conn: &Connection, table: &str) -> Result<Vec<String>, DbError> {
    Ok(conn
        .prepare(&format!(
            "PRAGMA table_info(\"{}\")",
            table.replace('"', "\"\"")
        ))?
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<Result<_, _>>()?)
}

pub fn has_table(conn: &Connection, table: &str) -> Result<bool, DbError> {
    Ok(conn.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
        [table],
        |r| r.get::<_, i64>(0),
    )? > 0)
}

pub fn quick_check(conn: &Connection) -> Result<(), DbError> {
    let res: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    if res == "ok" {
        Ok(())
    } else {
        Err(DbError::Integrity(res))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopiedFile {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbFileSet {
    pub dir: PathBuf,
    pub db_name: String,
    pub files: Vec<CopiedFile>,
}

impl DbFileSet {
    pub fn db_path(&self) -> PathBuf {
        self.dir.join(&self.db_name)
    }
}

fn set_members(db: &Path) -> Vec<PathBuf> {
    let mut v = vec![db.to_path_buf()];
    for s in ["-wal", "-shm", "-journal"] {
        let p = with_suffix(db, s);
        if p.exists() {
            v.push(p);
        }
    }
    v
}

fn hash_set(files: &[PathBuf]) -> std::io::Result<Vec<(PathBuf, String)>> {
    files
        .iter()
        .map(|f| Ok((f.clone(), sha256_file(f)?)))
        .collect()
}

/// Byte-exact copy of `db` and its `-wal`/`-shm`/`-journal` siblings into
/// `dest_dir` (which must not contain them yet). The source set is hashed
/// before and after copying; if anything changed the copy is retried, and
/// after `attempts` an error is returned. The source is never opened by SQLite.
pub fn copy_db_set(db: &Path, dest_dir: &Path, attempts: u32) -> Result<DbFileSet, DbError> {
    check_regular(db)?;
    std::fs::create_dir_all(dest_dir)?;
    for _ in 0..attempts.max(1) {
        let members = set_members(db);
        let before = hash_set(&members)?;
        let mut files = Vec::new();
        let mut ok = true;
        for (src, h) in &before {
            let name = src.file_name().unwrap().to_string_lossy().to_string();
            let dst = dest_dir.join(&name);
            if dst.exists() {
                std::fs::remove_file(&dst)?;
            }
            let size = copy_synced(src, &dst)?;
            let copied = sha256_file(&dst)?;
            if &copied != h {
                ok = false;
            }
            files.push(CopiedFile {
                name,
                size,
                sha256: copied,
            });
        }
        let after = hash_set(&set_members(db))?;
        if ok && after == before {
            crate::fsio::fsync_dir(dest_dir)?;
            return Ok(DbFileSet {
                dir: dest_dir.to_path_buf(),
                db_name: db.file_name().unwrap().to_string_lossy().to_string(),
                files,
            });
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    Err(DbError::Unstable(db.to_path_buf()))
}

/// Private, consistent, readable snapshot of a database that another program
/// may own: copy the file set into a 0700 temporary directory and open the
/// copy (where SQLite may replay the WAL without touching the original).
pub struct PrivateSnapshot {
    pub conn: Connection,
    pub files: DbFileSet,
    _dir: tempfile::TempDir,
}

pub fn private_snapshot(db: &Path, key: Option<&Passphrase>) -> Result<PrivateSnapshot, DbError> {
    let dir = tempfile::Builder::new()
        .prefix("twolibrary-snap-")
        .tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))?;
    }
    let files = copy_db_set(db, dir.path(), 5)?;
    let path = files.db_path();
    let conn = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    apply_key(&conn, key)?;
    validate_open(&conn, &path)?;
    conn.pragma_update(None, "query_only", 1)?;
    Ok(PrivateSnapshot {
        conn,
        files,
        _dir: dir,
    })
}

/// Online backup of a plain SQLite database into `dest`.
pub fn online_backup(conn: &Connection, dest: &Path) -> Result<(), DbError> {
    let mut out = Connection::open(dest)?;
    {
        let b = rusqlite::backup::Backup::new(conn, &mut out)?;
        b.run_to_completion(256, std::time::Duration::from_millis(5), None)?;
    }
    quick_check(&out)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make(path: &Path, key: Option<&str>) {
        let c = Connection::open(path).unwrap();
        if let Some(k) = key {
            c.pragma_update(None, "key", k).unwrap();
        }
        c.pragma_update(None, "journal_mode", "wal").unwrap();
        c.execute_batch(
            "CREATE TABLE t(a INTEGER PRIMARY KEY, b TEXT); INSERT INTO t(b) VALUES('x');",
        )
        .unwrap();
        // Leave the connection open so the WAL is not checkpointed.
        std::mem::forget(c);
    }

    #[test]
    fn plain_snapshot_sees_wal_and_leaves_source_alone() {
        let d = tempfile::tempdir().unwrap();
        let db = d.path().join("m.db");
        make(&db, None);
        assert!(with_suffix(&db, "-wal").exists());
        let before = sha256_file(&db).unwrap();
        let wal_before = sha256_file(&with_suffix(&db, "-wal")).unwrap();
        let snap = private_snapshot(&db, None).unwrap();
        let n: i64 = snap
            .conn
            .query_row("SELECT count(*) FROM t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
        assert_eq!(sha256_file(&db).unwrap(), before);
        assert_eq!(sha256_file(&with_suffix(&db, "-wal")).unwrap(), wal_before);
        let ro = open_read_only(&db, None).unwrap();
        assert!(ro.execute("INSERT INTO t(b) VALUES('y')", []).is_err());
        assert_eq!(
            schema_fingerprint(&ro).unwrap(),
            schema_fingerprint(&snap.conn).unwrap()
        );
    }

    #[test]
    fn encrypted_needs_the_right_passphrase() {
        let d = tempfile::tempdir().unwrap();
        let db = d.path().join("e.db");
        make(&db, Some("test-passphrase"));
        assert!(!is_plain_sqlite(&db).unwrap());
        assert!(matches!(
            open_read_only(&db, None),
            Err(DbError::NotADatabase(_))
        ));
        assert!(matches!(
            open_read_only(&db, Some(&Passphrase("nope".into()))),
            Err(DbError::NotADatabase(_))
        ));
        let k = Passphrase("test-passphrase".into());
        let s = private_snapshot(&db, Some(&k)).unwrap();
        let n: i64 = s
            .conn
            .query_row("SELECT count(*) FROM t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
        assert_eq!(format!("{k:?}"), "Passphrase(<15 chars>)");
    }
}

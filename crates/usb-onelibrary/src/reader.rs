use crate::schema::REQUIRED;
use rusqlite::{Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use twolibrary_platform::sqlite::{
    private_snapshot, schema_fingerprint, table_columns, CopiedFile, DbError, Passphrase,
};

#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    #[error("no OneLibrary database under {0} (expected PIONEER/rekordbox/exportLibrary.db)")]
    NotFound(PathBuf),
    #[error("OneLibrary database could not be opened: {0}")]
    Db(#[from] DbError),
    #[error("OneLibrary schema not recognised: table {table} lacks column {column}")]
    Schema { table: String, column: String },
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct OlTrack {
    pub content_id: u32,
    pub title: String,
    pub subtitle: String,
    pub bpmx100: u32,
    pub length_s: u32,
    pub track_no: u32,
    pub disc_no: u32,
    pub artist_id: u32,
    pub remixer_id: u32,
    pub original_artist_id: u32,
    pub composer_id: u32,
    pub album_id: u32,
    pub genre_id: u32,
    pub label_id: u32,
    pub key_id: u32,
    pub color_id: u32,
    pub image_id: u32,
    pub comment: String,
    pub rating: u32,
    pub release_year: u32,
    pub release_date: String,
    pub date_created: String,
    pub date_added: String,
    /// Device-relative POSIX path, e.g. `/Contents/A/B/x.mp3`.
    pub path: String,
    pub file_name: String,
    pub file_size: u64,
    pub file_type: u32,
    pub bitrate: u32,
    pub bit_depth: u32,
    pub sample_rate: u32,
    pub play_count: u32,
    pub master_content_id: u32,
    /// Device-relative path to `ANLZ0000.DAT`.
    pub analysis_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OlPlaylist {
    pub id: u32,
    pub parent: u32,
    pub sequence: u32,
    pub name: String,
    pub attribute: i64,
    pub is_folder: bool,
    /// Content ids ordered by `sequenceNo`; repeats preserved.
    pub entries: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OneLibrary {
    /// `PIONEER` or `.PIONEER`.
    pub root_dir: String,
    pub db_path: PathBuf,
    /// Hashes of the db/-wal/-shm files at the time of reading.
    pub files: Vec<CopiedFile>,
    pub schema_fingerprint: String,
    pub device_name: Option<String>,
    pub db_version: Option<String>,
    pub tracks: BTreeMap<u32, OlTrack>,
    pub artists: BTreeMap<u32, String>,
    /// id -> (artist id, name)
    pub albums: BTreeMap<u32, (u32, String)>,
    pub genres: BTreeMap<u32, String>,
    pub labels: BTreeMap<u32, String>,
    pub keys: BTreeMap<u32, String>,
    pub colors: BTreeMap<u32, String>,
    pub images: BTreeMap<u32, String>,
    pub playlists: BTreeMap<u32, OlPlaylist>,
    pub cue_rows: u64,
    pub warnings: Vec<String>,
}

impl OneLibrary {
    /// Digest over the logical content (not the file bytes). Two reads of an
    /// unchanged database give the same value.
    pub fn logical_digest(&self) -> String {
        #[derive(Serialize)]
        struct V<'a> {
            t: &'a BTreeMap<u32, OlTrack>,
            p: &'a BTreeMap<u32, OlPlaylist>,
            a: &'a BTreeMap<u32, String>,
            al: &'a BTreeMap<u32, (u32, String)>,
            g: &'a BTreeMap<u32, String>,
            l: &'a BTreeMap<u32, String>,
            k: &'a BTreeMap<u32, String>,
            i: &'a BTreeMap<u32, String>,
        }
        let v = V {
            t: &self.tracks,
            p: &self.playlists,
            a: &self.artists,
            al: &self.albums,
            g: &self.genres,
            l: &self.labels,
            k: &self.keys,
            i: &self.images,
        };
        hex::encode(Sha256::digest(serde_json::to_vec(&v).unwrap()))
    }

    /// Digest over the database files' bytes.
    pub fn file_digest(&self) -> String {
        let mut h = Sha256::new();
        for f in &self.files {
            if f.name.ends_with("-shm") {
                continue; // shared memory index, rewritten by readers
            }
            h.update(f.name.as_bytes());
            h.update(f.sha256.as_bytes());
        }
        hex::encode(h.finalize())
    }
}

/// Locate the OneLibrary database on a mounted stick.
pub fn locate(stick_root: &Path) -> Option<(String, PathBuf)> {
    for dir in ["PIONEER", ".PIONEER"] {
        let p = stick_root.join(dir).join("rekordbox").join(crate::DB_FILE);
        if p.is_file() {
            return Some((dir.to_string(), p));
        }
    }
    None
}

fn u(r: &Row, i: usize) -> rusqlite::Result<u32> {
    Ok(r.get::<_, Option<i64>>(i)?
        .unwrap_or(0)
        .clamp(0, u32::MAX as i64) as u32)
}
fn s(r: &Row, i: usize) -> rusqlite::Result<String> {
    // Some exporters store numbers in varchar columns and vice versa.
    Ok(match r.get_ref(i)? {
        rusqlite::types::ValueRef::Null => String::new(),
        rusqlite::types::ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned(),
        rusqlite::types::ValueRef::Integer(n) => n.to_string(),
        rusqlite::types::ValueRef::Real(f) => f.to_string(),
        rusqlite::types::ValueRef::Blob(_) => String::new(),
    })
}

fn names(conn: &Connection, sql: &str) -> rusqlite::Result<BTreeMap<u32, String>> {
    conn.prepare(sql)?
        .query_map([], |r| Ok((u(r, 0)?, s(r, 1)?)))?
        .collect()
}

pub fn read(stick_root: &Path, key: &Passphrase) -> Result<OneLibrary, ReadError> {
    let (root_dir, db_path) =
        locate(stick_root).ok_or_else(|| ReadError::NotFound(stick_root.to_path_buf()))?;
    let snap = private_snapshot(&db_path, Some(key))?;
    let mut lib = read_conn(&snap.conn)?;
    lib.root_dir = root_dir;
    lib.db_path = db_path;
    lib.files = snap.files.files.clone();
    Ok(lib)
}

pub fn read_conn(conn: &Connection) -> Result<OneLibrary, ReadError> {
    for (table, cols) in REQUIRED {
        let have: BTreeSet<String> = table_columns(conn, table)?.into_iter().collect();
        for c in *cols {
            if !have.contains(*c) {
                return Err(ReadError::Schema {
                    table: table.to_string(),
                    column: c.to_string(),
                });
            }
        }
    }
    let tx = conn.unchecked_transaction()?; // one consistent read
    let mut lib = OneLibrary {
        root_dir: String::new(),
        db_path: PathBuf::new(),
        files: vec![],
        schema_fingerprint: schema_fingerprint(conn)?,
        device_name: None,
        db_version: None,
        tracks: BTreeMap::new(),
        artists: names(conn, "SELECT artist_id, name FROM artist")?,
        albums: conn
            .prepare("SELECT album_id, artist_id, name FROM album")?
            .query_map([], |r| Ok((u(r, 0)?, (u(r, 1)?, s(r, 2)?))))?
            .collect::<rusqlite::Result<_>>()?,
        genres: names(conn, "SELECT genre_id, name FROM genre")?,
        labels: names(conn, "SELECT label_id, name FROM label")?,
        keys: names(conn, "SELECT key_id, name FROM key")?,
        colors: names(conn, "SELECT color_id, name FROM color")?,
        images: names(conn, "SELECT image_id, path FROM image")?,
        playlists: BTreeMap::new(),
        cue_rows: conn
            .query_row("SELECT count(*) FROM cue", [], |r| r.get::<_, i64>(0))
            .unwrap_or(0) as u64,
        warnings: vec![],
    };
    if let Some((d, v)) = conn
        .query_row(
            "SELECT deviceName, dbVersion FROM property LIMIT 1",
            [],
            |r| Ok((s(r, 0)?, s(r, 1)?)),
        )
        .optional()?
    {
        lib.device_name = Some(d).filter(|x| !x.is_empty());
        lib.db_version = Some(v).filter(|x| !x.is_empty());
    }
    let mut st = conn.prepare(
        "SELECT content_id, title, subtitle, bpmx100, length, trackNo, discNo, artist_id_artist, artist_id_remixer, artist_id_originalArtist, \
         artist_id_composer, album_id, genre_id, label_id, key_id, color_id, image_id, djComment, rating, releaseYear, releaseDate, dateCreated, \
         dateAdded, path, fileName, fileSize, fileType, bitrate, bitDepth, samplingRate, djPlayCount, masterContentId, analysisDataFilePath FROM content",
    )?;
    let rows = st.query_map([], |r| {
        Ok(OlTrack {
            content_id: u(r, 0)?,
            title: s(r, 1)?,
            subtitle: s(r, 2)?,
            bpmx100: u(r, 3)?,
            length_s: u(r, 4)?,
            track_no: u(r, 5)?,
            disc_no: u(r, 6)?,
            artist_id: u(r, 7)?,
            remixer_id: u(r, 8)?,
            original_artist_id: u(r, 9)?,
            composer_id: u(r, 10)?,
            album_id: u(r, 11)?,
            genre_id: u(r, 12)?,
            label_id: u(r, 13)?,
            key_id: u(r, 14)?,
            color_id: u(r, 15)?,
            image_id: u(r, 16)?,
            comment: s(r, 17)?,
            rating: u(r, 18)?,
            release_year: u(r, 19)?,
            release_date: s(r, 20)?,
            date_created: s(r, 21)?,
            date_added: s(r, 22)?,
            path: s(r, 23)?,
            file_name: s(r, 24)?,
            file_size: r.get::<_, Option<i64>>(25)?.unwrap_or(0).max(0) as u64,
            file_type: u(r, 26)?,
            bitrate: u(r, 27)?,
            bit_depth: u(r, 28)?,
            sample_rate: u(r, 29)?,
            play_count: u(r, 30)?,
            master_content_id: u(r, 31)?,
            analysis_path: s(r, 32)?,
        })
    })?;
    for t in rows {
        let t = t?;
        lib.tracks.insert(t.content_id, t);
    }
    drop(st);

    let mut pls: BTreeMap<u32, OlPlaylist> = conn
        .prepare(
            "SELECT playlist_id, playlist_id_parent, sequenceNo, name, attribute FROM playlist",
        )?
        .query_map([], |r| {
            Ok(OlPlaylist {
                id: u(r, 0)?,
                parent: u(r, 1)?,
                sequence: u(r, 2)?,
                name: s(r, 3)?,
                attribute: r.get::<_, Option<i64>>(4)?.unwrap_or(-1),
                is_folder: false,
                entries: vec![],
            })
        })?
        .map(|r| r.map(|p| (p.id, p)))
        .collect::<rusqlite::Result<_>>()?;
    let mut entries: BTreeMap<u32, Vec<(u32, u32)>> = BTreeMap::new();
    let mut st =
        conn.prepare("SELECT playlist_id, content_id, sequenceNo FROM playlist_content")?;
    for row in st.query_map([], |r| Ok((u(r, 0)?, u(r, 1)?, u(r, 2)?)))? {
        let (p, c, n) = row?;
        entries.entry(p).or_default().push((n, c));
    }
    drop(st);
    let parents: BTreeSet<u32> = pls.values().map(|p| p.parent).collect();
    let mut warnings = Vec::new();
    for p in pls.values_mut() {
        let mut e = entries.remove(&p.id).unwrap_or_default();
        e.sort_by_key(|(n, _)| *n);
        let seqs: BTreeSet<u32> = e.iter().map(|(n, _)| *n).collect();
        if seqs.len() != e.len() {
            warnings.push(format!(
                "playlist {:?} has repeated sequence numbers; order follows the stored order",
                p.name
            ));
        }
        p.entries = e.into_iter().map(|(_, c)| c).collect();
        // `attribute` is 1 for folders in rekordbox-written exports (and in
        // baken's writer); the meaning of other values is not documented.
        p.is_folder = match p.attribute {
            1 => true,
            0 => false,
            other => {
                let folder = parents.contains(&p.id) && p.entries.is_empty();
                warnings.push(format!(
                    "playlist {:?} has undocumented attribute {other}; treated as {}",
                    p.name,
                    if folder { "folder" } else { "playlist" }
                ));
                folder
            }
        };
        if p.is_folder && !p.entries.is_empty() {
            warnings.push(format!(
                "folder {:?} also lists {} tracks; they are ignored",
                p.name,
                p.entries.len()
            ));
            p.entries.clear();
        }
    }
    if !entries.is_empty() {
        warnings.push(format!(
            "{} playlist entry groups refer to missing playlists",
            entries.len()
        ));
    }
    for p in pls.values() {
        if p.parent != 0 && !pls.contains_key(&p.parent) {
            warnings.push(format!(
                "playlist {:?} refers to missing parent {}",
                p.name, p.parent
            ));
        }
        let missing = p
            .entries
            .iter()
            .filter(|c| !lib.tracks.contains_key(c))
            .count();
        if missing > 0 {
            warnings.push(format!(
                "playlist {:?} refers to {missing} missing tracks",
                p.name
            ));
        }
    }
    lib.playlists = pls;
    lib.warnings = warnings;
    tx.finish()?;
    Ok(lib)
}

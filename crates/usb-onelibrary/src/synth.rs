//! Writes a OneLibrary database from an in-memory [`OneLibrary`], encrypted
//! with a caller-supplied passphrase. Used to build synthetic, redistributable
//! test sticks; TwoLibrary does not write OneLibrary databases to user media.

use crate::reader::OneLibrary;
use rusqlite::{params, Connection};
use std::path::Path;

/// Write `lib` to `path`. With `leave_wal`, the connection is leaked so that
/// committed data stays in `-wal` (as exporters leave it), which exercises
/// the reader's WAL handling.
pub fn write_db(
    path: &Path,
    passphrase: &str,
    lib: &OneLibrary,
    leave_wal: bool,
) -> rusqlite::Result<()> {
    let conn = Connection::open(path)?;
    conn.pragma_update(None, "key", passphrase)?;
    conn.pragma_update(None, "journal_mode", "wal")?;
    conn.execute_batch(crate::schema::DDL)?;
    let tx = conn.unchecked_transaction()?;
    {
        let mut c = tx.prepare(&format!(
            "INSERT INTO content VALUES ({})",
            vec!["?"; 46].join(",")
        ))?;
        for t in lib.tracks.values() {
            let nz = |v: u32| (v != 0).then_some(v);
            c.execute(rusqlite::params_from_iter([
                rusqlite::types::Value::from(t.content_id as i64),
                t.title.clone().into(),
                rusqlite::types::Value::Null,
                t.subtitle.clone().into(),
                (t.bpmx100 as i64).into(),
                (t.length_s as i64).into(),
                (t.track_no as i64).into(),
                (t.disc_no as i64).into(),
                nz(t.artist_id).map(|v| v as i64).into(),
                nz(t.remixer_id).map(|v| v as i64).into(),
                nz(t.original_artist_id).map(|v| v as i64).into(),
                nz(t.composer_id).map(|v| v as i64).into(),
                rusqlite::types::Value::Null,
                nz(t.album_id).map(|v| v as i64).into(),
                nz(t.genre_id).map(|v| v as i64).into(),
                nz(t.label_id).map(|v| v as i64).into(),
                nz(t.key_id).map(|v| v as i64).into(),
                (t.color_id as i64).into(),
                nz(t.image_id).map(|v| v as i64).into(),
                t.comment.clone().into(),
                (t.rating as i64).into(),
                (t.release_year as i64).into(),
                t.release_date.clone().into(),
                t.date_created.clone().into(),
                t.date_added.clone().into(),
                t.path.clone().into(),
                t.file_name.clone().into(),
                (t.file_size as i64).into(),
                (t.file_type as i64).into(),
                (t.bitrate as i64).into(),
                (t.bit_depth as i64).into(),
                (t.sample_rate as i64).into(),
                String::new().into(),
                (t.play_count as i64).into(),
                1i64.into(),
                1i64.into(),
                String::new().into(),
                1i64.into(),
                (t.master_content_id as i64).into(),
                t.analysis_path.clone().into(),
                41i64.into(),
                0i64.into(),
                0i64.into(),
                rusqlite::types::Value::Null,
                rusqlite::types::Value::Null,
                rusqlite::types::Value::Null,
            ]))?;
        }
        for (table, rows) in [
            ("genre", &lib.genres),
            ("label", &lib.labels),
            ("key", &lib.keys),
            ("color", &lib.colors),
            ("image", &lib.images),
        ] {
            let col = if table == "image" { "path" } else { "name" };
            let mut st = tx.prepare(&format!(
                "INSERT INTO {table}({table}_id, {col}) VALUES (?, ?)"
            ))?;
            for (i, n) in rows {
                st.execute(params![i, n])?;
            }
        }
        let mut st = tx.prepare("INSERT INTO artist VALUES (?, ?, NULL)")?;
        for (i, n) in &lib.artists {
            st.execute(params![i, n])?;
        }
        let mut st = tx.prepare("INSERT INTO album VALUES (?, ?, ?, NULL, 0, NULL)")?;
        for (i, (a, n)) in &lib.albums {
            st.execute(params![i, n, a])?;
        }
        let mut st = tx.prepare("INSERT INTO playlist VALUES (?, ?, ?, NULL, ?, ?)")?;
        let mut en = tx.prepare("INSERT INTO playlist_content VALUES (?, ?, ?)")?;
        for p in lib.playlists.values() {
            st.execute(params![p.id, p.sequence, p.name, p.attribute, p.parent])?;
            for (n, c) in p.entries.iter().enumerate() {
                en.execute(params![p.id, c, n as i64 + 1])?;
            }
        }
        tx.execute(
            "INSERT INTO property VALUES (?, '1000', ?, '2026-12-02', 0, 0)",
            params![
                lib.device_name
                    .clone()
                    .unwrap_or_else(|| "TWOLIBRARY-TEST".into()),
                lib.tracks.len() as i64
            ],
        )?;
    }
    tx.commit()?;
    if leave_wal {
        std::mem::forget(conn);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::{OlPlaylist, OlTrack};
    use std::collections::BTreeMap;
    use twolibrary_platform::sqlite::Passphrase;

    pub fn sample() -> OneLibrary {
        let mut lib = OneLibrary {
            root_dir: "PIONEER".into(),
            db_path: Default::default(),
            files: vec![],
            schema_fingerprint: String::new(),
            device_name: Some("TEST".into()),
            db_version: Some("1000".into()),
            tracks: BTreeMap::new(),
            artists: [(1, "Tone Generator".to_string())].into(),
            albums: [(1, (1, "Sines".to_string()))].into(),
            genres: [(1, "Test".to_string())].into(),
            labels: BTreeMap::new(),
            keys: [(1, "Am".to_string())].into(),
            colors: (1..=8).map(|i| (i, format!("c{i}"))).collect(),
            images: BTreeMap::new(),
            playlists: BTreeMap::new(),
            cue_rows: 0,
            warnings: vec![],
        };
        for i in 1..=3u32 {
            lib.tracks.insert(
                i,
                OlTrack {
                    content_id: i,
                    title: format!("Tone {i}"),
                    artist_id: 1,
                    album_id: 1,
                    genre_id: 1,
                    key_id: 1,
                    bpmx100: 12000,
                    length_s: 1,
                    path: format!("/Contents/Tone Generator/Sines/tone{i}.wav"),
                    file_name: format!("tone{i}.wav"),
                    file_type: 11,
                    analysis_path: format!("/PIONEER/USBANLZ/P000/{i:08X}/ANLZ0000.DAT"),
                    date_added: "2026-12-02".into(),
                    ..Default::default()
                },
            );
        }
        lib.playlists.insert(
            1,
            OlPlaylist {
                id: 1,
                parent: 0,
                sequence: 1,
                name: "Folder".into(),
                attribute: 1,
                is_folder: true,
                entries: vec![],
            },
        );
        lib.playlists.insert(
            2,
            OlPlaylist {
                id: 2,
                parent: 1,
                sequence: 1,
                name: "Set ü".into(),
                attribute: 0,
                is_folder: false,
                entries: vec![3, 1, 3, 2],
            },
        );
        lib
    }

    #[test]
    fn round_trip_through_encrypted_wal_db() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("PIONEER/rekordbox");
        std::fs::create_dir_all(&dir).unwrap();
        let lib = sample();
        write_db(&dir.join(crate::DB_FILE), "test-key", &lib, true).unwrap();
        assert!(dir.join("exportLibrary.db-wal").exists());
        let before = std::fs::read(dir.join("exportLibrary.db-wal")).unwrap();
        let got = crate::read(d.path(), &Passphrase("test-key".into())).unwrap();
        assert_eq!(got.tracks, lib.tracks);
        assert_eq!(got.playlists, lib.playlists);
        assert!(got.warnings.is_empty(), "{:?}", got.warnings);
        assert_eq!(got.logical_digest(), {
            let mut l = lib.clone();
            l.files = got.files.clone();
            l.logical_digest()
        });
        // The stick's WAL is untouched by reading.
        assert_eq!(
            std::fs::read(dir.join("exportLibrary.db-wal")).unwrap(),
            before
        );
        assert!(crate::read(d.path(), &Passphrase("wrong".into())).is_err());
    }
}

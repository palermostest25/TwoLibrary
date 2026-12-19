//! Synthetic djay libraries for tests: the YapDatabase core tables and
//! records shaped like the published djay 5 records. Not a djay 6 capture.

use crate::library::*;
use crate::tsaf::{encode, Document, Object, Value};
use rusqlite::{params, Connection};
use std::path::Path;

pub const YAP_SCHEMA: &str = r#"
CREATE TABLE "yap2" ("extension" CHAR NOT NULL, "key" CHAR NOT NULL, "data" BLOB, PRIMARY KEY ("extension", "key"));
CREATE TABLE "database2" ("rowid" INTEGER PRIMARY KEY, "collection" CHAR NOT NULL, "key" CHAR NOT NULL, "data" BLOB, "metadata" BLOB);
CREATE UNIQUE INDEX "true_primary_key" ON "database2" ( "collection", "key" );
"#;

pub fn obj(class: &str, fields: Vec<(&str, Value)>) -> Value {
    Value::Object(Object {
        class: class.into(),
        fields: fields
            .into_iter()
            .map(|(k, v)| (Some(k.to_string()), v))
            .collect(),
    })
}

fn blob(root: Value) -> Vec<u8> {
    encode(&Document {
        version: (3, 3),
        root,
    })
    .expect("synthetic records encode")
}

pub fn title_id(key: &str, title: &str, artist: &str, dur: f32) -> Value {
    obj(
        "ADCMediaItemTitleID",
        vec![
            ("uuid", Value::Str(key.into())),
            ("title", Value::Str(title.into())),
            ("artist", Value::Str(artist.into())),
            ("duration", Value::f32(dur)),
        ],
    )
}

pub fn cue_point(time: f32, end: f32, number: u32, comment: Option<&str>) -> Value {
    let mut f = vec![("time", Value::f32(time)), ("endTime", Value::f32(end))];
    if let Some(c) = comment {
        f.push(("comment", Value::Str(c.into())));
    }
    f.push(("number", Value::int(number)));
    obj("ADCCuePoint", f)
}

pub struct SynthLibrary {
    pub conn: Connection,
    next_rowid: i64,
}

impl SynthLibrary {
    pub fn create(path: &Path) -> rusqlite::Result<Self> {
        let conn = Connection::open(path)?;
        conn.execute_batch("PRAGMA journal_mode=wal;")?;
        conn.execute_batch(YAP_SCHEMA)?;
        conn.execute("INSERT INTO yap2 VALUES ('', 'snapshot', 1)", [])?;
        Ok(SynthLibrary {
            conn,
            next_rowid: 1,
        })
    }

    pub fn put(&mut self, collection: &str, key: &str, root: Value) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO database2(rowid, collection, key, data, metadata) VALUES (?1, ?2, ?3, ?4, NULL)",
            params![self.next_rowid, collection, key, blob(root)],
        )?;
        self.next_rowid += 1;
        Ok(())
    }

    pub fn add_track(
        &mut self,
        key: &str,
        title: &str,
        artist: &str,
        dur: f32,
        file_url: &str,
    ) -> rusqlite::Result<()> {
        self.put(TITLE_IDS, key, title_id(key, title, artist, dur))?;
        self.put(
            "localMediaItemLocations",
            key,
            obj(
                "ADCMediaItemLocation",
                vec![
                    ("uuid", Value::Str(key.into())),
                    (
                        "titleIDs",
                        Value::Array {
                            tag: 0x0b,
                            items: vec![title_id(key, title, artist, dur)],
                        },
                    ),
                    (
                        "sourceURIs",
                        Value::Array {
                            tag: 0x0b,
                            items: vec![Value::Url(file_url.into())],
                        },
                    ),
                ],
            ),
        )?;
        self.put(
            ANALYZED,
            key,
            obj(
                "ADCMediaItemAnalyzedData",
                vec![("uuid", Value::Str(key.into())), ("bpm", Value::f32(120.0))],
            ),
        )
    }

    pub fn set_cues(
        &mut self,
        key: &str,
        title: &str,
        artist: &str,
        dur: f32,
        cues: Vec<Value>,
    ) -> rusqlite::Result<()> {
        self.put(
            USER_DATA,
            key,
            obj(
                "ADCMediaItemUserData",
                vec![
                    ("uuid", Value::Str(key.into())),
                    (
                        "userChangedCloudKeys",
                        Value::Array {
                            tag: 0x0b,
                            items: vec![Value::Str("cuePoints".into())],
                        },
                    ),
                    (
                        "titleIDs",
                        Value::Array {
                            tag: 0x0b,
                            items: vec![title_id(key, title, artist, dur)],
                        },
                    ),
                    (
                        "cuePoints",
                        Value::Array {
                            tag: 0x0a,
                            items: cues,
                        },
                    ),
                    ("playCount", Value::int(0)),
                ],
            ),
        )
    }

    pub fn add_playlist(
        &mut self,
        uuid: &str,
        name: &str,
        parent: &str,
        ty: u32,
        entries: &[(&str, &str)],
    ) -> rusqlite::Result<()> {
        for (item, track) in entries {
            self.put(
                PLAYLIST_ITEMS,
                item,
                obj(
                    "ADCMediaItemPlaylistItem",
                    vec![
                        ("uuid", Value::Str(item.to_string())),
                        ("playlistUUID", Value::Str(uuid.into())),
                        ("mediaItemUUID", Value::Str(track.to_string())),
                    ],
                ),
            )?;
        }
        self.put(
            PLAYLISTS,
            uuid,
            obj(
                "ADCMediaItemPlaylist",
                vec![
                    ("uuid", Value::Str(uuid.into())),
                    ("name", Value::Str(name.into())),
                    ("parentUUID", Value::Str(parent.into())),
                    ("type", Value::int(ty)),
                    (
                        "itemUUIDs",
                        Value::Array {
                            tag: 0x0c,
                            items: entries
                                .iter()
                                .map(|(i, _)| Value::Str(i.to_string()))
                                .collect(),
                        },
                    ),
                ],
            ),
        )
    }
}

/// Root container uuid used by the synthetic libraries.
pub const ROOT: &str = "E831FDE7-06E8-4D3B-A166-EDCE56BF5B89";

/// A small library: 3 tracks with cues, a folder with one playlist (with a
/// repeated track) and one top-level playlist.
pub fn small_library(path: &Path, music_dir: &str) -> rusqlite::Result<SynthLibrary> {
    let mut l = SynthLibrary::create(path)?;
    for (i, key) in ["a1", "b2", "c3"].iter().enumerate() {
        let url = format!("file://{music_dir}/tone%20{}.wav", i + 1);
        l.add_track(
            key,
            &format!("Tone {}", i + 1),
            "Tone Generator",
            60.0,
            &url,
        )?;
    }
    l.set_cues(
        "a1",
        "Tone 1",
        "Tone Generator",
        60.0,
        vec![
            cue_point(1.0, -1.0, 0, None),
            cue_point(10.5, -1.0, 1, Some("Drop")),
        ],
    )?;
    l.set_cues(
        "b2",
        "Tone 2",
        "Tone Generator",
        60.0,
        vec![cue_point(2.0, 6.0, 2, None)],
    )?;
    l.add_playlist("F-1", "Sets", ROOT, 3, &[])?;
    l.add_playlist(
        "P-1",
        "Friday",
        "F-1",
        1,
        &[("I-1", "a1"), ("I-2", "b2"), ("I-3", "a1")],
    )?;
    l.add_playlist(
        "P-2",
        "All",
        ROOT,
        1,
        &[("I-4", "a1"), ("I-5", "b2"), ("I-6", "c3")],
    )?;
    Ok(l)
}

/// Seed a browser, independently of the writer, with one native playlist.
/// Uses the documented YapDatabase page, map and edge table layouts, plus
/// `mediaItems` collection records and `mediaItemPlaylistItemMediaItem` edges.
pub fn seed_browser(
    l: &mut SynthLibrary,
    id: &str,
    name: &str,
    entries: &[(&str, &str)],
) -> rusqlite::Result<()> {
    let c = &l.conn;
    for view in ["view_mediaItemPlaylistsView", "view_mediaItemPlaylistView"] {
        c.execute_batch(&format!(
            r#"CREATE TABLE {view}_map(rowid INTEGER PRIMARY KEY, pageKey CHAR NOT NULL);
CREATE TABLE {view}_page(pageKey CHAR PRIMARY KEY, "group" CHAR NOT NULL, prevPageKey CHAR, count INTEGER, data BLOB);"#
        ))?;
    }
    c.execute_batch(
        "CREATE TABLE relationship_relationship(rowid INTEGER PRIMARY KEY, name CHAR NOT NULL, src INTEGER NOT NULL, dst BLOB NOT NULL, rules INTEGER, manual INTEGER);
CREATE TABLE secondaryIndex_mediaItemPlaylistIndex(rowid INTEGER PRIMARY KEY, name TEXT);
CREATE TABLE secondaryIndex_mediaItemLocationIndex(rowid INTEGER PRIMARY KEY, fileName TEXT);",
    )?;
    // Materialize `mediaItems` rows for tracks already seeded in `mediaItemTitleIDs`.
    let existing_titles: Vec<(String, Vec<u8>)> = {
        let mut st = l
            .conn
            .prepare("SELECT key, data FROM database2 WHERE collection = ?1")?;
        let rows = st.query_map([TITLE_IDS], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for (tkey, tdata) in existing_titles {
        let has_media: i64 = l.conn.query_row(
            "SELECT count(*) FROM database2 WHERE collection = ?1 AND key = ?2",
            params![MEDIA_ITEMS, &tkey],
            |r| r.get(0),
        )?;
        if has_media == 0 {
            let decoded = crate::tsaf::decode(&tdata).ok();
            let title_str = decoded
                .as_ref()
                .and_then(|d| d.root.as_object()?.str("title").map(String::from))
                .unwrap_or_else(|| tkey.clone());
            let mut fields = vec![("uuid", Value::Str(tkey.clone()))];
            if let Some(d) = decoded {
                fields.push(("titleID", d.root));
            }
            fields.push(("title", Value::Str(title_str)));
            fields.push(("originSourceID", Value::Str("file".into())));
            fields.push(("contentType", Value::Str("public.audio".into())));
            l.put(MEDIA_ITEMS, &tkey, obj("ADCMediaItem", fields))?;
        }
    }
    let root = crate::index::ROOT;
    l.put(
        PLAYLISTS,
        root,
        obj(
            "ADCMediaItemPlaylist",
            vec![
                ("uuid", Value::Str(root.into())),
                ("name", Value::Str("Playlists".into())),
                ("type", Value::int(0)),
                (
                    "childUUIDs",
                    Value::Array {
                        tag: 0x0c,
                        items: vec![Value::Str(id.into())],
                    },
                ),
            ],
        ),
    )?;
    let parent = l.conn.last_insert_rowid();
    l.add_playlist(id, name, root, 1, entries)?;
    let db = &l.conn;
    let pl = db.last_insert_rowid();
    db.execute(
        "INSERT INTO secondaryIndex_mediaItemPlaylistIndex VALUES(?, ?)",
        params![pl, name],
    )?;
    db.execute(
        "INSERT INTO view_mediaItemPlaylistsView_map VALUES(?, 'one')",
        [pl],
    )?;
    db.execute(
        r#"INSERT INTO view_mediaItemPlaylistsView_page VALUES('one', ?, NULL, 1, ?)"#,
        params![root, pl.to_le_bytes()],
    )?;
    db.execute(
        "INSERT INTO relationship_relationship(name, src, dst, rules, manual) VALUES('mediaItemPlaylistParent', ?1, ?2, 4, 0), ('mediaItemPlaylistChild', ?2, ?1, 2, 0)",
        params![pl, parent],
    )?;
    let mut data = Vec::new();
    for (key, track) in entries {
        let item: i64 = db.query_row(
            "SELECT rowid FROM database2 WHERE collection = ? AND key = ?",
            params![PLAYLIST_ITEMS, key],
            |r| r.get(0),
        )?;
        db.execute(
            "INSERT INTO view_mediaItemPlaylistView_map VALUES(?, 'contents')",
            [item],
        )?;
        db.execute(
            "INSERT INTO relationship_relationship(name, src, dst, rules, manual) VALUES('mediaItemPlaylistItem', ?1, ?2, 2, 0), ('mediaItemPlaylistItemPlaylist', ?2, ?1, 4, 0)",
            params![pl, item],
        )?;
        if let Ok(media) = db.query_row(
            "SELECT rowid FROM database2 WHERE collection = ? AND key = ?",
            params![MEDIA_ITEMS, track],
            |r| r.get::<_, i64>(0),
        ) {
            db.execute(
                "INSERT INTO relationship_relationship(name, src, dst, rules, manual) VALUES('mediaItemPlaylistItemMediaItem', ?1, ?2, 4, 0)",
                params![item, media],
            )?;
        }
        data.extend(item.to_le_bytes());
    }
    if !entries.is_empty() {
        db.execute(
            r#"INSERT INTO view_mediaItemPlaylistView_page VALUES('contents', ?, NULL, ?, ?)"#,
            params![id, entries.len() as i64, data],
        )?;
    }
    Ok(())
}

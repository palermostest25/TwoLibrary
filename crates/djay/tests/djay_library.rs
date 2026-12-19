use std::collections::BTreeSet;
use twolibrary_core::compat::{Capability, CapabilitySet};
use twolibrary_core::cue::{Cue, CueKind, CueSlotKey};
use twolibrary_core::model::{PlaylistKind, Side};
use twolibrary_core::plan::{Action, CueChange, Op};
use twolibrary_djay::library::read_path;
use twolibrary_djay::synth::small_library;
use twolibrary_djay::writer::{apply_ops, DjayWriteSetup, WriteError};
use twolibrary_platform::process::FixedProbe;
use twolibrary_platform::txn::TxnError;

fn lib() -> (tempfile::TempDir, std::path::PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("MediaLibrary.db");
    let l = small_library(&db, "/Users/test/Music").unwrap();
    drop(l);
    (d, db)
}

fn all() -> CapabilitySet {
    Capability::ALL.iter().copied().collect()
}

fn op(action: Action, requires: Vec<Capability>) -> Op {
    Op {
        op_id: "djay-0001".into(),
        target: Side::Djay,
        requires,
        action,
        depends_on: vec![],
        reason: "test".into(),
        label: String::new(),
    }
}

#[test]
fn reads_tracks_cues_and_playlists() {
    let (_d, db) = lib();
    let r = read_path(&db, Default::default()).unwrap();
    let s = &r.snapshot;
    assert_eq!(s.tracks.len(), 3);
    assert_eq!(
        s.tracks["a1"].local_path.as_deref(),
        Some("/Users/test/Music/tone 1.wav")
    );
    assert!(s.tracks["a1"].analysis_ref.is_some());
    let a1 = &s.cues["a1"];
    assert_eq!(a1.len(), 2);
    assert_eq!(a1[1].label.as_deref(), Some("Drop"));
    assert_eq!(a1[1].start_us, 10_500_000);
    let b2 = &s.cues["b2"];
    assert_eq!(b2[0].kind, CueKind::HotLoop);
    assert_eq!(b2[0].end_us, Some(6_000_000));
    assert_eq!(s.cues["c3"].len(), 0);
    let fri = &s.playlists["P-1"];
    assert_eq!(fri.parent_native_id.as_deref(), Some("F-1"));
    let e: Vec<&str> = fri
        .entries
        .iter()
        .map(|e| e.track_native_id.as_str())
        .collect();
    assert_eq!(e, ["a1", "b2", "a1"]);
    assert!(fri.is_writable());
    assert_eq!(s.playlists["F-1"].kind, PlaylistKind::Folder);
    assert!(
        !s.playlists["F-1"].is_writable(),
        "djay folders are read-only until validated"
    );
    assert_eq!(s.playlists["P-2"].parent_native_id, None);
    assert!(r.facts.editable_user_data.contains("a1"));
}

fn setup<'a>(
    d: &'a std::path::Path,
    db: &'a std::path::Path,
    probe: &'a FixedProbe,
    caps: &'a CapabilitySet,
) -> DjayWriteSetup<'a> {
    DjayWriteSetup {
        db_path: db,
        probe,
        backup_root: d,
        journal_dir: d,
        plan_id: "test",
        capabilities: caps,
    }
}

#[test]
fn writes_refused_without_capability() {
    let (d, db) = lib();
    let probe = FixedProbe {
        rekordbox: Ok(false),
        djay: Ok(false),
    };
    let none = CapabilitySet::new();
    let o = op(
        Action::RenamePlaylist {
            playlist_native_id: "P-1".into(),
            canonical: uuid::Uuid::nil(),
            expected: "Friday".into(),
            desired: "X".into(),
        },
        vec![Capability::RenamePlaylist],
    );
    assert!(matches!(
        apply_ops(&setup(d.path(), &db, &probe, &none), &[o]),
        Err(WriteError::NotValidated { .. })
    ));
}

#[test]
fn cue_update_add_remove_in_place() {
    let (d, db) = lib();
    let before = read_path(&db, Default::default()).unwrap().snapshot;
    let probe = FixedProbe {
        rekordbox: Ok(false),
        djay: Ok(false),
    };
    let caps = all();
    let a1 = &before.cues["a1"];
    let mut moved = a1[0].clone();
    moved.start_us = 2_500_000;
    let newc = Cue {
        kind: CueKind::HotCue,
        slot: Some(5),
        start_us: 30_000_000,
        end_us: None,
        label: Some("New".into()),
        color: None,
        source_key: None,
        native: Default::default(),
    };
    let changes = vec![
        CueChange {
            key: CueSlotKey::Hot(0),
            before: Some(a1[0].clone()),
            after: Some(moved),
        },
        CueChange {
            key: CueSlotKey::Hot(1),
            before: Some(a1[1].clone()),
            after: None,
        },
        CueChange {
            key: CueSlotKey::Hot(5),
            before: None,
            after: Some(newc.clone()),
        },
    ];
    let o = op(
        Action::UpdateCues {
            track_native_id: "a1".into(),
            canonical: uuid::Uuid::nil(),
            changes,
        },
        vec![Capability::WriteHotCues, Capability::WriteCueLabels],
    );
    apply_ops(&setup(d.path(), &db, &probe, &caps), &[o]).unwrap();
    let after = read_path(&db, Default::default()).unwrap().snapshot;
    let a1 = &after.cues["a1"];
    assert_eq!(a1.len(), 2);
    assert_eq!(a1[0].start_us, 2_500_000);
    assert_eq!(a1[1].slot, Some(5));
    assert_eq!(a1[1].label.as_deref(), Some("New"));
    // Everything else identical.
    assert_eq!(after.cues["b2"], before.cues["b2"]);
    assert_eq!(after.tracks, before.tracks);
    assert_eq!(after.playlists, before.playlists);
}

#[test]
fn cue_record_created_for_track_without_one() {
    let (d, db) = lib();
    let probe = FixedProbe {
        rekordbox: Ok(false),
        djay: Ok(false),
    };
    let caps = all();
    let c = Cue {
        kind: CueKind::HotLoop,
        slot: Some(2),
        start_us: 1_000_000,
        end_us: Some(3_000_000),
        label: None,
        color: None,
        source_key: None,
        native: Default::default(),
    };
    let o = op(
        Action::UpdateCues {
            track_native_id: "c3".into(),
            canonical: uuid::Uuid::nil(),
            changes: vec![CueChange {
                key: CueSlotKey::Hot(2),
                before: None,
                after: Some(c),
            }],
        },
        vec![Capability::WriteHotCues, Capability::WriteLoops],
    );
    apply_ops(&setup(d.path(), &db, &probe, &caps), &[o]).unwrap();
    let after = read_path(&db, Default::default()).unwrap().snapshot;
    assert_eq!(after.cues["c3"][0].end_us, Some(3_000_000));
}

#[test]
fn stale_precondition_rolls_back_everything() {
    let (d, db) = lib();
    let probe = FixedProbe {
        rekordbox: Ok(false),
        djay: Ok(false),
    };
    let caps = all();
    let before_bytes = twolibrary_platform::txn::logical_digest(
        &twolibrary_platform::sqlite::open_read_only(&db, None).unwrap(),
        &|_, _| false,
    )
    .unwrap();
    let ok = op(
        Action::RenamePlaylist {
            playlist_native_id: "P-2".into(),
            canonical: uuid::Uuid::nil(),
            expected: "All".into(),
            desired: "Everything".into(),
        },
        vec![Capability::RenamePlaylist],
    );
    let stale = op(
        Action::RenamePlaylist {
            playlist_native_id: "P-1".into(),
            canonical: uuid::Uuid::nil(),
            expected: "Not the name".into(),
            desired: "X".into(),
        },
        vec![Capability::RenamePlaylist],
    );
    let r = apply_ops(&setup(d.path(), &db, &probe, &caps), &[ok, stale]);
    assert!(matches!(r, Err(WriteError::Txn(TxnError::Precondition(_)))));
    let after_bytes = twolibrary_platform::txn::logical_digest(
        &twolibrary_platform::sqlite::open_read_only(&db, None).unwrap(),
        &|_, _| false,
    )
    .unwrap();
    assert_eq!(before_bytes, after_bytes);
}

#[test]
fn playlist_entries_create_rename_move_delete() {
    let (d, db) = lib();
    let probe = FixedProbe {
        rekordbox: Ok(false),
        djay: Ok(false),
    };
    let caps = all();
    let before = read_path(&db, Default::default()).unwrap().snapshot;
    let keep: BTreeSet<String> = before.playlists["P-1"]
        .entries
        .iter()
        .map(|e| e.occurrence_id.clone())
        .collect();
    let ops = vec![
        op(
            Action::SetPlaylistEntries {
                playlist_native_id: "P-1".into(),
                canonical: uuid::Uuid::nil(),
                expected: vec!["a1".into(), "b2".into(), "a1".into()],
                desired: vec!["c3".into(), "a1".into(), "a1".into()],
            },
            vec![Capability::WritePlaylistEntries],
        ),
        op(
            Action::CreatePlaylist {
                canonical: uuid::Uuid::from_u128(7),
                parent_native_id: Some("F-1".into()),
                name: "New list".into(),
                kind: PlaylistKind::Static,
                entries: vec!["b2".into(), "b2".into()],
            },
            vec![Capability::CreatePlaylist, Capability::WritePlaylistEntries],
        ),
        op(
            Action::MovePlaylist {
                playlist_native_id: "P-2".into(),
                canonical: uuid::Uuid::nil(),
                expected_parent: None,
                desired_parent: Some("F-1".into()),
            },
            vec![Capability::MovePlaylist],
        ),
    ];
    let res = apply_ops(&setup(d.path(), &db, &probe, &caps), &ops).unwrap();
    let after = read_path(&db, Default::default()).unwrap().snapshot;
    let p1 = &after.playlists["P-1"];
    let e: Vec<&str> = p1
        .entries
        .iter()
        .map(|e| e.track_native_id.as_str())
        .collect();
    assert_eq!(e, ["c3", "a1", "a1"]);
    // Both a1 occurrences kept their native ids.
    let ids: BTreeSet<String> = p1.entries.iter().map(|e| e.occurrence_id.clone()).collect();
    assert_eq!(ids.intersection(&keep).count(), 2);
    let new_id = &res.created[&uuid::Uuid::from_u128(7)];
    assert_eq!(
        after.playlists[new_id].parent_native_id.as_deref(),
        Some("F-1")
    );
    assert_eq!(
        after.playlists["P-2"].parent_native_id.as_deref(),
        Some("F-1")
    );
    // Delete the created playlist.
    let del = op(
        Action::DeletePlaylist {
            playlist_native_id: new_id.clone(),
            canonical: uuid::Uuid::nil(),
            expected_name: "New list".into(),
            expected_entries: vec!["b2".into(), "b2".into()],
        },
        vec![Capability::DeletePlaylist],
    );
    apply_ops(&setup(d.path(), &db, &probe, &caps), &[del]).unwrap();
    let after = read_path(&db, Default::default()).unwrap().snapshot;
    assert!(!after.playlists.contains_key(new_id));
    assert_eq!(after.tracks, before.tracks);
}

#[test]
fn running_djay_blocks_writes() {
    let (d, db) = lib();
    let probe = FixedProbe {
        rekordbox: Ok(false),
        djay: Ok(true),
    };
    let caps = all();
    let o = op(
        Action::RenamePlaylist {
            playlist_native_id: "P-1".into(),
            canonical: uuid::Uuid::nil(),
            expected: "Friday".into(),
            desired: "X".into(),
        },
        vec![Capability::RenamePlaylist],
    );
    assert!(matches!(
        apply_ops(&setup(d.path(), &db, &probe, &caps), &[o]),
        Err(WriteError::Txn(TxnError::AppRunning(_)))
    ));
}

/// macOS bookmark data with the given path components (minimal `book` layout).
fn bookmark(parts: &[&str]) -> Vec<u8> {
    let mut data: Vec<u8> = vec![0; 4]; // first-TOC offset placeholder
    let mut offs = Vec::new();
    for p in parts {
        offs.push(data.len() as u32);
        data.extend((p.len() as u32).to_le_bytes());
        data.extend(0x0101u32.to_le_bytes());
        data.extend(p.as_bytes());
        while data.len() % 4 != 0 {
            data.push(0);
        }
    }
    let arr = data.len() as u32;
    data.extend(((offs.len() * 4) as u32).to_le_bytes());
    data.extend(0x0601u32.to_le_bytes());
    for o in &offs {
        data.extend(o.to_le_bytes());
    }
    let toc = data.len() as u32;
    data.extend(32u32.to_le_bytes()); // toc size
    data.extend(0xffff_fffeu32.to_le_bytes());
    data.extend(1u32.to_le_bytes()); // identifier
    data.extend(0u32.to_le_bytes()); // next toc
    data.extend(1u32.to_le_bytes()); // count
    data.extend(0x1004u32.to_le_bytes());
    data.extend(arr.to_le_bytes());
    data.extend(0u32.to_le_bytes());
    data[0..4].copy_from_slice(&toc.to_le_bytes());
    let mut out = b"book".to_vec();
    out.extend(((48 + data.len()) as u32).to_le_bytes());
    out.extend(0x1004_0000u32.to_le_bytes());
    out.extend(48u32.to_le_bytes());
    out.resize(48, 0);
    out.extend(data);
    out
}

#[test]
fn bookmark_paths_are_extracted() {
    let b = bookmark(&["Users", "dj", "Music", "Track One.mp3"]);
    assert_eq!(
        twolibrary_djay::library::bookmark_path(&b).as_deref(),
        Some("/Users/dj/Music/Track One.mp3")
    );
    assert_eq!(twolibrary_djay::library::bookmark_path(b"nope"), None);
}

/// A layout unlike djay 5's: renamed collections, a location that only has
/// bookmark data, a file URL in an unfamiliar field, and cue records whose
/// tracks have no title record (their title lives inside the cue record).
#[test]
fn reads_unfamiliar_layouts_by_record_class() {
    use twolibrary_djay::synth::{cue_point, obj, title_id, SynthLibrary};
    use twolibrary_djay::tsaf::Value;
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("MediaLibrary.db");
    let mut l = SynthLibrary::create(&db).unwrap();
    l.put("titleIDsV2", "k1", title_id("k1", "One", "Artist", 200.0))
        .unwrap();
    l.put(
        "fileLocations",
        "k1",
        obj(
            "ADCMediaItemLocation",
            vec![
                ("uuid", Value::Str("k1".into())),
                (
                    "bookmark",
                    Value::Data(bookmark(&["Users", "dj", "Music", "One.mp3"])),
                ),
            ],
        ),
    )
    .unwrap();
    l.put(
        "fileLocations",
        "k2",
        obj(
            "ADCMediaItemLocation",
            vec![
                ("uuid", Value::Str("k2".into())),
                (
                    "originalFileURL",
                    Value::Url("file:///Users/dj/Music/Two%20Song.flac".into()),
                ),
            ],
        ),
    )
    .unwrap();
    // k3 only exists as a cue record that embeds its title.
    l.set_cues(
        "k3",
        "Three",
        "Other",
        180.0,
        vec![cue_point(1.0, -1.0, 0, None)],
    )
    .unwrap();
    // k4 is a cue record without any identity: not a track.
    l.put(
        "mediaItemUserData",
        "k4",
        obj(
            "ADCMediaItemUserData",
            vec![
                ("uuid", Value::Str("k4".into())),
                (
                    "cuePoints",
                    Value::Array {
                        tag: 0x0a,
                        items: vec![cue_point(2.0, -1.0, 1, None)],
                    },
                ),
            ],
        ),
    )
    .unwrap();
    drop(l);
    let r = read_path(&db, Default::default()).unwrap();
    let s = &r.snapshot;
    assert_eq!(
        r.facts.collections.title_ids,
        vec!["titleIDsV2".to_string()]
    );
    assert_eq!(
        r.facts.collections.locations,
        vec!["fileLocations".to_string()]
    );
    let ids: Vec<&str> = s.tracks.keys().map(|k| k.as_str()).collect();
    assert_eq!(ids, vec!["k1", "k2", "k3"]);
    assert_eq!(s.tracks["k1"].title.as_deref(), Some("One"));
    assert_eq!(
        s.tracks["k1"].local_path.as_deref(),
        Some("/Users/dj/Music/One.mp3")
    );
    assert_eq!(
        s.tracks["k2"].local_path.as_deref(),
        Some("/Users/dj/Music/Two Song.flac")
    );
    assert_eq!(s.tracks["k3"].title.as_deref(), Some("Three"));
    assert_eq!(s.tracks["k3"].duration_ms, Some(180_000));
    assert_eq!(s.cues["k3"].len(), 1);
    assert!(!s.cues.contains_key("k4"));
    assert!(s.warnings.iter().any(|w| w.contains("1 djay cue records")));
}

/// Text with multi-byte characters anywhere in a record must not crash the
/// reader (regression: byte slicing inside a character).
#[test]
fn multibyte_text_in_records() {
    use twolibrary_djay::synth::{obj, title_id, SynthLibrary};
    use twolibrary_djay::tsaf::Value;
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("MediaLibrary.db");
    let mut l = SynthLibrary::create(&db).unwrap();
    for (i, t) in [
        "日本語の曲",
        "Café del Mar",
        "Ünïcödé ★",
        "fil\u{e9}:x",
        "/Users/é/ß.mp3",
    ]
    .iter()
    .enumerate()
    {
        let k = format!("k{i}");
        l.put(
            "mediaItemTitleIDs",
            &k,
            title_id(&k, t, "Ärtist 名前", 100.0),
        )
        .unwrap();
        l.put(
            "localMediaItemLocations",
            &k,
            obj(
                "ADCMediaItemLocation",
                vec![
                    ("uuid", Value::Str(k.clone())),
                    ("note", Value::Str(t.to_string())),
                    (
                        "sourceURIs",
                        Value::Array {
                            tag: 0x0b,
                            items: vec![Value::Url(format!("file:///Users/dj/{t}.mp3"))],
                        },
                    ),
                ],
            ),
        )
        .unwrap();
    }
    drop(l);
    let r = read_path(&db, Default::default()).unwrap();
    assert_eq!(r.snapshot.tracks.len(), 5);
    assert_eq!(
        r.snapshot.tracks["k0"].local_path.as_deref(),
        Some("/Users/dj/日本語の曲.mp3")
    );
}

/// A library with three tracks and the given playlist records (no parent
/// field when `parent` is None).
fn layout_library(
    records: &[(&str, &str, Option<&str>, u32)],
) -> (tempfile::TempDir, std::path::PathBuf) {
    use twolibrary_djay::library::PLAYLISTS;
    use twolibrary_djay::synth::{obj, SynthLibrary};
    use twolibrary_djay::tsaf::Value;
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("MediaLibrary.db");
    let mut l = SynthLibrary::create(&db).unwrap();
    for (i, key) in ["a1", "b2", "c3"].iter().enumerate() {
        let url = format!("file:///Users/test/Music/tone%20{}.wav", i + 1);
        l.add_track(
            key,
            &format!("Tone {}", i + 1),
            "Tone Generator",
            60.0,
            &url,
        )
        .unwrap();
    }
    for (uuid, name, parent, ty) in records {
        let mut fields = vec![
            ("uuid", Value::Str(uuid.to_string())),
            ("name", Value::Str(name.to_string())),
        ];
        if let Some(p) = parent {
            fields.push(("parentUUID", Value::Str(p.to_string())));
        }
        fields.push(("type", Value::int(*ty)));
        fields.push((
            "itemUUIDs",
            Value::Array {
                tag: 0x0c,
                items: vec![],
            },
        ));
        l.put(PLAYLISTS, uuid, obj("ADCMediaItemPlaylist", fields))
            .unwrap();
    }
    drop(l);
    (d, db)
}

fn create_top_level(d: &std::path::Path, db: &std::path::Path) -> String {
    let probe = FixedProbe {
        rekordbox: Ok(false),
        djay: Ok(false),
    };
    let caps = all();
    let create = op(
        Action::CreatePlaylist {
            canonical: uuid::Uuid::from_u128(9),
            parent_native_id: None,
            name: "From rekordbox".into(),
            kind: PlaylistKind::Static,
            entries: vec!["a1".into(), "c3".into()],
        },
        vec![Capability::CreatePlaylist, Capability::WritePlaylistEntries],
    );
    let res = apply_ops(&setup(d, db, &probe, &caps), &[create]).expect("top-level create works");
    res.created[&uuid::Uuid::from_u128(9)].clone()
}

#[test]
fn top_level_container_kept_among_the_playlists() {
    // The library's only "playlist" record is the container itself.
    let (d, db) = layout_library(&[("ROOTREC", "", None, 0)]);
    let before = read_path(&db, Default::default()).unwrap();
    assert!(
        before.snapshot.playlists.is_empty(),
        "the container is not a playlist"
    );
    let id = create_top_level(d.path(), &db);
    let after = read_path(&db, Default::default()).unwrap();
    let p = &after.snapshot.playlists[&id];
    assert_eq!(p.parent_native_id, None, "shown at the top level");
    assert_eq!(
        after.facts.raw_parent.get(&id).map(String::as_str),
        Some("ROOTREC")
    );
    assert_eq!(p.entries.len(), 2);
}

#[test]
fn top_level_playlists_without_a_parent_field() {
    let (d, db) = layout_library(&[("P-1", "Existing", None, 1)]);
    let before = read_path(&db, Default::default()).unwrap();
    assert_eq!(before.snapshot.playlists.len(), 1);
    let id = create_top_level(d.path(), &db);
    let after = read_path(&db, Default::default()).unwrap();
    assert_eq!(after.snapshot.playlists.len(), 2);
    assert_eq!(after.snapshot.playlists[&id].parent_native_id, None);
    assert!(
        !after.facts.raw_parent.contains_key(&id),
        "no parent field, like the others"
    );
}

fn indexed_library() -> (tempfile::TempDir, std::path::PathBuf) {
    use twolibrary_djay::synth::{seed_browser, SynthLibrary};
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("MediaLibrary.db");
    let mut l = SynthLibrary::create(&db).unwrap();
    l.conn
        .execute(
            "UPDATE yap2 SET data = 10 WHERE extension = '' AND key = 'snapshot'",
            [],
        )
        .unwrap();
    for (i, key) in ["a1", "b2", "c3"].iter().enumerate() {
        let url = format!("file:///Users/test/Music/tone%20{}.wav", i + 1);
        l.add_track(
            key,
            &format!("Tone {}", i + 1),
            "Tone Generator",
            60.0,
            &url,
        )
        .unwrap();
    }
    seed_browser(&mut l, "P-orig", "Playlist 1", &[("i1", "a1")]).unwrap();
    drop(l);
    (d, db)
}

fn read_view_rowids(conn: &rusqlite::Connection, view: &str, group: &str) -> Vec<i64> {
    struct PageRow {
        key: String,
        prev: Option<String>,
        cnt: i64,
        data: Option<Vec<u8>>,
    }
    let mut stmt = conn
        .prepare(&format!(
            r#"SELECT pageKey, prevPageKey, count, data FROM {view}_page WHERE "group" = ?1"#
        ))
        .unwrap();
    let rows: Vec<PageRow> = stmt
        .query_map([group], |r| {
            Ok(PageRow {
                key: r.get(0)?,
                prev: r.get(1)?,
                cnt: r.get(2)?,
                data: r.get(3)?,
            })
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    if rows.is_empty() {
        return vec![];
    }
    let mut by_prev: std::collections::BTreeMap<Option<String>, PageRow> = Default::default();
    for row in rows {
        let p = row.prev.clone().filter(|s| !s.is_empty());
        assert!(
            by_prev.insert(p, row).is_none(),
            "duplicate prevPageKey in {view}/{group}"
        );
    }
    let mut out = Vec::new();
    let mut cur: Option<String> = None;
    let mut visited = 0usize;
    while let Some(row) = by_prev.get(&cur) {
        visited += 1;
        let bytes = row.data.as_deref().unwrap_or(&[]);
        assert_eq!(bytes.len(), (row.cnt as usize) * 8);
        for chunk in bytes.chunks_exact(8) {
            let rid = i64::from_le_bytes(chunk.try_into().unwrap());
            let mapped: String = conn
                .query_row(
                    &format!("SELECT pageKey FROM {view}_map WHERE rowid = ?1"),
                    [rid],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(&mapped, &row.key, "map mismatch for rowid {rid}");
            out.push(rid);
        }
        cur = Some(row.key.clone());
    }
    assert_eq!(visited, by_prev.len(), "broken prevPageKey chain");
    out
}

#[test]
fn browser_index_create_update_rename_delete_and_yap2_snapshot() {
    let (d, db) = indexed_library();
    let probe = FixedProbe {
        rekordbox: Ok(false),
        djay: Ok(false),
    };
    let caps = all();

    // Create one populated playlist and one empty playlist.
    let c1 = uuid::Uuid::from_u128(101);
    let c2 = uuid::Uuid::from_u128(102);
    let res = apply_ops(
        &setup(d.path(), &db, &probe, &caps),
        &[
            op(
                Action::CreatePlaylist {
                    canonical: c1,
                    parent_native_id: None,
                    name: "Club Set".into(),
                    kind: PlaylistKind::Static,
                    entries: vec!["a1".into(), "b2".into(), "a1".into()],
                },
                vec![Capability::CreatePlaylist, Capability::WritePlaylistEntries],
            ),
            op(
                Action::CreatePlaylist {
                    canonical: c2,
                    parent_native_id: None,
                    name: "Empty Set".into(),
                    kind: PlaylistKind::Static,
                    entries: vec![],
                },
                vec![Capability::CreatePlaylist, Capability::WritePlaylistEntries],
            ),
        ],
    )
    .unwrap();
    let id1 = res.created[&c1].clone();
    let id2 = res.created[&c2].clone();

    let after = read_path(&db, Default::default()).unwrap();
    let idx = after.snapshot.playlist_index.as_ref().unwrap();
    assert!(idx.problem.is_none(), "{:?}", idx.problem);
    assert!(idx.unlisted.is_empty(), "{:?}", idx.unlisted);
    assert!(idx.inconsistent.is_empty(), "{:?}", idx.inconsistent);
    assert!(after.snapshot.listed(&id1));
    assert!(after.snapshot.listed(&id2));

    // Verify SQLite browser tables directly.
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        let snap_n: i64 = conn
            .query_row(
                "SELECT data FROM yap2 WHERE extension='' AND key='snapshot'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(snap_n, 11, "yap2 snapshot incremented");
        let root_rids = read_view_rowids(
            &conn,
            "view_mediaItemPlaylistsView",
            twolibrary_djay::index::ROOT,
        );
        assert_eq!(root_rids.len(), 3);
        let item_rids = read_view_rowids(&conn, "view_mediaItemPlaylistView", &id1);
        assert_eq!(item_rids.len(), 3);
        let empty_rids = read_view_rowids(&conn, "view_mediaItemPlaylistView", &id2);
        assert!(empty_rids.is_empty());
        let pl1_rid: i64 = conn
            .query_row(
                "SELECT rowid FROM database2 WHERE collection='mediaItemPlaylists' AND key=?1",
                [&id1],
                |r| r.get(0),
            )
            .unwrap();
        let sec_name: String = conn
            .query_row(
                "SELECT name FROM secondaryIndex_mediaItemPlaylistIndex WHERE rowid=?1",
                [pl1_rid],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(sec_name, "Club Set");
        let edge_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM relationship_relationship WHERE name='mediaItemPlaylistItem' AND src=?1",
                [pl1_rid],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(edge_count, 3);
    }

    // Rename + clear entries on id1, delete id2.
    apply_ops(
        &setup(d.path(), &db, &probe, &caps),
        &[
            op(
                Action::RenamePlaylist {
                    playlist_native_id: id1.clone(),
                    canonical: c1,
                    expected: "Club Set".into(),
                    desired: "Peak Hour".into(),
                },
                vec![Capability::RenamePlaylist],
            ),
            op(
                Action::SetPlaylistEntries {
                    playlist_native_id: id1.clone(),
                    canonical: c1,
                    expected: vec!["a1".into(), "b2".into(), "a1".into()],
                    desired: vec![],
                },
                vec![Capability::WritePlaylistEntries],
            ),
            op(
                Action::DeletePlaylist {
                    playlist_native_id: id2.clone(),
                    canonical: c2,
                    expected_name: "Empty Set".into(),
                    expected_entries: vec![],
                },
                vec![Capability::DeletePlaylist],
            ),
        ],
    )
    .unwrap();

    let after = read_path(&db, Default::default()).unwrap();
    assert_eq!(after.snapshot.playlists[&id1].name, "Peak Hour");
    assert!(after.snapshot.playlists[&id1].entries.is_empty());
    assert!(!after.snapshot.playlists.contains_key(&id2));
    let idx = after.snapshot.playlist_index.as_ref().unwrap();
    assert!(idx.unlisted.is_empty() && idx.inconsistent.is_empty());

    let conn = rusqlite::Connection::open(&db).unwrap();
    assert_eq!(
        read_view_rowids(
            &conn,
            "view_mediaItemPlaylistsView",
            twolibrary_djay::index::ROOT
        )
        .len(),
        2
    );
    assert!(read_view_rowids(&conn, "view_mediaItemPlaylistView", &id1).is_empty());
    let pl1_rid: i64 = conn
        .query_row(
            "SELECT rowid FROM database2 WHERE collection='mediaItemPlaylists' AND key=?1",
            [&id1],
            |r| r.get(0),
        )
        .unwrap();
    let sec_name: String = conn
        .query_row(
            "SELECT name FROM secondaryIndex_mediaItemPlaylistIndex WHERE rowid=?1",
            [pl1_rid],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(sec_name, "Peak Hour");
}

#[test]
fn browser_index_handles_multipage_views_over_fifty_items() {
    let (d, db) = indexed_library();
    let probe = FixedProbe {
        rekordbox: Ok(false),
        djay: Ok(false),
    };
    let caps = all();

    // 65 playlists (>50 per YapDatabase page) and one playlist with 65 entries.
    let big_entries: Vec<String> = (0..65)
        .map(|i| {
            match i % 3 {
                0 => "a1",
                1 => "b2",
                _ => "c3",
            }
            .to_string()
        })
        .collect();
    let mut ops = Vec::new();
    for i in 0..65u128 {
        ops.push(op(
            Action::CreatePlaylist {
                canonical: uuid::Uuid::from_u128(1000 + i),
                parent_native_id: None,
                name: format!("List {i:02}"),
                kind: PlaylistKind::Static,
                entries: if i == 0 {
                    big_entries.clone()
                } else {
                    vec!["a1".into()]
                },
            },
            vec![Capability::CreatePlaylist, Capability::WritePlaylistEntries],
        ));
    }
    let res = apply_ops(&setup(d.path(), &db, &probe, &caps), &ops).unwrap();
    let big_id = &res.created[&uuid::Uuid::from_u128(1000)];

    let after = read_path(&db, Default::default()).unwrap();
    let idx = after.snapshot.playlist_index.as_ref().unwrap();
    assert!(idx.problem.is_none(), "{:?}", idx.problem);
    assert!(idx.unlisted.is_empty());
    assert!(idx.inconsistent.is_empty());
    assert_eq!(after.snapshot.playlists.len(), 66);
    assert_eq!(after.snapshot.playlists[big_id].entries.len(), 65);

    let conn = rusqlite::Connection::open(&db).unwrap();
    let root_pages: i64 = conn
        .query_row(
            r#"SELECT COUNT(*) FROM view_mediaItemPlaylistsView_page WHERE "group"=?1"#,
            [twolibrary_djay::index::ROOT],
            |r| r.get(0),
        )
        .unwrap();
    assert!(root_pages >= 2, "expected multiple root pages");
    assert_eq!(
        read_view_rowids(
            &conn,
            "view_mediaItemPlaylistsView",
            twolibrary_djay::index::ROOT
        )
        .len(),
        66
    );
    let item_pages: i64 = conn
        .query_row(
            r#"SELECT COUNT(*) FROM view_mediaItemPlaylistView_page WHERE "group"=?1"#,
            [big_id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(item_pages >= 2, "expected multiple item pages");
    assert_eq!(
        read_view_rowids(&conn, "view_mediaItemPlaylistView", big_id).len(),
        65
    );
}

#[test]
fn browser_index_tolerates_quirks_and_repairs_unlisted_playlists() {
    use twolibrary_djay::library::{PLAYLISTS, PLAYLIST_ITEMS};
    use twolibrary_djay::synth::obj;
    use twolibrary_djay::tsaf::Value;

    let (d, db) = indexed_library();
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        // Quirk 1: empty-string prevPageKey instead of NULL.
        conn.execute(
            "UPDATE view_mediaItemPlaylistsView_page SET prevPageKey = '' WHERE prevPageKey IS NULL",
            [],
        )
        .unwrap();
        // Quirk 2: extra nullable column in secondaryIndex_mediaItemPlaylistIndex.
        conn.execute(
            "ALTER TABLE secondaryIndex_mediaItemPlaylistIndex ADD COLUMN extra TEXT",
            [],
        )
        .unwrap();
        // Quirk 3: non-playlist system rowid present in root view page.
        let sys_rid: i64 = conn
            .query_row(
                "SELECT rowid FROM database2 WHERE collection='mediaItemTitleIDs' LIMIT 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        conn.execute(
            r#"INSERT INTO view_mediaItemPlaylistsView_page(pageKey, "group", prevPageKey, count, data) VALUES ('sys-page', 'system-group', '', 1, ?1)"#,
            [sys_rid.to_le_bytes()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO view_mediaItemPlaylistsView_map(rowid, pageKey) VALUES (?1, 'sys-page')",
            [sys_rid],
        )
        .unwrap();

        // Simulate two playlists written by v0.4.3 directly into database2 without index rows:
        // one with parentUUID = ROOT + extra TSAF metadata, and one missing parentUUID.
        let enc = |root| {
            twolibrary_djay::tsaf::encode(&twolibrary_djay::tsaf::Document {
                version: (3, 3),
                root,
            })
            .unwrap()
        };
        let item_a = obj(
            "ADCMediaItemPlaylistItem",
            vec![
                ("uuid", Value::Str("unlisted-item-1".into())),
                ("playlistUUID", Value::Str("U-1".into())),
                ("mediaItemUUID", Value::Str("b2".into())),
            ],
        );
        conn.execute(
            "INSERT INTO database2(collection, key, data, metadata) VALUES (?1, ?2, ?3, X'')",
            rusqlite::params![PLAYLIST_ITEMS, "unlisted-item-1", enc(item_a)],
        )
        .unwrap();
        let p_with_parent = obj(
            "ADCMediaItemPlaylist",
            vec![
                ("uuid", Value::Str("U-1".into())),
                ("name", Value::Str("Unlisted With Extra".into())),
                (
                    "parentUUID",
                    Value::Str(twolibrary_djay::index::ROOT.into()),
                ),
                ("type", Value::int(1)),
                ("modificationDate", Value::f32(1_700_000_000.0)),
                (
                    "itemUUIDs",
                    Value::Array {
                        tag: 0x0c,
                        items: vec![Value::Str("unlisted-item-1".into())],
                    },
                ),
            ],
        );
        conn.execute(
            "INSERT INTO database2(collection, key, data, metadata) VALUES (?1, ?2, ?3, X'')",
            rusqlite::params![PLAYLISTS, "U-1", enc(p_with_parent)],
        )
        .unwrap();
        let p_no_parent = obj(
            "ADCMediaItemPlaylist",
            vec![
                ("uuid", Value::Str("U-2".into())),
                ("name", Value::Str("Unlisted No Parent".into())),
                ("type", Value::int(1)),
                (
                    "itemUUIDs",
                    Value::Array {
                        tag: 0x0c,
                        items: vec![],
                    },
                ),
            ],
        );
        conn.execute(
            "INSERT INTO database2(collection, key, data, metadata) VALUES (?1, ?2, ?3, X'')",
            rusqlite::params![PLAYLISTS, "U-2", enc(p_no_parent)],
        )
        .unwrap();
    }

    let before = read_path(&db, Default::default()).unwrap();
    let idx = before.snapshot.playlist_index.as_ref().unwrap();
    assert!(idx.problem.is_none(), "{:?}", idx.problem);
    assert!(idx.inconsistent.is_empty(), "{:?}", idx.inconsistent);
    assert!(before.snapshot.listed("P-orig"));
    assert!(!before.snapshot.listed("U-1"));
    assert!(!before.snapshot.listed("U-2"));
    assert!(before.snapshot.playlists["U-1"].is_writable());
    assert!(before.snapshot.playlists["U-2"].is_writable());

    let probe = FixedProbe {
        rekordbox: Ok(false),
        djay: Ok(false),
    };
    let caps = all();
    apply_ops(
        &setup(d.path(), &db, &probe, &caps),
        &[
            op(
                Action::RepairPlaylist {
                    playlist_native_id: "U-1".into(),
                    canonical: uuid::Uuid::from_u128(201),
                    expected_name: "Unlisted With Extra".into(),
                    expected_entries: vec!["b2".into()],
                },
                vec![Capability::CreatePlaylist, Capability::WritePlaylistEntries],
            ),
            op(
                Action::RepairPlaylist {
                    playlist_native_id: "U-2".into(),
                    canonical: uuid::Uuid::from_u128(202),
                    expected_name: "Unlisted No Parent".into(),
                    expected_entries: vec![],
                },
                vec![Capability::CreatePlaylist, Capability::WritePlaylistEntries],
            ),
        ],
    )
    .unwrap();

    let after = read_path(&db, Default::default()).unwrap();
    let idx = after.snapshot.playlist_index.as_ref().unwrap();
    assert!(idx.problem.is_none());
    assert!(idx.unlisted.is_empty(), "{:?}", idx.unlisted);
    assert!(idx.inconsistent.is_empty(), "{:?}", idx.inconsistent);
    assert!(after.snapshot.listed("P-orig"));
    assert!(after.snapshot.listed("U-1"));
    assert!(after.snapshot.listed("U-2"));
    assert_eq!(
        after.facts.raw_parent.get("U-2").map(String::as_str),
        Some(twolibrary_djay::index::ROOT),
        "missing parentUUID healed during repair"
    );
}

#[test]
fn register_track_writes_media_items_entities_locations_edges_and_invalidates_yap2() {
    use twolibrary_core::cue::{Cue, CueKind, CueSlotKey};
    use twolibrary_core::plan::CueChange;
    use twolibrary_djay::library::{ALBUMS, ARTISTS, MEDIA_ITEMS, PLAYLISTS};
    use twolibrary_djay::tsaf;

    let (d, db) = indexed_library();
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        for (ext, tag) in [
            ("mediaItemsView", "12"),
            ("mediaView", "12"),
            ("searchIndex", "12"),
            ("relationship", "12"),
            ("mediaItemPlaylistView", "12"),
            ("cloudKit", "keep-ck-7"),
        ] {
            conn.execute(
                "INSERT INTO yap2(extension, key, data) VALUES (?1, 'versionTag', ?2)",
                rusqlite::params![ext, tag],
            )
            .unwrap();
        }
    }

    let probe = FixedProbe {
        rekordbox: Ok(false),
        djay: Ok(false),
    };
    let caps = all();
    let track_canon = uuid::Uuid::from_u128(301);
    let track_key = "0123456789abcdef0123456789abcdef".to_string();
    let pl_canon = uuid::Uuid::from_u128(302);
    let cue = Cue {
        kind: CueKind::HotCue,
        slot: Some(0),
        start_us: 3_500_000,
        end_us: None,
        label: Some("Intro".into()),
        color: None,
        source_key: None,
        native: Default::default(),
    };

    let res = apply_ops(
        &setup(d.path(), &db, &probe, &caps),
        &[
            op(
                Action::CreatePlaylist {
                    canonical: pl_canon,
                    parent_native_id: None,
                    name: "Breakbeat".into(),
                    kind: PlaylistKind::Static,
                    entries: vec!["a1".into(), track_key.clone()],
                },
                vec![Capability::CreatePlaylist, Capability::WritePlaylistEntries],
            ),
            op(
                Action::UpdateCues {
                    track_native_id: track_key.clone(),
                    canonical: track_canon,
                    changes: vec![CueChange {
                        key: CueSlotKey::Hot(0),
                        before: None,
                        after: Some(cue),
                    }],
                },
                vec![Capability::WriteHotCues, Capability::WriteCueLabels],
            ),
            // Placed last intentionally to verify writer executes RegisterTrack first.
            op(
                Action::RegisterTrack {
                    canonical: track_canon,
                    source_native_id: Some("rb-99".into()),
                    target_native_id: track_key.clone(),
                    materialize_only: false,
                    title: "Amen Break".into(),
                    artist: Some("The Winstons".into()),
                    album: Some("Color Him Father".into()),
                    duration_ms: Some(156_500),
                    local_path: Some("/Users/dj/Music/Amen Break.mp3".into()),
                },
                vec![Capability::RegisterTrack],
            ),
        ],
    )
    .unwrap();

    assert_eq!(res.registered.get(&track_canon), Some(&track_key));
    let pl_id = res.created[&pl_canon].clone();

    let after = read_path(&db, Default::default()).unwrap();
    let idx = after.snapshot.playlist_index.as_ref().unwrap();
    assert!(idx.problem.is_none(), "{:?}", idx.problem);
    assert!(idx.unlisted.is_empty(), "{:?}", idx.unlisted);
    assert!(idx.inconsistent.is_empty(), "{:?}", idx.inconsistent);
    assert!(
        idx.incomplete_playlists.is_empty(),
        "{:?}",
        idx.incomplete_playlists
    );
    assert!(
        idx.missing_media_items.is_empty(),
        "{:?}",
        idx.missing_media_items
    );

    let t = &after.snapshot.tracks[&track_key];
    assert_eq!(t.title.as_deref(), Some("Amen Break"));
    assert_eq!(t.artist.as_deref(), Some("The Winstons"));
    assert_eq!(t.album.as_deref(), Some("Color Him Father"));
    assert_eq!(
        t.local_path.as_deref(),
        Some("/Users/dj/Music/Amen Break.mp3")
    );
    assert_eq!(
        t.location_raw.as_deref(),
        Some("file:///Users/dj/Music/Amen%20Break.mp3")
    );
    assert_eq!(after.snapshot.cues[&track_key].len(), 1);
    assert_eq!(after.snapshot.playlists[&pl_id].entries.len(), 2);

    let conn = rusqlite::Connection::open(&db).unwrap();
    // Verify ADCMediaItem fields, artist/album rows, location index, media edges, root childUUIDs, yap2.
    let item_blob: Vec<u8> = conn
        .query_row(
            "SELECT data FROM database2 WHERE collection=?1 AND key=?2",
            rusqlite::params![MEDIA_ITEMS, &track_key],
            |r| r.get(0),
        )
        .unwrap();
    let item_doc = tsaf::decode(&item_blob).unwrap();
    let item_obj = item_doc.root.as_object().unwrap();
    assert_eq!(item_obj.class, "ADCMediaItem");
    assert_eq!(item_obj.str("originSourceID"), Some("file"));
    assert_eq!(item_obj.str("contentType"), Some("public.mp3"));
    assert!(item_obj.get("addedDate").is_some());
    // Verified against djay Pro 6.0.2 ARMediaLibraryData: artistUUIDs MUST be
    // NSOrderedSet (0x0c), never NSSet (0x0b), or setupSearchIndexExtension crashes.
    assert!(
        matches!(
            item_obj.get("artistUUIDs"),
            Some(tsaf::Value::Array {
                tag: tsaf::TAG_ORDERED_SET,
                items
            }) if items.len() == 1
        ),
        "artistUUIDs must use NSOrderedSet tag 0x0c, got: {:?}",
        item_obj.get("artistUUIDs")
    );

    let loc_blob: Vec<u8> = conn
        .query_row(
            "SELECT data FROM database2 WHERE collection='localMediaItemLocations' AND key=?1",
            [&track_key],
            |r| r.get(0),
        )
        .unwrap();
    let loc_doc = tsaf::decode(&loc_blob).unwrap();
    let loc_obj = loc_doc.root.as_object().unwrap();
    assert!(
        matches!(
            loc_obj.get("titleIDs"),
            Some(tsaf::Value::Array {
                tag: tsaf::TAG_SET,
                ..
            })
        ),
        "titleIDs must use NSSet tag 0x0b"
    );
    assert!(
        matches!(
            loc_obj.get("sourceURIs"),
            Some(tsaf::Value::Array {
                tag: tsaf::TAG_SET,
                items
            }) if items.contains(&tsaf::Value::Url("third-party:rekordbox:track:rb-99".into()))
                && items.contains(&tsaf::Value::Url("file:///Users/dj/Music/Amen%20Break.mp3".into()))
        ),
        "sourceURIs must use NSSet tag 0x0b with both third-party:rekordbox and file:// URIs, got: {:?}",
        loc_obj.get("sourceURIs")
    );

    let ud_blob: Vec<u8> = conn
        .query_row(
            "SELECT data FROM database2 WHERE collection='mediaItemUserData' AND key=?1",
            [&track_key],
            |r| r.get(0),
        )
        .unwrap();
    let ud_doc = tsaf::decode(&ud_blob).unwrap();
    assert!(matches!(
        ud_doc.root.as_object().unwrap().get("cuePoints"),
        Some(tsaf::Value::Array {
            tag: tsaf::TAG_ARRAY,
            ..
        })
    ));

    let artists_n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM database2 WHERE collection=?1",
            [ARTISTS],
            |r| r.get(0),
        )
        .unwrap();
    let albums_n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM database2 WHERE collection=?1",
            [ALBUMS],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(artists_n, 1);
    assert_eq!(albums_n, 1);

    let loc_rid: i64 = conn
        .query_row(
            "SELECT rowid FROM database2 WHERE collection='localMediaItemLocations' AND key=?1",
            [&track_key],
            |r| r.get(0),
        )
        .unwrap();
    let loc_name: String = conn
        .query_row(
            "SELECT fileName FROM secondaryIndex_mediaItemLocationIndex WHERE rowid=?1",
            [loc_rid],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(loc_name, "Amen Break.mp3");

    let media_rid: i64 = conn
        .query_row(
            "SELECT rowid FROM database2 WHERE collection='mediaItems' AND key=?1",
            [&track_key],
            |r| r.get(0),
        )
        .unwrap();
    let media_edges: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM relationship_relationship WHERE name='mediaItemPlaylistItemMediaItem' AND CAST(dst AS INTEGER)=?1",
            [media_rid],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(media_edges, 1);

    let root_blob: Vec<u8> = conn
        .query_row(
            "SELECT data FROM database2 WHERE collection=?1 AND key=?2",
            rusqlite::params![PLAYLISTS, twolibrary_djay::index::ROOT],
            |r| r.get(0),
        )
        .unwrap();
    let root_doc = tsaf::decode(&root_blob).unwrap();
    let children: Vec<&str> = root_doc
        .root
        .as_object()
        .unwrap()
        .get("childUUIDs")
        .unwrap()
        .as_items()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(children.contains(&"P-orig"), "{children:?}");
    assert!(children.contains(&pl_id.as_str()), "{children:?}");

    for ext in [
        "mediaItemsView",
        "mediaView",
        "searchIndex",
        "relationship",
        "mediaItemPlaylistView",
    ] {
        let tag: String = conn
            .query_row(
                "SELECT data FROM yap2 WHERE extension=?1 AND key='versionTag'",
                [ext],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(tag, "0", "expected versionTag reset for {ext}");
    }
    let ck_tag: String = conn
        .query_row(
            "SELECT data FROM yap2 WHERE extension='cloudKit' AND key='versionTag'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ck_tag, "keep-ck-7", "cloudKit versionTag must not change");
}

#[test]
fn repair_listed_incomplete_playlist_materializes_media_item_and_preserves_bookmark() {
    use twolibrary_djay::tsaf::{self, Value};

    let (d, db) = indexed_library();
    let bookmark_bytes = b"book-preserved-macos-bookmark-blob".to_vec();
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        // Attach a macOS urlBookmarkData to a1's localMediaItemLocations row,
        // and strip a1 from mediaItems + strip P-orig's mediaItemPlaylistItemMediaItem edge
        // (simulating the blank playlist rows produced by v0.5.0).
        let loc_blob: Vec<u8> = conn
            .query_row(
                "SELECT data FROM database2 WHERE collection='localMediaItemLocations' AND key='a1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let mut loc_doc = tsaf::decode(&loc_blob).unwrap();
        loc_doc
            .root
            .as_object_mut()
            .unwrap()
            .set("urlBookmarkData", Value::Data(bookmark_bytes.clone()));
        let updated_loc = tsaf::encode(&loc_doc).unwrap();
        conn.execute(
            "UPDATE database2 SET data=?1 WHERE collection='localMediaItemLocations' AND key='a1'",
            [updated_loc],
        )
        .unwrap();
        conn.execute(
            "DELETE FROM database2 WHERE collection='mediaItems' AND key='a1'",
            [],
        )
        .unwrap();
        conn.execute(
            "DELETE FROM relationship_relationship WHERE name='mediaItemPlaylistItemMediaItem'",
            [],
        )
        .unwrap();
    }

    let before = read_path(&db, Default::default()).unwrap();
    let idx = before.snapshot.playlist_index.as_ref().unwrap();
    assert!(idx.inconsistent.is_empty(), "{:?}", idx.inconsistent);
    assert!(idx.unlisted.is_empty(), "{:?}", idx.unlisted);
    assert!(idx.missing_media_items.contains("a1"));
    assert!(idx.incomplete_playlists.contains("P-orig"));

    let probe = FixedProbe {
        rekordbox: Ok(false),
        djay: Ok(false),
    };
    let caps = all();
    apply_ops(
        &setup(d.path(), &db, &probe, &caps),
        &[
            op(
                Action::RegisterTrack {
                    canonical: uuid::Uuid::from_u128(401),
                    source_native_id: None,
                    target_native_id: "a1".into(),
                    materialize_only: true,
                    title: "Tone 1".into(),
                    artist: Some("Tone Generator".into()),
                    album: None,
                    duration_ms: Some(60_000),
                    local_path: Some("/Users/test/Music/tone 1.wav".into()),
                },
                vec![Capability::RegisterTrack],
            ),
            op(
                Action::RepairPlaylist {
                    playlist_native_id: "P-orig".into(),
                    canonical: uuid::Uuid::from_u128(402),
                    expected_name: "Playlist 1".into(),
                    expected_entries: vec!["a1".into()],
                },
                vec![Capability::CreatePlaylist, Capability::WritePlaylistEntries],
            ),
        ],
    )
    .unwrap();

    let after = read_path(&db, Default::default()).unwrap();
    let idx = after.snapshot.playlist_index.as_ref().unwrap();
    assert!(idx.problem.is_none(), "{:?}", idx.problem);
    assert!(idx.unlisted.is_empty(), "{:?}", idx.unlisted);
    assert!(idx.inconsistent.is_empty(), "{:?}", idx.inconsistent);
    assert!(
        idx.incomplete_playlists.is_empty(),
        "{:?}",
        idx.incomplete_playlists
    );
    assert!(!idx.missing_media_items.contains("a1"));

    // Existing bookmark data in localMediaItemLocations must remain untouched.
    let conn = rusqlite::Connection::open(&db).unwrap();
    let loc_blob: Vec<u8> = conn
        .query_row(
            "SELECT data FROM database2 WHERE collection='localMediaItemLocations' AND key='a1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let loc_doc = tsaf::decode(&loc_blob).unwrap();
    assert_eq!(
        loc_doc.root.as_object().unwrap().get("urlBookmarkData"),
        Some(&Value::Data(bookmark_bytes))
    );
    // No duplicate playlist entry in view_mediaItemPlaylistsView.
    assert_eq!(
        read_view_rowids(
            &conn,
            "view_mediaItemPlaylistsView",
            twolibrary_djay::index::ROOT
        )
        .len(),
        1
    );
}

#[test]
fn repairs_v060_artist_uuids_tag_and_adds_rekordbox_uri_without_touching_bookmarks() {
    use twolibrary_djay::library::MEDIA_ITEMS;
    use twolibrary_djay::tsaf::{self, Value};

    let (d, db) = indexed_library();
    let bookmark_bytes = b"book-native-track-bookmark".to_vec();
    let probe = FixedProbe {
        rekordbox: Ok(false),
        djay: Ok(false),
    };
    let caps = all();
    let track_key = "fedcba9876543210fedcba9876543210".to_string();

    // First register a track normally, then corrupt it to match v0.6.0's output:
    // artistUUIDs tagged 0x0b (NSSet) and sourceURIs containing only file://.
    apply_ops(
        &setup(d.path(), &db, &probe, &caps),
        &[op(
            Action::RegisterTrack {
                canonical: uuid::Uuid::from_u128(501),
                source_native_id: Some("777".into()),
                target_native_id: track_key.clone(),
                materialize_only: false,
                title: "Breakbeat Track".into(),
                artist: Some("Break Artist".into()),
                album: Some("Break LP".into()),
                duration_ms: Some(180_000),
                local_path: Some("/Volumes/External/Music/break.mp3".into()),
            },
            vec![Capability::RegisterTrack],
        )],
    )
    .unwrap();

    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        // Give native track a1 a macOS bookmark so the library represents a real macOS djay DB.
        let a1_loc: Vec<u8> = conn
            .query_row(
                "SELECT data FROM database2 WHERE collection='localMediaItemLocations' AND key='a1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let mut a1_doc = tsaf::decode(&a1_loc).unwrap();
        a1_doc
            .root
            .as_object_mut()
            .unwrap()
            .set("urlBookmarkData", Value::Data(bookmark_bytes.clone()));
        conn.execute(
            "UPDATE database2 SET data=?1 WHERE collection='localMediaItemLocations' AND key='a1'",
            [tsaf::encode(&a1_doc).unwrap()],
        )
        .unwrap();

        // Corrupt track_key to v0.6.0's broken shape.
        let mi_blob: Vec<u8> = conn
            .query_row(
                "SELECT data FROM database2 WHERE collection=?1 AND key=?2",
                rusqlite::params![MEDIA_ITEMS, &track_key],
                |r| r.get(0),
            )
            .unwrap();
        let mut mi_doc = tsaf::decode(&mi_blob).unwrap();
        if let Some(Value::Array { tag, .. }) =
            mi_doc.root.as_object_mut().unwrap().get_mut("artistUUIDs")
        {
            *tag = tsaf::TAG_SET; // 0x0b crash bug
        }
        conn.execute(
            "UPDATE database2 SET data=?1 WHERE collection=?2 AND key=?3",
            rusqlite::params![tsaf::encode(&mi_doc).unwrap(), MEDIA_ITEMS, &track_key],
        )
        .unwrap();

        let loc_blob: Vec<u8> = conn
            .query_row(
                "SELECT data FROM database2 WHERE collection='localMediaItemLocations' AND key=?1",
                [&track_key],
                |r| r.get(0),
            )
            .unwrap();
        let mut loc_doc = tsaf::decode(&loc_blob).unwrap();
        loc_doc.root.as_object_mut().unwrap().set(
            "sourceURIs",
            Value::Array {
                tag: tsaf::TAG_SET,
                items: vec![Value::Url(
                    "file:///Volumes/External/Music/break.mp3".into(),
                )],
            },
        );
        conn.execute(
            "UPDATE database2 SET data=?1 WHERE collection='localMediaItemLocations' AND key=?2",
            rusqlite::params![tsaf::encode(&loc_doc).unwrap(), &track_key],
        )
        .unwrap();
    }

    let before = read_path(&db, Default::default()).unwrap();
    let idx = before.snapshot.playlist_index.as_ref().unwrap();
    assert!(idx.repairable_media_items.contains(&track_key));
    assert!(idx.unlinked_local_tracks.contains(&track_key));
    assert!(!idx.unlinked_local_tracks.contains("a1"));

    apply_ops(
        &setup(d.path(), &db, &probe, &caps),
        &[op(
            Action::RegisterTrack {
                canonical: uuid::Uuid::from_u128(501),
                source_native_id: Some("777".into()),
                target_native_id: track_key.clone(),
                materialize_only: true,
                title: "Breakbeat Track".into(),
                artist: Some("Break Artist".into()),
                album: Some("Break LP".into()),
                duration_ms: Some(180_000),
                local_path: Some("/Volumes/External/Music/break.mp3".into()),
            },
            vec![Capability::RegisterTrack],
        )],
    )
    .unwrap();

    let after = read_path(&db, Default::default()).unwrap();
    let idx_after = after.snapshot.playlist_index.as_ref().unwrap();
    assert!(
        idx_after.repairable_media_items.is_empty(),
        "{idx_after:#?}"
    );
    assert!(
        !idx_after.unlinked_local_tracks.contains(&track_key),
        "{idx_after:#?}"
    );

    let conn = rusqlite::Connection::open(&db).unwrap();
    let mi_blob: Vec<u8> = conn
        .query_row(
            "SELECT data FROM database2 WHERE collection=?1 AND key=?2",
            rusqlite::params![MEDIA_ITEMS, &track_key],
            |r| r.get(0),
        )
        .unwrap();
    let mi_doc = tsaf::decode(&mi_blob).unwrap();
    assert!(matches!(
        mi_doc.root.as_object().unwrap().get("artistUUIDs"),
        Some(Value::Array {
            tag: tsaf::TAG_ORDERED_SET,
            ..
        })
    ));

    let loc_blob: Vec<u8> = conn
        .query_row(
            "SELECT data FROM database2 WHERE collection='localMediaItemLocations' AND key=?1",
            [&track_key],
            |r| r.get(0),
        )
        .unwrap();
    let loc_doc = tsaf::decode(&loc_blob).unwrap();
    let uris = loc_doc
        .root
        .as_object()
        .unwrap()
        .get("sourceURIs")
        .unwrap()
        .as_items()
        .unwrap();
    assert!(uris.contains(&Value::Url("third-party:rekordbox:track:777".into())));
    assert!(uris.contains(&Value::Url(
        "file:///Volumes/External/Music/break.mp3".into()
    )));

    let a1_blob: Vec<u8> = conn
        .query_row(
            "SELECT data FROM database2 WHERE collection='localMediaItemLocations' AND key='a1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let a1_doc = tsaf::decode(&a1_blob).unwrap();
    assert_eq!(
        a1_doc.root.as_object().unwrap().get("urlBookmarkData"),
        Some(&Value::Data(bookmark_bytes))
    );
}

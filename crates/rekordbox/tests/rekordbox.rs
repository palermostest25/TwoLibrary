use rusqlite::{params, Connection};
use twolibrary_core::compat::{Capability, CapabilitySet};
use twolibrary_core::cue::{Cue, CueKind, CueSlotKey};
use twolibrary_core::model::{PlaylistKind, Side};
use twolibrary_core::plan::{Action, CueChange, Op};
use twolibrary_platform::process::FixedProbe;
use twolibrary_rekordbox::writer::{apply_ops, RbWriteError, RbWriteSetup};
use twolibrary_rekordbox::*;

const T: &str = "2026-01-01 00:00:00.000 +00:00";

fn make(path: &std::path::Path, key: Option<&str>) {
    let c = Connection::open(path).unwrap();
    if let Some(k) = key {
        c.pragma_update(None, "key", k).unwrap();
    }
    c.execute_batch(&schema::ddl()).unwrap();
    c.execute("INSERT INTO agentRegistry(registry_id, int_1, created_at, updated_at) VALUES ('localUpdateCount', 100, ?1, ?1)", [T]).unwrap();
    c.execute("INSERT INTO djmdProperty(DBID, DBVersion, created_at, updated_at) VALUES ('1', '7000', ?1, ?1)", [T]).unwrap();
    c.execute("INSERT INTO djmdArtist(ID, Name, created_at, updated_at) VALUES ('1', 'Tone Generator', ?1, ?1)", [T]).unwrap();
    for (id, name, path) in [
        ("11", "Tone 1", "/Users/test/Music/tone 1.wav"),
        ("12", "Tone 2", "/Users/test/Music/tone 2.wav"),
        ("13", "Tone 3", "C:/Music/tone 3.wav"),
    ] {
        c.execute(
            "INSERT INTO djmdContent(ID, FolderPath, Title, ArtistID, Length, FileSize, AnalysisDataPath, UUID, created_at, updated_at) VALUES (?1, ?2, ?3, '1', 60, 1000, ?4, ?5, ?6, ?6)",
            params![id, path, name, format!("/PIONEER/USBANLZ/x/{id}/ANLZ0000.DAT"), format!("uuid-{id}"), T],
        )
        .unwrap();
    }
    // Hot cue A (Kind 1), hot cue D (Kind 5) as a loop, one memory cue.
    for (id, content, kind, inm, outm, comment) in [
        ("101", "11", 1, 1000, -1, "Intro"),
        ("102", "11", 5, 4000, 8000, ""),
        ("103", "11", 0, 500, -1, ""),
    ] {
        c.execute(
            "INSERT INTO djmdCue(ID, ContentID, InMsec, OutMsec, Kind, Color, ColorTableIndex, ActiveLoop, Comment, BeatLoopSize, CueMicrosec, ContentUUID, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, -1, 1, 0, ?6, 0, ?7, 'uuid-11', ?8, ?8)",
            params![id, content, inm, outm, kind, comment, inm * 1000, T],
        )
        .unwrap();
    }
    c.execute("INSERT INTO djmdPlaylist(ID, Seq, Name, Attribute, ParentID, created_at, updated_at) VALUES ('900', 1, 'Sets', 1, 'root', ?1, ?1)", [T]).unwrap();
    c.execute("INSERT INTO djmdPlaylist(ID, Seq, Name, Attribute, ParentID, created_at, updated_at) VALUES ('901', 1, 'Friday & <Co>', 0, '900', ?1, ?1)", [T]).unwrap();
    c.execute("INSERT INTO djmdPlaylist(ID, Seq, Name, Attribute, ParentID, SmartList, created_at, updated_at) VALUES ('902', 2, 'Smart', 4, 'root', '<x/>', ?1, ?1)", [T]).unwrap();
    for (id, t, no) in [("1", "11", 1), ("2", "12", 2), ("3", "11", 3)] {
        c.execute("INSERT INTO djmdSongPlaylist(ID, PlaylistID, ContentID, TrackNo, created_at, updated_at) VALUES (?1, '901', ?2, ?3, ?4, ?4)", params![id, t, no, T]).unwrap();
    }
}

fn all() -> CapabilitySet {
    Capability::ALL.iter().copied().collect()
}

#[test]
fn reads_plain_and_encrypted() {
    let d = tempfile::tempdir().unwrap();
    let plain = d.path().join("plain.db");
    make(&plain, None);
    let s = read_library(&plain, None).unwrap();
    assert_eq!(s.tracks.len(), 3);
    assert_eq!(
        s.tracks["13"].local_path.as_deref(),
        Some("C:/Music/tone 3.wav")
    );
    let cues = &s.cues["11"];
    assert_eq!(cues.len(), 3);
    let d_loop = cues.iter().find(|c| c.slot == Some(3)).unwrap();
    assert_eq!(d_loop.kind, CueKind::HotLoop);
    assert_eq!(d_loop.end_us, Some(8_000_000));
    assert!(cues.iter().any(|c| c.kind == CueKind::MemoryCue));
    assert_eq!(s.playlists["901"].entries.len(), 3);
    assert_eq!(s.playlists["901"].parent_native_id.as_deref(), Some("900"));
    assert_eq!(s.playlists["902"].kind, PlaylistKind::Smart);

    let enc = d.path().join("master.db");
    make(&enc, Some("test-key"));
    // Encrypted libraries default to the built-in rekordbox passphrase (which
    // does not open this synthetic file); an explicit key overrides it.
    if std::env::var("TWOLIBRARY_REKORDBOX_KEY").is_err() {
        let k = key_for(&enc, None).unwrap().unwrap();
        assert_eq!(k.0, twolibrary_platform::known_keys::REKORDBOX_MASTER_DB);
        assert!(read_library(&enc, Some(&k)).is_err());
    }
    assert!(key_for(&plain, None).unwrap().is_none());
    let k = twolibrary_platform::sqlite::Passphrase("test-key".into());
    let s2 = read_library(&enc, Some(&k)).unwrap();
    assert_eq!(s2.tracks, s.tracks);
    assert!(read_library(
        &enc,
        Some(&twolibrary_platform::sqlite::Passphrase("bad".into()))
    )
    .is_err());
}

#[test]
fn xml_round_trip() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("m.db");
    make(&p, None);
    let s = read_library(&p, None).unwrap();
    let x = xml::write_xml(
        &s,
        &xml::XmlOptions {
            smart_as_static: false,
            product_version: "test".into(),
        },
    );
    let lib = xml::read_xml(&x).unwrap();
    assert_eq!(lib.tracks.len(), 3);
    let t = &lib.tracks[&11];
    assert_eq!(t.location, "file://localhost/Users/test/Music/tone%201.wav");
    assert_eq!(
        lib.tracks[&13].location,
        "file://localhost/C:/Music/tone%203.wav"
    );
    assert_eq!(t.marks.len(), 3);
    assert!(t
        .marks
        .iter()
        .any(|m| m.num == 3 && m.ty == 4 && m.end == Some(8.0)));
    let root = lib.root.unwrap();
    assert_eq!(root.children.len(), 1, "smart playlist excluded");
    let fri = &root.children[0].children[0];
    assert_eq!(fri.name, "Friday & <Co>");
    assert_eq!(fri.keys, vec![11, 12, 11]);
    for t in lib.tracks.values() {
        let p = twolibrary_core::paths::normalize_location(&t.location).unwrap();
        assert!(s
            .tracks
            .values()
            .any(|x| x.local_path.as_deref() == Some(p.as_str())));
    }
}

fn op(action: Action, requires: Vec<Capability>) -> Op {
    Op {
        op_id: "rekordbox-0001".into(),
        target: Side::Rekordbox,
        requires,
        action,
        depends_on: vec![],
        reason: "test".into(),
        label: String::new(),
    }
}

#[test]
fn gated_cue_and_playlist_writes() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("master.db");
    make(&p, Some("k"));
    let key = twolibrary_platform::sqlite::Passphrase("k".into());
    let before = read_library(&p, Some(&key)).unwrap();
    let probe = FixedProbe {
        rekordbox: Ok(false),
        djay: Ok(false),
    };
    let none = CapabilitySet::new();
    let caps = all();
    let a = before.cues["11"]
        .iter()
        .find(|c| c.slot == Some(0))
        .unwrap()
        .clone();
    let mut moved = a.clone();
    moved.start_us = 1_500_000;
    let newc = Cue {
        kind: CueKind::HotCue,
        slot: Some(7),
        start_us: 9_000_000,
        end_us: None,
        label: Some("H".into()),
        color: None,
        source_key: None,
        native: Default::default(),
    };
    let ops = vec![
        op(
            Action::UpdateCues {
                track_native_id: "11".into(),
                canonical: uuid::Uuid::nil(),
                changes: vec![
                    CueChange {
                        key: CueSlotKey::Hot(0),
                        before: Some(a.clone()),
                        after: Some(moved),
                    },
                    CueChange {
                        key: CueSlotKey::Hot(7),
                        before: None,
                        after: Some(newc),
                    },
                ],
            },
            vec![Capability::WriteHotCues, Capability::WriteCueLabels],
        ),
        op(
            Action::SetPlaylistEntries {
                playlist_native_id: "901".into(),
                canonical: uuid::Uuid::nil(),
                expected: vec!["11".into(), "12".into(), "11".into()],
                desired: vec!["13".into(), "11".into(), "11".into()],
            },
            vec![Capability::WritePlaylistEntries],
        ),
        op(
            Action::RenamePlaylist {
                playlist_native_id: "901".into(),
                canonical: uuid::Uuid::nil(),
                expected: "Friday & <Co>".into(),
                desired: "Saturday".into(),
            },
            vec![Capability::RenamePlaylist],
        ),
    ];
    let setup = |caps| RbWriteSetup {
        db_path: &p,
        key: Some(&key),
        probe: &probe,
        backup_root: d.path(),
        journal_dir: d.path(),
        plan_id: "t",
        capabilities: caps,
    };
    assert!(matches!(
        apply_ops(&setup(&none), &ops),
        Err(RbWriteError::NotValidated { .. })
    ));
    apply_ops(&setup(&caps), &ops).unwrap();
    let after = read_library(&p, Some(&key)).unwrap();
    let c = &after.cues["11"];
    assert_eq!(
        c.iter().find(|c| c.slot == Some(0)).unwrap().start_us,
        1_500_000
    );
    assert_eq!(
        c.iter()
            .find(|c| c.slot == Some(7))
            .unwrap()
            .label
            .as_deref(),
        Some("H")
    );
    assert_eq!(after.playlists["901"].name, "Saturday");
    let e: Vec<&str> = after.playlists["901"]
        .entries
        .iter()
        .map(|e| e.track_native_id.as_str())
        .collect();
    assert_eq!(e, ["13", "11", "11"]);
    // Analysis references and track rows untouched.
    assert_eq!(after.tracks, before.tracks);
    // USN bookkeeping advanced.
    let conn = twolibrary_platform::sqlite::open_read_only(&p, Some(&key)).unwrap();
    let usn: i64 = conn
        .query_row(
            "SELECT int_1 FROM agentRegistry WHERE registry_id='localUpdateCount'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(usn > 100);
    // Tree changes refused regardless of capabilities.
    let create = op(
        Action::CreatePlaylist {
            canonical: uuid::Uuid::nil(),
            parent_native_id: None,
            name: "x".into(),
            kind: PlaylistKind::Static,
            entries: vec![],
        },
        vec![Capability::CreatePlaylist],
    );
    assert!(matches!(
        apply_ops(&setup(&caps), &[create]),
        Err(RbWriteError::Unsupported(..))
    ));
}

#[test]
fn track_no_gaps_are_writable_but_duplicates_are_read_only() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("master.db");
    make(&p, None);
    {
        let c = Connection::open(&p).unwrap();
        // Playlist with a gap in TrackNo (1, 2, 5): very common after deleting a track in rekordbox.
        c.execute(
            "INSERT INTO djmdPlaylist(ID, Seq, Name, Attribute, ParentID, created_at, updated_at) VALUES ('910', 3, 'Gapped', 0, 'root', ?1, ?1)",
            [T],
        )
        .unwrap();
        for (id, t, no) in [("10", "11", 1), ("11", "12", 2), ("12", "13", 5)] {
            c.execute(
                "INSERT INTO djmdSongPlaylist(ID, PlaylistID, ContentID, TrackNo, created_at, updated_at) VALUES (?1, '910', ?2, ?3, ?4, ?4)",
                params![id, t, no, T],
            )
            .unwrap();
        }
        // Playlist with duplicate TrackNo (1, 1): genuinely ambiguous ordering, must stay read-only.
        c.execute(
            "INSERT INTO djmdPlaylist(ID, Seq, Name, Attribute, ParentID, created_at, updated_at) VALUES ('911', 4, 'DupNo', 0, 'root', ?1, ?1)",
            [T],
        )
        .unwrap();
        for (id, t, no) in [("20", "11", 1), ("21", "12", 1)] {
            c.execute(
                "INSERT INTO djmdSongPlaylist(ID, PlaylistID, ContentID, TrackNo, created_at, updated_at) VALUES (?1, '911', ?2, ?3, ?4, ?4)",
                params![id, t, no, T],
            )
            .unwrap();
        }
    }

    let snap = read_library(&p, None).unwrap();
    assert!(
        snap.playlists["910"].is_writable(),
        "gaps in TrackNo must stay writable: {:?}",
        snap.playlists["910"].read_only_reason
    );
    assert!(
        !snap.playlists["911"].is_writable(),
        "duplicate TrackNo must stay read-only"
    );

    // Updating the gapped playlist works and renumbers TrackNo cleanly to 1..=N.
    let probe = FixedProbe {
        rekordbox: Ok(false),
        djay: Ok(false),
    };
    let caps = all();
    apply_ops(
        &RbWriteSetup {
            db_path: &p,
            key: None,
            probe: &probe,
            backup_root: d.path(),
            journal_dir: d.path(),
            plan_id: "gap",
            capabilities: &caps,
        },
        &[op(
            Action::SetPlaylistEntries {
                playlist_native_id: "910".into(),
                canonical: uuid::Uuid::nil(),
                expected: vec!["11".into(), "12".into(), "13".into()],
                desired: vec!["13".into(), "11".into()],
            },
            vec![Capability::WritePlaylistEntries],
        )],
    )
    .unwrap();
    let after = read_library(&p, None).unwrap();
    let tracks: Vec<&str> = after.playlists["910"]
        .entries
        .iter()
        .map(|e| e.track_native_id.as_str())
        .collect();
    assert_eq!(tracks, ["13", "11"]);
}

#[test]
fn nonzero_service_id_tracks_are_streaming_even_with_slash_folder_path() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("master.db");
    make(&p, None);
    {
        let c = Connection::open(&p).unwrap();
        // Beatport LINK streaming tracks in rekordbox 7 store API paths like
        // `/v4/catalog/tracks/29191183` in FolderPath with ServiceID != 0.
        c.execute(
            "INSERT INTO djmdContent(ID, FolderPath, Title, ArtistID, Length, FileSize, ServiceID, UUID, created_at, updated_at) VALUES ('99', '/v4/catalog/tracks/29191183', 'Streamed Track', '1', 210, 0, 2, 'uuid-99', ?1, ?1)",
            [T],
        )
        .unwrap();
    }
    let snap = read_library(&p, None).unwrap();
    let t = &snap.tracks["99"];
    assert!(t.is_streaming, "ServiceID != 0 must be marked streaming");
    assert!(
        t.local_path.is_none(),
        "streaming track must not expose a fake local_path: {:?}",
        t.local_path
    );
}

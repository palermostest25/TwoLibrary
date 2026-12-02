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

//! End-to-end tests of the in-place OneLibrary -> legacy conversion on
//! synthetic sticks.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use twolibrary_platform::fsio::sha256_file;
use twolibrary_platform::sqlite::Passphrase;
use twolibrary_usb::apply::{restore_backup, Journal};
use twolibrary_usb::plan::{ExistingKind, PlanAction};
use twolibrary_usb::testkit::{make_onelibrary_stick, StickSpec, TEST_PASSPHRASE};
use twolibrary_usb::*;

fn key() -> Passphrase {
    Passphrase(TEST_PASSPHRASE.into())
}

/// Hash of every file on the stick except TwoLibrary's outputs/bookkeeping.
fn source_hashes(root: &Path) -> BTreeMap<PathBuf, String> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            if p.is_dir() {
                if !name.starts_with(".twolibrary") {
                    stack.push(p);
                }
            } else if !(name == "export.pdb"
                || name == "exportExt.pdb"
                || name.starts_with(".twolibrary")
                || name.ends_with("-shm"))
            {
                out.insert(
                    p.strip_prefix(root).unwrap().to_path_buf(),
                    sha256_file(&p).unwrap(),
                );
            }
        }
    }
    out
}

fn stick(spec: &StickSpec) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    make_onelibrary_stick(d.path(), spec).unwrap();
    d
}

#[test]
fn convert_verify_and_noop() {
    let d = stick(&StickSpec::default());
    let before = source_hashes(d.path());
    let plan = plan_onelibrary_to_legacy(
        d.path(),
        &key(),
        &PlanOptions {
            profile: Some("xdj-rr".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(plan.action, PlanAction::Write, "{:#?}", plan.warnings);
    assert_eq!(plan.bytes_to_copy, 0);
    assert_eq!(plan.tracks.len(), 4);
    assert!(plan.skipped.is_empty());
    let rep = apply(&plan, &key(), None).unwrap();
    assert_eq!(rep.verified_tracks, 4);
    assert_eq!(rep.verified_playlists, 3);
    assert_eq!(source_hashes(d.path()), before, "sources must be untouched");

    let v = verify_stick(d.path(), Some(&key()));
    assert!(v.ok(), "{:#?}", v);
    assert_eq!(v.manifest_matches, Some(true));
    assert_eq!(v.manifest_source_matches, Some(true));

    // Independent readback: nested folder, order and duplicates.
    let pdb = std::fs::read(d.path().join("PIONEER/rekordbox/export.pdb")).unwrap();
    let rb = twolibrary_usb_device::verify::read_pdb(&pdb).unwrap();
    assert_eq!(rb.playlists[&2].entries, vec![1, 2, 1, 3]);
    assert_eq!(rb.playlists[&2].parent, 1);
    assert!(rb.playlists[&1].is_folder);
    assert_eq!(rb.playlists[&2].name, "Friday — Ünïcode");

    // Second run: no-op.
    let again = plan_onelibrary_to_legacy(d.path(), &key(), &PlanOptions::default()).unwrap();
    assert_eq!(again.existing.kind, ExistingKind::Ours);
    assert_eq!(again.action, PlanAction::UpToDate, "{again:#?}");
    assert!(matches!(
        apply(&again, &key(), None),
        Err(ApplyError::NotApplicable(_))
    ));
}

#[test]
fn source_change_regenerates_only_the_legacy_files() {
    let d = stick(&StickSpec::default());
    let plan = plan_onelibrary_to_legacy(d.path(), &key(), &PlanOptions::default()).unwrap();
    apply(&plan, &key(), None).unwrap();
    // Simulate a re-export by djay: rename a playlist in the OneLibrary DB.
    let db = d.path().join("PIONEER/rekordbox/exportLibrary.db");
    {
        let c = rusqlite_conn(&db);
        c.execute(
            "UPDATE playlist SET name='Saturday' WHERE playlist_id=2",
            [],
        )
        .unwrap();
    }
    let before = source_hashes(d.path());
    let p2 = plan_onelibrary_to_legacy(d.path(), &key(), &PlanOptions::default()).unwrap();
    assert_eq!(p2.action, PlanAction::Write);
    apply(&p2, &key(), None).unwrap();
    assert_eq!(source_hashes(d.path()), before);
    let rb = twolibrary_usb_device::verify::read_pdb(
        &std::fs::read(d.path().join("PIONEER/rekordbox/export.pdb")).unwrap(),
    )
    .unwrap();
    assert_eq!(rb.playlists[&2].name, "Saturday");
}

fn rusqlite_conn(db: &Path) -> rusqlite::Connection {
    let c = rusqlite::Connection::open(db).unwrap();
    c.pragma_update(None, "key", TEST_PASSPHRASE).unwrap();
    c
}

#[test]
fn foreign_legacy_library_needs_a_decision() {
    let d = stick(&StickSpec::default());
    let foreign = b"not ours".repeat(512);
    std::fs::write(d.path().join("PIONEER/rekordbox/export.pdb"), &foreign).unwrap();
    let p = plan_onelibrary_to_legacy(d.path(), &key(), &PlanOptions::default()).unwrap();
    assert_eq!(p.existing.kind, ExistingKind::Foreign);
    assert_eq!(p.action, PlanAction::NeedsDecision);
    assert!(apply(&p, &key(), None).is_err());
    let p = plan_onelibrary_to_legacy(
        d.path(),
        &key(),
        &PlanOptions {
            existing: ExistingPolicy::Keep,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(p.action, PlanAction::KeepExisting);
    let p = plan_onelibrary_to_legacy(
        d.path(),
        &key(),
        &PlanOptions {
            existing: ExistingPolicy::Replace,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(p.action, PlanAction::Write);
    let rep = apply(&p, &key(), None).unwrap();
    let backup = d.path().join(rep.backup_dir.unwrap()).join("export.pdb");
    assert_eq!(std::fs::read(backup).unwrap(), foreign);
}

#[test]
fn merge_carries_existing_playlists() {
    let d = stick(&StickSpec::default());
    // A legacy library written by "someone else" with an extra playlist.
    let mut other = twolibrary_usb_device::pdb::Export::default();
    other
        .tracks
        .push(twolibrary_usb_device::pdb::rows::TrackRow {
            id: 77,
            title: "x".into(),
            file_path: "/Contents/Sine Wave Ensemble/Calibration/tone 2 (440 Hz).wav".into(),
            ..Default::default()
        });
    other
        .playlists
        .push(twolibrary_usb_device::pdb::ExportPlaylist {
            id: 9,
            parent: 0,
            sort_order: 0,
            is_folder: false,
            name: "Old gig".into(),
            track_ids: vec![77, 77],
        });
    std::fs::write(
        d.path().join("PIONEER/rekordbox/export.pdb"),
        twolibrary_usb_device::pdb::write(&other).unwrap(),
    )
    .unwrap();
    let p = plan_onelibrary_to_legacy(
        d.path(),
        &key(),
        &PlanOptions {
            existing: ExistingPolicy::Merge,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(p.merged_playlists, vec!["Old gig".to_string()]);
    apply(&p, &key(), None).unwrap();
    let rb = twolibrary_usb_device::verify::read_pdb(
        &std::fs::read(d.path().join("PIONEER/rekordbox/export.pdb")).unwrap(),
    )
    .unwrap();
    let old = rb.playlists.values().find(|p| p.name == "Old gig").unwrap();
    assert_eq!(old.entries, vec![2, 2]);
}

#[test]
fn interruption_at_every_stage_recovers() {
    for (fault, expect_completed) in [
        (FaultPoint::AfterStaging, None),
        (FaultPoint::AfterJournal, Some(false)),
        (FaultPoint::AfterFirstRename, None),
        (FaultPoint::AfterRenames, Some(true)),
    ] {
        let d = stick(&StickSpec::default());
        let before = source_hashes(d.path());
        let plan = plan_onelibrary_to_legacy(d.path(), &key(), &PlanOptions::default()).unwrap();
        assert!(matches!(
            apply(&plan, &key(), Some(fault)),
            Err(ApplyError::Injected(_))
        ));
        let outcome = recover(d.path()).unwrap();
        match (fault, outcome) {
            (FaultPoint::AfterStaging, RecoveryOutcome::NothingToRecover) => {}
            (FaultPoint::AfterJournal, RecoveryOutcome::RolledBack { .. }) => {
                assert_eq!(expect_completed, Some(false))
            }
            // export.pdb renamed; exportExt.pdb not yet: neither pre nor post.
            (FaultPoint::AfterFirstRename, RecoveryOutcome::Uncertain { .. }) => {
                restore_backup(d.path()).unwrap();
                assert!(!d.path().join("PIONEER/rekordbox/export.pdb").exists());
            }
            (FaultPoint::AfterRenames, RecoveryOutcome::Completed { .. }) => {
                assert_eq!(expect_completed, Some(true))
            }
            (f, o) => panic!("{f:?} -> {o:?}"),
        }
        assert_eq!(source_hashes(d.path()), before);
        // After recovery the stick can be planned and converted normally.
        let p = plan_onelibrary_to_legacy(d.path(), &key(), &PlanOptions::default()).unwrap();
        if p.action == PlanAction::Write {
            apply(&p, &key(), None).unwrap();
        }
        assert!(verify_stick(d.path(), Some(&key())).ok());
    }
}

#[test]
fn uncertain_state_blocks_and_restores_previous_library() {
    let d = stick(&StickSpec::default());
    let p = plan_onelibrary_to_legacy(d.path(), &key(), &PlanOptions::default()).unwrap();
    apply(&p, &key(), None).unwrap();
    let first = std::fs::read(d.path().join("PIONEER/rekordbox/export.pdb")).unwrap();
    rusqlite_conn(&d.path().join("PIONEER/rekordbox/exportLibrary.db"))
        .execute("UPDATE content SET title='Changed' WHERE content_id=1", [])
        .unwrap();
    let p = plan_onelibrary_to_legacy(d.path(), &key(), &PlanOptions::default()).unwrap();
    let _ = apply(&p, &key(), Some(FaultPoint::AfterFirstRename));
    // exportExt.pdb is identical before and after here (no tags), so this
    // state is "completed"; damage export.pdb to make it uncertain, as a
    // half-written file after power loss would be.
    std::fs::write(
        d.path().join("PIONEER/rekordbox/export.pdb"),
        b"half written",
    )
    .unwrap();
    // Planning is refused while a journal is pending.
    assert!(matches!(
        plan_onelibrary_to_legacy(d.path(), &key(), &PlanOptions::default()),
        Err(PlanError::JournalPresent)
    ));
    let j: Journal = serde_json::from_str(
        &std::fs::read_to_string(d.path().join("PIONEER/rekordbox/.twolibrary-journal.json"))
            .unwrap(),
    )
    .unwrap();
    assert!(j.backup_dir.is_some());
    assert!(matches!(
        recover(d.path()).unwrap(),
        RecoveryOutcome::Uncertain { .. }
    ));
    assert!(!verify_stick(d.path(), Some(&key())).ok());
    restore_backup(d.path()).unwrap();
    assert_eq!(
        std::fs::read(d.path().join("PIONEER/rekordbox/export.pdb")).unwrap(),
        first
    );
}

#[test]
fn stale_plans_are_refused() {
    let d = stick(&StickSpec::default());
    let p = plan_onelibrary_to_legacy(d.path(), &key(), &PlanOptions::default()).unwrap();
    rusqlite_conn(&d.path().join("PIONEER/rekordbox/exportLibrary.db"))
        .execute("UPDATE content SET title='Changed' WHERE content_id=1", [])
        .unwrap();
    assert!(matches!(apply(&p, &key(), None), Err(ApplyError::Stale(_))));
    let p = plan_onelibrary_to_legacy(d.path(), &key(), &PlanOptions::default()).unwrap();
    std::fs::write(d.path().join("PIONEER/rekordbox/export.pdb"), b"appeared").unwrap();
    assert!(matches!(apply(&p, &key(), None), Err(ApplyError::Stale(_))));
    let mut p2 = p.clone();
    p2.volume_identity = "another-stick".into();
    assert!(matches!(
        apply(&p2, &key(), None),
        Err(ApplyError::Stale(_))
    ));
}

#[test]
fn missing_files_and_unsafe_paths_are_skipped_not_faked() {
    let d = stick(&StickSpec::default());
    std::fs::remove_file(
        d.path()
            .join("Contents/Tone Generator/Calibration/tone 1 (220 Hz).wav"),
    )
    .unwrap();
    std::fs::remove_file(d.path().join("PIONEER/USBANLZ/P002/00000002/ANLZ0000.DAT")).unwrap();
    rusqlite_conn(&d.path().join("PIONEER/rekordbox/exportLibrary.db"))
        .execute(
            "UPDATE content SET path='/../../etc/passwd' WHERE content_id=3",
            [],
        )
        .unwrap();
    let p = plan_onelibrary_to_legacy(d.path(), &key(), &PlanOptions::default()).unwrap();
    let skipped: Vec<u32> = p.skipped.iter().map(|s| s.content_id).collect();
    assert_eq!(skipped, vec![1, 2, 3], "{:#?}", p.skipped);
    let pl = p.playlists.iter().find(|x| x.id == 2).unwrap();
    assert_eq!((pl.entries, pl.dropped), (0, 4));
    let p = plan_onelibrary_to_legacy(
        d.path(),
        &key(),
        &PlanOptions {
            convert: twolibrary_usb::convert::ConvertOptions {
                include_without_analysis: true,
            },
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(p.skipped.len(), 2);
    apply(&p, &key(), None).unwrap();
    let v = verify_stick(d.path(), Some(&key()));
    assert!(v.ok(), "{v:#?}");
}

#[test]
fn wrong_passphrase_and_missing_library() {
    let d = stick(&StickSpec::default());
    assert!(plan_onelibrary_to_legacy(
        d.path(),
        &Passphrase("nope".into()),
        &PlanOptions::default()
    )
    .is_err());
    let e = tempfile::tempdir().unwrap();
    assert!(matches!(
        plan_onelibrary_to_legacy(e.path(), &key(), &PlanOptions::default()),
        Err(PlanError::NoLibrary(_))
    ));
}

#[test]
fn extended_only_cues_are_reported() {
    let d = stick(&StickSpec {
        extended_only_cues: true,
        ..Default::default()
    });
    let p = plan_onelibrary_to_legacy(d.path(), &key(), &PlanOptions::default()).unwrap();
    assert!(
        p.warnings.iter().any(|w| w.contains("extended analysis")),
        "{:#?}",
        p.warnings
    );
    assert!(p.tracks.iter().all(|t| t.hot_cues_extended == 3
        && t.hot_cues_legacy == 2
        && t.memory_cues == 1
        && t.loops == 1));
}

#[test]
fn large_library_converts() {
    let n = 2_000u32;
    let spec = StickSpec {
        tracks: n,
        playlists: vec![(
            1,
            0,
            "Everything".into(),
            false,
            (1..=n).chain(1..=n).collect(),
        )],
        tone_millis: 5,
        ..Default::default()
    };
    let d = stick(&spec);
    let t = std::time::Instant::now();
    let p = plan_onelibrary_to_legacy(d.path(), &key(), &PlanOptions::default()).unwrap();
    let rep = apply(&p, &key(), None).unwrap();
    assert_eq!(rep.verified_tracks, n as usize);
    eprintln!(
        "planned and applied {n} tracks / {} entries in {:?}",
        2 * n,
        t.elapsed()
    );
}

/// Real rekordbox-written OneLibrary export (not committed). Run with
/// TWOLIBRARY_REAL_STICK=<dir> TWOLIBRARY_ONELIBRARY_KEY=<passphrase>.
#[test]
fn real_onelibrary_sample_if_available() {
    let (Ok(src), Ok(k)) = (
        std::env::var("TWOLIBRARY_REAL_STICK"),
        std::env::var("TWOLIBRARY_ONELIBRARY_KEY"),
    ) else {
        eprintln!("skipped: TWOLIBRARY_REAL_STICK / TWOLIBRARY_ONELIBRARY_KEY not set");
        return;
    };
    let d = tempfile::tempdir().unwrap();
    copy_dir(Path::new(&src), d.path());
    let key = Passphrase(k);
    let before = source_hashes(d.path());
    let p = plan_onelibrary_to_legacy(
        d.path(),
        &key,
        &PlanOptions {
            profile: Some("xdj-rr".into()),
            ..Default::default()
        },
    )
    .unwrap();
    eprintln!("{}\n{:#?}", p.summary(), p.warnings);
    assert!(p.skipped.is_empty(), "{:#?}", p.skipped);
    let rep = apply(&p, &key, None).unwrap();
    eprintln!("{rep:#?}");
    assert_eq!(source_hashes(d.path()), before);
    let v = verify_stick(d.path(), Some(&key));
    assert!(v.ok(), "{v:#?}");
    for t in &p.tracks {
        eprintln!(
            "track {}: hot {} (ext {}), memory {}, loops {}",
            t.content_id, t.hot_cues_legacy, t.hot_cues_extended, t.memory_cues, t.loops
        );
    }
}

fn copy_dir(src: &Path, dst: &Path) {
    for e in std::fs::read_dir(src).unwrap().flatten() {
        let p = e.path();
        let q = dst.join(e.file_name());
        if p.is_dir() {
            std::fs::create_dir_all(&q).unwrap();
            copy_dir(&p, &q);
        } else {
            std::fs::copy(&p, &q).unwrap();
        }
    }
}

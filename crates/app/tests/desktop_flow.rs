//! End-to-end desktop flow on synthetic libraries that share audio files.

use twolibrary_app::config::Paths;
use twolibrary_app::sync::{apply, plan, scan, Session};
use twolibrary_core::compat::{Capability, CompatRegistry, RegistryEntry};
use twolibrary_core::model::Side;
use twolibrary_platform::process::FixedProbe;
use twolibrary_rekordbox::synth as rb;

struct World {
    _dir: tempfile::TempDir,
    rb_db: std::path::PathBuf,
    dj_db: std::path::PathBuf,
    sess: Session,
}

fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let music = dir.path().join("Music");
    std::fs::create_dir_all(&music).unwrap();
    for i in 1..=3 {
        std::fs::write(music.join(format!("tone {i}.wav")), vec![i as u8; 1000 + i]).unwrap();
    }
    let m = music.to_string_lossy().to_string();
    let rb_db = dir.path().join("master.db");
    let paths: Vec<String> = (1..=3).map(|i| format!("{m}/tone {i}.wav")).collect();
    let c = rb::create(
        &rb_db,
        Some("rb-test-key"),
        &[
            rb::SynthTrack {
                id: "11",
                title: "Tone 1",
                path: &paths[0],
                length_s: 60,
            },
            rb::SynthTrack {
                id: "12",
                title: "Tone 2",
                path: &paths[1],
                length_s: 60,
            },
            rb::SynthTrack {
                id: "13",
                title: "Tone 3",
                path: &paths[2],
                length_s: 60,
            },
        ],
    )
    .unwrap();
    rb::add_cue(&c, "101", "11", 1, 1000, -1, "").unwrap();
    rb::add_playlist(&c, "900", "Friday", 0, "root", &["11", "12", "11"]).unwrap();
    drop(c);
    let dj_db = dir.path().join("MediaLibrary.db");
    let mut l = twolibrary_djay::synth::SynthLibrary::create(&dj_db).unwrap();
    // A proper file URL on every platform: file:///C:/... or file:///Users/...
    let fwd = m.replace('\\', "/");
    let enc = format!(
        "{}{}",
        if fwd.starts_with('/') { "" } else { "/" },
        fwd.replace(' ', "%20")
    );
    for (i, key) in ["a1", "b2", "c3"].iter().enumerate() {
        l.add_track(
            key,
            &format!("Tone {}", i + 1),
            "Tone Generator",
            60.0,
            &format!("file://{enc}/tone%20{}.wav", i + 1),
        )
        .unwrap();
    }
    l.set_cues(
        "a1",
        "Tone 1",
        "Tone Generator",
        60.0,
        vec![twolibrary_djay::synth::cue_point(1.0, -1.0, 0, None)],
    )
    .unwrap();
    twolibrary_djay::synth::seed_browser(
        &mut l,
        "P-1",
        "Friday",
        &[("I-1", "a1"), ("I-2", "b2"), ("I-3", "a1")],
    )
    .unwrap();
    drop(l);
    let paths = Paths::new(dir.path().join("data"));
    let mut sess = Session::open(paths).unwrap();
    sess.config.rekordbox_db = Some(rb_db.clone());
    sess.config.djay_db = Some(dj_db.clone());
    sess.rekordbox_key = Some(twolibrary_platform::sqlite::Passphrase(
        "rb-test-key".into(),
    ));
    // These tests exercise the registry path; testing mode has its own test.
    sess.config.experimental_writes = false;
    sess.probe = Box::new(FixedProbe {
        rekordbox: Ok(false),
        djay: Ok(false),
    });
    World {
        _dir: dir,
        rb_db,
        dj_db,
        sess,
    }
}

/// A registry that validates exactly the synthetic sources (test only).
fn grant_all(w: &mut World) {
    let mut entries = vec![];
    for side in [Side::Rekordbox, Side::Djay] {
        let s = w.sess.read_side(side).unwrap();
        entries.push(RegistryEntry {
            app: s.source.app.clone(),
            app_version: "test".into(),
            app_build: None,
            platform: s.source.platform.clone(),
            schema_fingerprint: s.source.schema_fingerprint.clone(),
            capabilities: Capability::ALL.to_vec(),
            evidence: "synthetic test".into(),
            validated_on: "2026-12-02".into(),
            notes: String::new(),
        });
    }
    w.sess.registry = CompatRegistry {
        registry_version: 1,
        entries,
    };
}

fn rb_cue_ms(w: &World) -> Vec<i64> {
    let s = twolibrary_rekordbox::read_library(
        &w.rb_db,
        Some(&twolibrary_platform::sqlite::Passphrase(
            "rb-test-key".into(),
        )),
    )
    .unwrap();
    s.cues["11"].iter().map(|c| c.start_us / 1000).collect()
}

#[test]
fn scan_matches_by_path_and_production_registry_writes_nothing() {
    let mut w = world();
    let s = scan(&mut w.sess).unwrap();
    assert_eq!(s.report.matched, 3, "{:?}", s.report.matches);
    assert_eq!(s.report.playlists_paired, 1);
    let (p, _) = {
        let o = w.sess.config.sync_options();
        plan(&mut w.sess, o)
    }
    .unwrap();
    assert!(p.ops.is_empty());
    assert!(p.conflicts.is_empty(), "{:#?}", p.conflicts);
    let before = std::fs::read(&w.dj_db).unwrap();
    let r = apply(&mut w.sess, &p.plan_id).unwrap();
    assert!(r.sides_written.is_empty());
    assert_eq!(std::fs::read(&w.dj_db).unwrap(), before);
    // Edit in djay: the change is blocked (no validated capability), not lost.
    {
        let c = rusqlite::Connection::open(&w.dj_db).unwrap();
        c.execute(
            "DELETE FROM database2 WHERE collection='mediaItemUserData' AND key='a1'",
            [],
        )
        .unwrap();
    }
    let mut l = rusqlite::Connection::open(&w.dj_db).unwrap();
    let _ = &mut l;
    let (p, _) = {
        let o = w.sess.config.sync_options();
        plan(&mut w.sess, o)
    }
    .unwrap();
    assert!(p.ops.is_empty());
    assert_eq!(p.blocked.len(), 1, "{p:#?}");
}

#[test]
fn validated_capabilities_sync_both_directions() {
    let mut w = world();
    let (p, _) = {
        let o = w.sess.config.sync_options();
        plan(&mut w.sess, o)
    }
    .unwrap();
    apply(&mut w.sess, &p.plan_id).unwrap();
    w.sess.test_app_version = Some("test".into());
    grant_all(&mut w);
    // Writes need consent even when validated.
    {
        let c = rusqlite::Connection::open(&w.rb_db).unwrap();
        c.pragma_update(None, "key", "rb-test-key").unwrap();
        c.execute(
            "UPDATE djmdCue SET InMsec = 5000, CueMicrosec = 5000000 WHERE ID = '101'",
            [],
        )
        .unwrap();
    }
    let (p, _) = {
        let o = w.sess.config.sync_options();
        plan(&mut w.sess, o)
    }
    .unwrap();
    assert_eq!(p.ops.len(), 1, "{p:#?}");
    assert_eq!(p.ops[0].target, Side::Djay);
    assert!(apply(&mut w.sess, &p.plan_id).is_err());
    w.sess.config.writes_consented = true;
    let r = apply(&mut w.sess, &p.plan_id).unwrap();
    assert_eq!(r.sides_written, vec!["djay".to_string()]);
    let dj = twolibrary_djay::read_library(&w.dj_db).unwrap().snapshot;
    assert_eq!(dj.cues["a1"][0].start_us, 5_000_000);
    // Now a no-op.
    let (p, _) = {
        let o = w.sess.config.sync_options();
        plan(&mut w.sess, o)
    }
    .unwrap();
    assert!(p.is_noop(), "{p:#?}");
    // djay playlist edit flows to rekordbox, duplicates preserved.
    let caps: twolibrary_core::compat::CapabilitySet = Capability::ALL.iter().copied().collect();
    twolibrary_djay::writer::apply_ops(
        &twolibrary_djay::writer::DjayWriteSetup {
            db_path: &w.dj_db,
            probe: &FixedProbe {
                rekordbox: Ok(false),
                djay: Ok(false),
            },
            backup_root: &w.sess.paths.backups("test"),
            journal_dir: &w.sess.paths.journal_dir(),
            plan_id: "manual",
            capabilities: &caps,
        },
        &[twolibrary_core::plan::Op {
            op_id: "x".into(),
            target: Side::Djay,
            requires: vec![Capability::WritePlaylistEntries],
            action: twolibrary_core::plan::Action::SetPlaylistEntries {
                playlist_native_id: "P-1".into(),
                canonical: uuid::Uuid::nil(),
                expected: vec!["a1".into(), "b2".into(), "a1".into()],
                desired: vec!["c3".into(), "a1".into(), "b2".into(), "a1".into()],
            },
            depends_on: vec![],
            reason: "user edit simulation".into(),
            label: String::new(),
        }],
    )
    .unwrap();
    let (p, _) = {
        let o = w.sess.config.sync_options();
        plan(&mut w.sess, o)
    }
    .unwrap();
    assert_eq!(p.ops.len(), 1);
    assert_eq!(p.ops[0].target, Side::Rekordbox);
    apply(&mut w.sess, &p.plan_id).unwrap();
    let rbs = twolibrary_rekordbox::read_library(
        &w.rb_db,
        Some(&twolibrary_platform::sqlite::Passphrase(
            "rb-test-key".into(),
        )),
    )
    .unwrap();
    let e: Vec<&str> = rbs.playlists["900"]
        .entries
        .iter()
        .map(|e| e.track_native_id.as_str())
        .collect();
    assert_eq!(e, ["13", "11", "12", "11"]);
    assert_eq!(rb_cue_ms(&w), vec![5000]);
    let (p, _) = {
        let o = w.sess.config.sync_options();
        plan(&mut w.sess, o)
    }
    .unwrap();
    assert!(p.is_noop());
}

#[test]
fn stale_plan_and_performance_lock() {
    let mut w = world();
    let (p, _) = {
        let o = w.sess.config.sync_options();
        plan(&mut w.sess, o)
    }
    .unwrap();
    {
        let c = rusqlite::Connection::open(&w.rb_db).unwrap();
        c.pragma_update(None, "key", "rb-test-key").unwrap();
        // Unrelated metadata change (same ops/conflicts): re-plans and applies seamlessly.
        c.execute(
            "UPDATE djmdContent SET Title = 'Tone 1 (Remaster)' WHERE ID = '11'",
            [],
        )
        .unwrap();
    }
    let r = apply(&mut w.sess, &p.plan_id).expect("unrelated change re-plans seamlessly");
    assert_ne!(r.plan_id, p.plan_id, "the fresh plan was applied");
    // A change that actually alters what would be written (new op/conflict) is refused
    // so unreviewed changes are never applied silently.
    w.sess.config.experimental_writes = true;
    let (p2, _) = {
        let o = w.sess.config.sync_options();
        plan(&mut w.sess, o)
    }
    .unwrap();
    {
        let c = rusqlite::Connection::open(&w.rb_db).unwrap();
        c.pragma_update(None, "key", "rb-test-key").unwrap();
        c.execute(
            "UPDATE djmdPlaylist SET Name = 'Renamed' WHERE ID = '900'",
            [],
        )
        .unwrap();
    }
    assert!(
        matches!(
            apply(&mut w.sess, &p2.plan_id),
            Err(twolibrary_app::AppError::Blocked(_))
        ),
        "plan with changed ops must be reviewed again"
    );
    w.sess.config.performance_lock = true;
    let (p, _) = {
        let o = w.sess.config.sync_options();
        plan(&mut w.sess, o)
    }
    .unwrap();
    assert!(matches!(
        apply(&mut w.sess, &p.plan_id),
        Err(twolibrary_app::AppError::PerformanceLock)
    ));
}

#[test]
fn conflict_resolution_keeps_the_chosen_side() {
    let mut w = world();
    let (p, _) = {
        let o = w.sess.config.sync_options();
        plan(&mut w.sess, o)
    }
    .unwrap();
    apply(&mut w.sess, &p.plan_id).unwrap();
    w.sess.test_app_version = Some("test".into());
    grant_all(&mut w);
    w.sess.config.writes_consented = true;
    {
        let c = rusqlite::Connection::open(&w.rb_db).unwrap();
        c.pragma_update(None, "key", "rb-test-key").unwrap();
        c.execute("UPDATE djmdCue SET InMsec = 7000 WHERE ID = '101'", [])
            .unwrap();
    }
    // Change the same pad in djay through its (test-validated) writer.
    let caps: twolibrary_core::compat::CapabilitySet = Capability::ALL.iter().copied().collect();
    let dj = twolibrary_djay::read_library(&w.dj_db).unwrap().snapshot;
    let mut moved = dj.cues["a1"][0].clone();
    moved.start_us = 9_000_000;
    twolibrary_djay::writer::apply_ops(
        &twolibrary_djay::writer::DjayWriteSetup {
            db_path: &w.dj_db,
            probe: &FixedProbe {
                rekordbox: Ok(false),
                djay: Ok(false),
            },
            backup_root: &w.sess.paths.backups("t"),
            journal_dir: &w.sess.paths.journal_dir(),
            plan_id: "m",
            capabilities: &caps,
        },
        &[twolibrary_core::plan::Op {
            op_id: "x".into(),
            target: Side::Djay,
            requires: vec![Capability::WriteHotCues],
            action: twolibrary_core::plan::Action::UpdateCues {
                track_native_id: "a1".into(),
                canonical: uuid::Uuid::nil(),
                changes: vec![twolibrary_core::plan::CueChange {
                    key: moved.key(),
                    before: Some(dj.cues["a1"][0].clone()),
                    after: Some(moved),
                }],
            },
            depends_on: vec![],
            reason: "edit".into(),
            label: String::new(),
        }],
    )
    .unwrap();
    let (p, _) = {
        let o = w.sess.config.sync_options();
        plan(&mut w.sess, o)
    }
    .unwrap();
    assert_eq!(p.conflicts.len(), 1);
    twolibrary_app::sync::resolve_conflict(&mut w.sess, &p.conflicts[0].conflict_id, Side::Djay)
        .unwrap();
    let (p, _) = {
        let o = w.sess.config.sync_options();
        plan(&mut w.sess, o)
    }
    .unwrap();
    assert!(p.conflicts.is_empty());
    assert_eq!(p.ops.len(), 1);
    assert_eq!(p.ops[0].target, Side::Rekordbox);
    apply(&mut w.sess, &p.plan_id).unwrap();
    assert_eq!(rb_cue_ms(&w), vec![9000]);
}

#[test]
fn testing_mode_writes_without_registry_entries() {
    let mut w = world();
    w.sess.config.experimental_writes = true;
    let (p, _) = {
        let o = w.sess.config.sync_options();
        plan(&mut w.sess, o)
    }
    .unwrap();
    apply(&mut w.sess, &p.plan_id).unwrap();
    {
        let c = rusqlite::Connection::open(&w.rb_db).unwrap();
        c.pragma_update(None, "key", "rb-test-key").unwrap();
        c.execute("UPDATE djmdCue SET InMsec = 4000 WHERE ID = '101'", [])
            .unwrap();
    }
    let (p, rep) = {
        let o = w.sess.config.sync_options();
        plan(&mut w.sess, o)
    }
    .unwrap();
    assert!(rep.djay.write_status.contains("EXPERIMENTAL"));
    assert_eq!(p.ops.len(), 1, "{p:#?}");
    // Memory cues and rekordbox tree changes stay unavailable in djay/rekordbox.
    let caps = twolibrary_app::sync::experimental_capabilities(Side::Djay);
    assert!(!caps.contains(&Capability::WriteMemoryCues));
    let r = apply(&mut w.sess, &p.plan_id).unwrap();
    assert_eq!(r.sides_written, vec!["djay".to_string()]);
    assert_eq!(r.backups.len(), 1);
    assert!(
        std::path::Path::new(&r.backups[0]).exists(),
        "backup made before writing"
    );
    let dj = twolibrary_djay::read_library(&w.dj_db).unwrap().snapshot;
    assert_eq!(dj.cues["a1"][0].start_us, 4_000_000);
}

#[test]
fn diagnostics_report_describes_both_libraries() {
    let mut w = world();
    let text = twolibrary_app::diagnostics::report(&mut w.sess);
    assert!(text.contains("collections:"), "{text}");
    assert!(text.contains("[mediaItemUserData]"));
    assert!(text.contains("ADCCuePoint"));
    assert!(text.contains("djmdContent: 3 rows"));
    assert!(text.contains("matched 3"));
    assert!(!text.contains("rb-test-key"));
    eprintln!("{text}");
}

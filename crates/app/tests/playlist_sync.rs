//! Playlists end to end on the demo libraries (real database formats):
//! a rekordbox playlist with a track djay lacks is still created in djay,
//! with the tracks djay has; first-sync decisions are kept and applied.

use twolibrary_app::config::Paths;
use twolibrary_app::sync::{self as appsync, Session};
use twolibrary_core::model::Side;
use twolibrary_core::plan::Action;

fn session(dir: &std::path::Path) -> Session {
    let paths = Paths::new(dir.join("data"));
    let mut sess = Session::open(paths).unwrap();
    twolibrary_app::demo::create(&mut sess, &dir.join("demo")).unwrap();
    sess.probe = Box::new(twolibrary_platform::process::FixedProbe {
        rekordbox: Ok(false),
        djay: Ok(false),
    });
    sess
}

#[test]
fn playlist_with_a_track_djay_lacks_is_created_with_the_rest() {
    let d = tempfile::tempdir().unwrap();
    let mut sess = session(d.path());
    let opts = sess.config.sync_options();
    let (plan, _) = appsync::plan(&mut sess, opts).unwrap();
    let warm_up = plan
        .ops
        .iter()
        .find_map(|o| match &o.action {
            Action::CreatePlaylist { name, entries, .. } if name == "Warm Up" => {
                Some((entries.clone(), o.reason.clone()))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no create for Warm Up: {plan:#?}"));
    assert_eq!(warm_up.0.len(), 1, "only the track djay has");
    assert!(warm_up.1.contains("1 of its 2 tracks"), "{}", warm_up.1);
    assert!(
        plan.blocked.iter().all(|b| !b.summary.contains("Warm Up")),
        "{:#?}",
        plan.blocked
    );

    let rep = appsync::apply(&mut sess, &plan.plan_id).unwrap();
    assert!(rep.failed.is_empty(), "{:?}", rep.failed);
    let dj = sess.read_side(Side::Djay).unwrap();
    let created = dj
        .playlists
        .values()
        .find(|p| p.name == "Warm Up")
        .expect("Warm Up exists in djay");
    assert_eq!(created.entries.len(), 1);

    // Clean afterwards: nothing to write, nothing blocked about it.
    let opts = sess.config.sync_options();
    let (plan, _) = appsync::plan(&mut sess, opts).unwrap();
    assert!(plan.ops.is_empty(), "{:#?}", plan.ops);
    assert!(plan.conflicts.is_empty(), "{:#?}", plan.conflicts);
}

#[test]
fn first_sync_decisions_are_saved_and_close_the_conflict() {
    use twolibrary_core::cue::CueSlotKey;
    use twolibrary_core::plan::{Conflict, EntityRef, Plan};
    let d = tempfile::tempdir().unwrap();
    let mut sess = session(d.path());
    let entity = EntityRef::TrackCue {
        track: uuid::Uuid::from_u128(7),
        slot: CueSlotKey::Hot(0),
    };
    let description =
        "hot cue A differs between the apps (initial reconciliation; choose a source)";
    let id = twolibrary_core::sync::conflict_id(&entity, description);
    let plan = Plan {
        plan_id: "p1".into(),
        direction: Default::default(),
        source_revisions: Default::default(),
        ops: vec![],
        conflicts: vec![Conflict {
            conflict_id: id.clone(),
            entity,
            description: description.into(),
            base: serde_json::Value::Null,
            rekordbox: serde_json::Value::Null,
            djay: serde_json::Value::Null,
            initial: true,
            label: "Track · hot cue A".into(),
            rekordbox_text: "0:01.0".into(),
            djay_text: "0:09.0".into(),
        }],
        blocked: vec![],
        held: vec![],
        notes: vec![],
    };
    sess.store.save_sync_plan(&plan).unwrap();
    appsync::resolve_conflicts(&mut sess, &[(id.clone(), Side::Djay)]).unwrap();
    let saved: std::collections::BTreeMap<String, Side> = sess
        .store
        .get_setting("initial_decisions")
        .unwrap()
        .unwrap();
    assert_eq!(saved.get(&id), Some(&Side::Djay));
    assert!(sess.store.open_conflicts().unwrap().is_empty());
    // An unknown id is refused and changes nothing.
    assert!(appsync::resolve_conflicts(&mut sess, &[("nope".into(), Side::Djay)]).is_err());
}

#[test]
fn diagnostics_describe_the_djay_playlist_layout_without_names() {
    let d = tempfile::tempdir().unwrap();
    let mut sess = session(d.path());
    let report = twolibrary_app::diagnostics::report(&mut sess);
    assert!(report.contains("playlist layout ("), "{report}");
    assert!(report.contains("top level: "), "{report}");
    assert!(
        !report.contains("Warm Up"),
        "playlist names must stay private"
    );
    assert!(
        report.contains("browser index: present"),
        "diagnostics should include anonymous YapDatabase browser index summary: {report}"
    );
}

#[test]
fn v043_unlisted_djay_playlists_are_reconnected_without_duplicating() {
    let d = tempfile::tempdir().unwrap();
    let mut sess = session(d.path());

    // First sync copies rekordbox's playlists into djay with full browser indexing.
    let opts = sess.config.sync_options();
    let (plan1, _) = appsync::plan(&mut sess, opts).unwrap();
    let rep1 = appsync::apply(&mut sess, &plan1.plan_id).unwrap();
    assert!(rep1.failed.is_empty(), "{:?}", rep1.failed);

    // Now simulate v0.4.3's bug: strip "Warm Up" out of djay's YapDatabase browser index
    // tables while leaving the playlist + item records in `database2` (and mappings/baseline intact).
    let dj_path = sess.config.djay_db.clone().unwrap();
    let (warm_id, total_before, keep_ids) = {
        let dj = sess.read_side(Side::Djay).unwrap();
        let warm = dj
            .playlists
            .values()
            .find(|p| p.name == "Warm Up")
            .unwrap()
            .native_id
            .clone();
        let keep: Vec<String> = dj
            .playlists
            .values()
            .filter(|p| p.native_id != warm)
            .map(|p| p.native_id.clone())
            .collect();
        (warm, dj.playlists.len(), keep)
    };
    {
        let conn = rusqlite::Connection::open(&dj_path).unwrap();
        let warm_rid: i64 = conn
            .query_row(
                "SELECT rowid FROM database2 WHERE collection='mediaItemPlaylists' AND key=?1",
                [&warm_id],
                |r| r.get(0),
            )
            .unwrap();
        // Rebuild root view page with every playlist except Warm Up.
        let mut keep_bytes = Vec::new();
        let mut keep_rids = Vec::new();
        for id in &keep_ids {
            let rid: i64 = conn
                .query_row(
                    "SELECT rowid FROM database2 WHERE collection='mediaItemPlaylists' AND key=?1",
                    [id],
                    |r| r.get(0),
                )
                .unwrap();
            keep_rids.push(rid);
            keep_bytes.extend(rid.to_le_bytes());
        }
        conn.execute("DELETE FROM view_mediaItemPlaylistsView_map", [])
            .unwrap();
        conn.execute("DELETE FROM view_mediaItemPlaylistsView_page", [])
            .unwrap();
        for rid in &keep_rids {
            conn.execute(
                "INSERT INTO view_mediaItemPlaylistsView_map VALUES (?1, 'one')",
                [rid],
            )
            .unwrap();
        }
        conn.execute(
            r#"INSERT INTO view_mediaItemPlaylistsView_page VALUES ('one', ?1, NULL, ?2, ?3)"#,
            rusqlite::params![
                twolibrary_djay::index::ROOT,
                keep_rids.len() as i64,
                keep_bytes
            ],
        )
        .unwrap();
        conn.execute(
            "DELETE FROM view_mediaItemPlaylistView_map WHERE pageKey IN (SELECT pageKey FROM view_mediaItemPlaylistView_page WHERE \"group\"=?1)",
            [&warm_id],
        )
        .unwrap();
        conn.execute(
            "DELETE FROM view_mediaItemPlaylistView_page WHERE \"group\"=?1",
            [&warm_id],
        )
        .unwrap();
        conn.execute(
            "DELETE FROM secondaryIndex_mediaItemPlaylistIndex WHERE rowid=?1",
            [warm_rid],
        )
        .unwrap();
        conn.execute(
            "DELETE FROM relationship_relationship WHERE src=?1 OR dst=?1",
            [warm_rid],
        )
        .unwrap();
    }

    // Scan reports 1 fewer listed djay playlist and 1 unlisted record; browse hides unlisted ones.
    let sc = appsync::scan(&mut sess).unwrap();
    assert_eq!(sc.report.djay.playlists, total_before - 1);
    assert_eq!(sc.report.djay.playlist_records, total_before);
    assert_eq!(sc.report.djay.unlisted, 1);
    let browsed = twolibrary_app::browse::browse(&sess, Side::Djay).unwrap();
    assert_eq!(browsed.playlists.len(), total_before - 1);

    // Plan proposes RepairPlaylist (not CreatePlaylist) to reconnect Warm Up in place.
    let opts = sess.config.sync_options();
    let (plan2, _) = appsync::plan(&mut sess, opts).unwrap();
    assert_eq!(plan2.ops.len(), 1, "{plan2:#?}");
    assert!(
        matches!(&plan2.ops[0].action, Action::RepairPlaylist { playlist_native_id, .. } if playlist_native_id == &warm_id),
        "{plan2:#?}"
    );

    let rep2 = appsync::apply(&mut sess, &plan2.plan_id).unwrap();
    assert!(rep2.failed.is_empty(), "{:?}", rep2.failed);

    // After repair: all playlists listed, 0 unlisted, 0 inconsistent, no duplicate created.
    let sc_after = appsync::scan(&mut sess).unwrap();
    assert_eq!(sc_after.report.djay.playlists, total_before);
    assert_eq!(sc_after.report.djay.playlist_records, total_before);
    assert_eq!(sc_after.report.djay.unlisted, 0);
    assert_eq!(sc_after.report.djay.inconsistent, 0);
    let browsed_after = twolibrary_app::browse::browse(&sess, Side::Djay).unwrap();
    assert_eq!(browsed_after.playlists.len(), total_before);

    // Clean no-op afterwards.
    let opts = sess.config.sync_options();
    let (plan3, _) = appsync::plan(&mut sess, opts).unwrap();
    assert!(plan3.ops.is_empty(), "{plan3:#?}");
    assert!(plan3.conflicts.is_empty(), "{plan3:#?}");
}

#[test]
fn status_ignores_permanent_limits_and_held_items() {
    let d = tempfile::tempdir().unwrap();
    let mut sess = session(d.path());
    // One-way rekordbox -> djay (so djay-only playlists are held, and rekordbox memory cues are permanent limits).
    sess.config.direction = twolibrary_core::plan::Direction::RekordboxToDjay;
    sess.config.playlist_direction = Some(twolibrary_core::plan::Direction::RekordboxToDjay);
    sess.config.save(&sess.store).unwrap();

    // First sync brings all writable changes into djay.
    let opts = sess.config.sync_options();
    let (p, _) = appsync::plan(&mut sess, opts).unwrap();
    appsync::apply(&mut sess, &p.plan_id).unwrap();

    // Add a memory cue to a matched rekordbox track (djay doesn't support memory cues -> Blocked with WriteMemoryCues).
    let matched_rb_id = appsync::scan(&mut sess)
        .unwrap()
        .tracks
        .into_iter()
        .find_map(|m| (m.djay.is_some()).then_some(m.rekordbox).flatten())
        .expect("a matched track");
    {
        let rb_path = sess.config.rekordbox_db.clone().unwrap();
        let conn = rusqlite::Connection::open(&rb_path).unwrap();
        if let Ok(Some(key)) = sess.rb_key(&rb_path) {
            conn.pragma_update(None, "key", &key.0).unwrap();
        }
        conn.execute(
            "INSERT INTO djmdCue(ID, ContentID, InMsec, OutMsec, Kind, Color, ColorTableIndex, ActiveLoop, Comment, BeatLoopSize, CueMicrosec, ContentUUID, created_at, updated_at) VALUES ('999', ?1, 2500, -1, 0, -1, 1, 0, 'Mem', 0, 2500000, 'uuid-1', '2026-01-01 00:00:00.000 +00:00', '2026-01-01 00:00:00.000 +00:00')",
            [&matched_rb_id],
        )
        .unwrap();
    }

    // Plan has the permanent-limit blocked item (WriteMemoryCues), 0 ops, 0 conflicts.
    let opts = sess.config.sync_options();
    let (p2, _) = appsync::plan(&mut sess, opts).unwrap();
    assert!(p2.ops.is_empty(), "{p2:#?}");
    assert!(
        p2.blocked
            .iter()
            .any(|b| b.missing == vec![twolibrary_core::compat::Capability::WriteMemoryCues]),
        "expected WriteMemoryCues permanent limit in blocked: {p2:#?}"
    );

    // Status must still report Ready ("Libraries are in sync"), not Pending/Blocked!
    let st = twolibrary_app::switch::status(&mut sess);
    assert_eq!(
        st.state,
        twolibrary_app::switch::SyncState::Ready,
        "permanent limits must not produce fake pending/blocked status: {st:#?}"
    );
}

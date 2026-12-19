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
fn playlist_with_a_local_track_djay_lacks_imports_it_and_includes_every_track() {
    let d = tempfile::tempdir().unwrap();
    let mut sess = session(d.path());
    let opts = sess.config.sync_options();
    let (plan, _) = appsync::plan(&mut sess, opts).unwrap();
    assert!(
        plan.ops.iter().any(|o| matches!(
            &o.action,
            Action::RegisterTrack {
                materialize_only: false,
                ..
            }
        )),
        "expected RegisterTrack op for rekordbox-only local track: {plan:#?}"
    );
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
    assert_eq!(
        warm_up.0.len(),
        2,
        "both local tracks in Warm Up should sync into djay Pro"
    );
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
    assert_eq!(created.entries.len(), 2);
    let idx = dj.playlist_index.as_ref().unwrap();
    assert!(idx.incomplete_playlists.is_empty(), "{idx:#?}");
    assert!(idx.missing_media_items.is_empty(), "{idx:#?}");

    // Clean afterwards: nothing to write, nothing blocked about it.
    let opts = sess.config.sync_options();
    let (plan, _) = appsync::plan(&mut sess, opts).unwrap();
    assert!(plan.ops.is_empty(), "{:#?}", plan.ops);
    assert!(plan.conflicts.is_empty(), "{:#?}", plan.conflicts);
}

#[test]
fn streaming_only_track_is_left_out_without_blocking_playlist() {
    let d = tempfile::tempdir().unwrap();
    let mut sess = session(d.path());
    // Add a streaming-only track (no local file path) into rekordbox's "Warm Up" playlist.
    let rb_path = sess.config.rekordbox_db.clone().unwrap();
    {
        let conn = rusqlite::Connection::open(&rb_path).unwrap();
        if let Ok(Some(key)) = sess.rb_key(&rb_path) {
            conn.pragma_update(None, "key", &key.0).unwrap();
        }
        conn.execute(
            "INSERT INTO djmdContent(ID, FolderPath, Title, ArtistID, AlbumID, Length, FileSize, UUID, created_at, updated_at) VALUES ('900', 'spotify:track:abc123', 'Streamed Only', NULL, NULL, 180, 0, 'stream-uuid-1', '2026-01-01 00:00:00.000 +00:00', '2026-01-01 00:00:00.000 +00:00')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO djmdSongPlaylist(ID, PlaylistID, ContentID, TrackNo, UUID, created_at, updated_at) VALUES ('901', '11', '900', 3, 'sp-stream-1', '2026-01-01 00:00:00.000 +00:00', '2026-01-01 00:00:00.000 +00:00')",
            [],
        )
        .unwrap();
    }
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
        .expect("Warm Up create op");
    assert_eq!(
        warm_up.0.len(),
        2,
        "both local tracks kept, streaming left out"
    );
    assert!(
        warm_up.1.contains("1 of its 3 tracks"),
        "expected reason noting 1 streaming track left out: {}",
        warm_up.1
    );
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

#[test]
fn v050_blank_partial_breakbeat_heals_and_imports_missing_tracks_in_one_sync() {
    use twolibrary_core::plan::Direction;

    let d = tempfile::tempdir().unwrap();
    let mut sess = session(d.path());
    // One-way playlists only (cues off, playlists rekordbox -> djay).
    sess.config.direction = Direction::Off;
    sess.config.playlist_direction = Some(Direction::RekordboxToDjay);
    sess.config.save(&sess.store).unwrap();

    // First sync creates Warm Up (2 tracks) cleanly, establishing mappings & baseline.
    let opts = sess.config.sync_options();
    let (plan1, _) = appsync::plan(&mut sess, opts).unwrap();
    let rep1 = appsync::apply(&mut sess, &plan1.plan_id).unwrap();
    assert!(rep1.failed.is_empty(), "{:?}", rep1.failed);

    // Now construct the exact v0.5.0 failure state on disk:
    // - rekordbox gets a "Breakbeat" playlist with 12 local tracks:
    //   2 already matched to djay tracks (which lack `mediaItems` rows in djay)
    //   + 10 brand-new local rekordbox tracks djay has never seen.
    // - djay already has a listed "Breakbeat" with ONLY the 2 tracks, NO `mediaItems` rows,
    //   and NO `mediaItemPlaylistItemMediaItem` edges (rendering 2 blank rows),
    //   and `yap2` versionTags set to '5' (plus cloudKit = 'ck-9').
    let rb_path = sess.config.rekordbox_db.clone().unwrap();
    let dj_path = sess.config.djay_db.clone().unwrap();
    let matched_pairs: Vec<(String, String)> = appsync::scan(&mut sess)
        .unwrap()
        .tracks
        .into_iter()
        .filter_map(|m| Some((m.rekordbox?, m.djay?)))
        .take(2)
        .collect();
    assert_eq!(matched_pairs.len(), 2);

    // 1. Add Breakbeat with the 2 matched tracks to rekordbox and sync it into djay so it is paired & baselined.
    {
        let conn = rusqlite::Connection::open(&rb_path).unwrap();
        if let Ok(Some(key)) = sess.rb_key(&rb_path) {
            conn.pragma_update(None, "key", &key.0).unwrap();
        }
        conn.execute(
            "INSERT INTO djmdPlaylist(ID, Seq, Name, Attribute, ParentID, UUID, created_at, updated_at) VALUES ('77', 99, 'Breakbeat', 0, 'root', 'pl-bb-uuid', '2026-01-01 00:00:00.000 +00:00', '2026-01-01 00:00:00.000 +00:00')",
            [],
        )
        .unwrap();
        for (idx, (rb_id, _)) in matched_pairs.iter().enumerate() {
            conn.execute(
                "INSERT INTO djmdSongPlaylist(ID, PlaylistID, ContentID, TrackNo, UUID, created_at, updated_at) VALUES (?1, '77', ?2, ?3, ?4, '2026-01-01 00:00:00.000 +00:00', '2026-01-01 00:00:00.000 +00:00')",
                rusqlite::params![format!("770{idx}"), rb_id, idx as i64 + 1, format!("sp-bb-{idx}")],
            )
            .unwrap();
        }
    }
    let opts = sess.config.sync_options();
    let (p_seed, _) = appsync::plan(&mut sess, opts).unwrap();
    let r_seed = appsync::apply(&mut sess, &p_seed.plan_id).unwrap();
    assert!(r_seed.failed.is_empty(), "{:?}", r_seed.failed);

    // 2. Break djay back to v0.5.0 state (delete mediaItems & mediaItemPlaylistItemMediaItem edges
    //    for those 2 tracks, seed yap2 versionTags) and add 10 more local tracks to Breakbeat in rekordbox!
    {
        let conn = rusqlite::Connection::open(&dj_path).unwrap();
        for (_, dj_id) in &matched_pairs {
            conn.execute(
                "DELETE FROM database2 WHERE collection='mediaItems' AND key=?1",
                [dj_id],
            )
            .unwrap();
        }
        conn.execute(
            "DELETE FROM relationship_relationship WHERE name='mediaItemPlaylistItemMediaItem'",
            [],
        )
        .unwrap();
        for (ext, tag) in [
            ("mediaItemsView", "5"),
            ("mediaView", "5"),
            ("searchIndex", "5"),
            ("relationship", "5"),
            ("mediaItemPlaylistView", "5"),
            ("cloudKit", "ck-9"),
        ] {
            conn.execute(
                "INSERT OR REPLACE INTO yap2(extension, key, data) VALUES (?1, 'versionTag', ?2)",
                rusqlite::params![ext, tag],
            )
            .unwrap();
        }
    }
    {
        let conn = rusqlite::Connection::open(&rb_path).unwrap();
        if let Ok(Some(key)) = sess.rb_key(&rb_path) {
            conn.pragma_update(None, "key", &key.0).unwrap();
        }
        for i in 0..10usize {
            let cid = format!("80{i}");
            let path = format!("/Users/dj/Music/Breakbeat/Track {i:02}.mp3");
            let title = format!("Break Track {i:02}");
            conn.execute(
                "INSERT INTO djmdContent(ID, FolderPath, Title, ArtistID, AlbumID, Length, FileSize, UUID, created_at, updated_at) VALUES (?1, ?2, ?3, NULL, NULL, 240, 8000000, ?4, '2026-01-01 00:00:00.000 +00:00', '2026-01-01 00:00:00.000 +00:00')",
                rusqlite::params![cid, path, title, format!("bb-trk-{i}")],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO djmdSongPlaylist(ID, PlaylistID, ContentID, TrackNo, UUID, created_at, updated_at) VALUES (?1, '77', ?2, ?3, ?4, '2026-01-01 00:00:00.000 +00:00', '2026-01-01 00:00:00.000 +00:00')",
                rusqlite::params![format!("771{i}"), cid, (i + 3) as i64, format!("sp-bb-new-{i}")],
            )
            .unwrap();
        }
    }

    // 3. Scan detects the missing mediaItems and incomplete Breakbeat playlist without blocking.
    let sc_before = appsync::scan(&mut sess).unwrap();
    assert!(sc_before.report.djay.missing_media_items >= 2);
    assert!(sc_before.report.djay.incomplete_playlists >= 1);
    assert_eq!(sc_before.report.djay.inconsistent, 0);

    // 4. ONE plan + ONE apply heals everything: materializes the 2 tracks, imports the 10 new tracks,
    //    updates Breakbeat to all 12 songs with full mediaItemPlaylistItemMediaItem edges & yap2 resets!
    let opts = sess.config.sync_options();
    let (plan_fix, _) = appsync::plan(&mut sess, opts).unwrap();
    assert!(plan_fix.conflicts.is_empty(), "{plan_fix:#?}");
    assert!(plan_fix.blocked.is_empty(), "{plan_fix:#?}");
    let materialize_n = plan_fix
        .ops
        .iter()
        .filter(|o| {
            matches!(
                o.action,
                Action::RegisterTrack {
                    materialize_only: true,
                    ..
                }
            )
        })
        .count();
    let import_n = plan_fix
        .ops
        .iter()
        .filter(|o| {
            matches!(
                o.action,
                Action::RegisterTrack {
                    materialize_only: false,
                    ..
                }
            )
        })
        .count();
    assert_eq!(materialize_n, 2, "{plan_fix:#?}");
    assert_eq!(import_n, 10, "{plan_fix:#?}");
    assert!(
        plan_fix.ops.iter().any(|o| matches!(
            &o.action,
            Action::SetPlaylistEntries { expected, desired, .. }
                if expected.len() == 2 && desired.len() == 12
        )),
        "expected Breakbeat updated from 2 -> 12 tracks: {plan_fix:#?}"
    );

    let rep_fix = appsync::apply(&mut sess, &plan_fix.plan_id).unwrap();
    assert!(rep_fix.failed.is_empty(), "{:?}", rep_fix.failed);

    // 5. Verify Breakbeat now has all 12 songs, every single one in mediaItems and linked via edges.
    let dj_after = sess.read_side(Side::Djay).unwrap();
    let bb = dj_after
        .playlists
        .values()
        .find(|p| p.name == "Breakbeat")
        .expect("Breakbeat in djay");
    assert_eq!(bb.entries.len(), 12);
    let idx_after = dj_after.playlist_index.as_ref().unwrap();
    assert!(idx_after.problem.is_none());
    assert!(idx_after.unlisted.is_empty());
    assert!(idx_after.inconsistent.is_empty());
    assert!(
        idx_after.incomplete_playlists.is_empty(),
        "{:?}",
        idx_after.incomplete_playlists
    );
    assert!(
        idx_after.missing_media_items.is_empty(),
        "{:?}",
        idx_after.missing_media_items
    );

    let conn = rusqlite::Connection::open(&dj_path).unwrap();
    let bb_rid: i64 = conn
        .query_row(
            "SELECT rowid FROM database2 WHERE collection='mediaItemPlaylists' AND key=?1",
            [&bb.native_id],
            |r| r.get(0),
        )
        .unwrap();
    let linked_songs: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM relationship_relationship AS pl \
             JOIN relationship_relationship AS mi ON mi.src = pl.src AND mi.name = 'mediaItemPlaylistItemMediaItem' \
             JOIN database2 AS track ON track.rowid = CAST(mi.dst AS INTEGER) AND track.collection = 'mediaItems' \
             WHERE pl.name = 'mediaItemPlaylistItemPlaylist' AND CAST(pl.dst AS INTEGER) = ?1",
            [bb_rid],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(linked_songs, 12);
    let view_tag: String = conn
        .query_row(
            "SELECT data FROM yap2 WHERE extension='mediaItemsView' AND key='versionTag'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(view_tag, "0");
    let ck_tag: String = conn
        .query_row(
            "SELECT data FROM yap2 WHERE extension='cloudKit' AND key='versionTag'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ck_tag, "ck-9");

    // 6. Follow-up comparison is a clean 0-op no-op.
    let opts = sess.config.sync_options();
    let (plan_done, sc_done) = appsync::plan(&mut sess, opts).unwrap();
    assert!(plan_done.ops.is_empty(), "{plan_done:#?}");
    assert!(plan_done.conflicts.is_empty(), "{plan_done:#?}");
    assert_eq!(sc_done.djay.incomplete_playlists, 0);
    assert_eq!(sc_done.djay.missing_media_items, 0);
}

#[test]
fn v060_bad_artist_tag_and_unlinked_location_heal_in_one_sync() {
    use twolibrary_djay::tsaf::{self, Value};

    let d = tempfile::tempdir().unwrap();
    let mut sess = session(d.path());
    let opts = sess.config.sync_options();
    let (plan1, _) = appsync::plan(&mut sess, opts).unwrap();
    let rep1 = appsync::apply(&mut sess, &plan1.plan_id).unwrap();
    assert!(rep1.failed.is_empty(), "{:?}", rep1.failed);

    // Find the rekordbox-only track that was imported into djay Pro.
    let imported_key = plan1
        .ops
        .iter()
        .find_map(|o| match &o.action {
            Action::RegisterTrack {
                target_native_id,
                materialize_only: false,
                ..
            } => Some(target_native_id.clone()),
            _ => None,
        })
        .expect("expected newly imported track in first sync");

    let dj_path = sess.config.djay_db.clone().unwrap();
    let native_bookmark = b"book-existing-native-djay-track".to_vec();
    let native_key: String = {
        let conn = rusqlite::Connection::open(&dj_path).unwrap();
        // Give one pre-existing djay track a macOS bookmark (like real djay Pro on macOS).
        let (nkey, nloc): (String, Vec<u8>) = conn
            .query_row(
                "SELECT key, data FROM database2 WHERE collection='localMediaItemLocations' AND key != ?1 LIMIT 1",
                [&imported_key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        let mut ndoc = tsaf::decode(&nloc).unwrap();
        ndoc.root
            .as_object_mut()
            .unwrap()
            .set("urlBookmarkData", Value::Data(native_bookmark.clone()));
        conn.execute(
            "UPDATE database2 SET data=?1 WHERE collection='localMediaItemLocations' AND key=?2",
            rusqlite::params![tsaf::encode(&ndoc).unwrap(), &nkey],
        )
        .unwrap();

        // Corrupt the imported track back to v0.6.0's shape (0x0b artistUUIDs + file://-only).
        let mi_blob: Vec<u8> = conn
            .query_row(
                "SELECT data FROM database2 WHERE collection='mediaItems' AND key=?1",
                [&imported_key],
                |r| r.get(0),
            )
            .unwrap();
        let mut mi_doc = tsaf::decode(&mi_blob).unwrap();
        if let Some(Value::Array { tag, .. }) =
            mi_doc.root.as_object_mut().unwrap().get_mut("artistUUIDs")
        {
            *tag = tsaf::TAG_SET;
        }
        conn.execute(
            "UPDATE database2 SET data=?1 WHERE collection='mediaItems' AND key=?2",
            rusqlite::params![tsaf::encode(&mi_doc).unwrap(), &imported_key],
        )
        .unwrap();

        let loc_blob: Vec<u8> = conn
            .query_row(
                "SELECT data FROM database2 WHERE collection='localMediaItemLocations' AND key=?1",
                [&imported_key],
                |r| r.get(0),
            )
            .unwrap();
        let mut loc_doc = tsaf::decode(&loc_blob).unwrap();
        if let Some(Value::Array { items, .. }) =
            loc_doc.root.as_object_mut().unwrap().get_mut("sourceURIs")
        {
            items.retain(|v| {
                v.as_str()
                    .is_none_or(|s| !s.starts_with("third-party:rekordbox:"))
            });
        }
        conn.execute(
            "UPDATE database2 SET data=?1 WHERE collection='localMediaItemLocations' AND key=?2",
            rusqlite::params![tsaf::encode(&loc_doc).unwrap(), &imported_key],
        )
        .unwrap();
        nkey
    };

    // One plan + apply heals both artistUUIDs (0x0b -> 0x0c) and third-party:rekordbox: URI.
    let opts = sess.config.sync_options();
    let (plan_heal, _) = appsync::plan(&mut sess, opts).unwrap();
    assert!(
        plan_heal.ops.iter().any(|o| matches!(
            &o.action,
            Action::RegisterTrack {
                target_native_id,
                source_native_id: Some(_),
                materialize_only: true,
                ..
            } if target_native_id == &imported_key
        )),
        "expected repair op for {imported_key}: {plan_heal:#?}"
    );
    let rep_heal = appsync::apply(&mut sess, &plan_heal.plan_id).unwrap();
    assert!(rep_heal.failed.is_empty(), "{:?}", rep_heal.failed);

    {
        let conn = rusqlite::Connection::open(&dj_path).unwrap();
        let mi_blob: Vec<u8> = conn
            .query_row(
                "SELECT data FROM database2 WHERE collection='mediaItems' AND key=?1",
                [&imported_key],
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
                [&imported_key],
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
        assert!(uris.iter().any(|v| v
            .as_str()
            .is_some_and(|s| s.starts_with("third-party:rekordbox:track:"))));

        let n_blob: Vec<u8> = conn
            .query_row(
                "SELECT data FROM database2 WHERE collection='localMediaItemLocations' AND key=?1",
                [&native_key],
                |r| r.get(0),
            )
            .unwrap();
        let n_doc = tsaf::decode(&n_blob).unwrap();
        assert_eq!(
            n_doc.root.as_object().unwrap().get("urlBookmarkData"),
            Some(&Value::Data(native_bookmark))
        );
    }

    // Follow-up plan is a clean 0-op no-op.
    let opts = sess.config.sync_options();
    let (plan_done, _) = appsync::plan(&mut sess, opts).unwrap();
    assert!(plan_done.ops.is_empty(), "{plan_done:#?}");
    assert!(plan_done.conflicts.is_empty(), "{plan_done:#?}");
}

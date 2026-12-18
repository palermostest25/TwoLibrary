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
}

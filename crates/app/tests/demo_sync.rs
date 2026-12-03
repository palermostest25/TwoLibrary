//! Demo libraries end to end: tracks match by file and by title/artist/length,
//! cues and playlists sync both ways, and a second comparison is clean.

use twolibrary_app::config::Paths;
use twolibrary_app::sync::{self as appsync, Session};

#[test]
fn demo_libraries_sync_both_ways() {
    let d = tempfile::tempdir().unwrap();
    let paths = Paths::new(d.path().join("data"));
    let mut sess = Session::open(paths).unwrap();
    twolibrary_app::demo::create(&mut sess, &d.path().join("demo")).unwrap();
    sess.probe = Box::new(twolibrary_platform::process::FixedProbe {
        rekordbox: Ok(false),
        djay: Ok(false),
    });

    let scan = appsync::scan(&mut sess).unwrap().report;
    assert_eq!(scan.matched, 5, "{scan:?}");
    assert_eq!(scan.matched_by.get("metadata"), Some(&2));

    let opts = sess.config.sync_options();
    let (plan, _) = appsync::plan(&mut sess, opts).unwrap();
    assert!(plan.ops.len() >= 5, "{:?}", plan.ops);
    let rep = appsync::apply(&mut sess, &plan.plan_id).unwrap();
    assert!(rep.failed.is_empty(), "{:?}", rep.failed);

    let scan = appsync::scan(&mut sess).unwrap().report;
    assert_eq!(scan.rekordbox.cues, scan.djay.cues);
    let opts = sess.config.sync_options();
    let (plan, _) = appsync::plan(&mut sess, opts).unwrap();
    assert!(plan.ops.is_empty(), "{:?}", plan.ops);
}

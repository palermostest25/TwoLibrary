//! Scale check: N synthetic tracks in both libraries (default 50,000), with
//! cues and a few large playlists; measures scan + plan time and peak memory.
//!   cargo run --release -p twolibrary-app --example scale -- 50000
use std::time::Instant;
use twolibrary_app::config::Paths;
use twolibrary_app::sync::{apply, plan, Session};
use twolibrary_djay::synth::{cue_point, SynthLibrary, ROOT};
use twolibrary_platform::process::FixedProbe;

fn peak_rss_kb() -> Option<u64> {
    std::fs::read_to_string("/proc/self/status")
        .ok()?
        .lines()
        .find(|l| l.starts_with("VmHWM"))?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

fn main() {
    let n: usize = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(50_000);
    let dir = tempfile::tempdir().unwrap();
    let t0 = Instant::now();
    let rb_db = dir.path().join("master.db");
    let paths: Vec<String> = (0..n)
        .map(|i| format!("/Users/dj/Music/Artist {}/Track {i}.mp3", i % 500))
        .collect();
    {
        let c = twolibrary_rekordbox::synth::create(&rb_db, None, &[]).unwrap();
        c.execute_batch("BEGIN").unwrap();
        for (i, p) in paths.iter().enumerate() {
            c.execute(
                "INSERT INTO djmdContent(ID, FolderPath, Title, ArtistID, Length, UUID, created_at, updated_at) VALUES (?1, ?2, ?3, '1', 300, ?4, 'x', 'x')",
                rusqlite::params![(1000 + i).to_string(), p, format!("Track {i}"), format!("u{i}")],
            )
            .unwrap();
            if i % 2 == 0 {
                twolibrary_rekordbox::synth::add_cue(
                    &c,
                    &format!("c{i}"),
                    &(1000 + i).to_string(),
                    1,
                    1000,
                    -1,
                    "",
                )
                .unwrap();
            }
        }
        for p in 0..10 {
            let ids: Vec<String> = (0..2000)
                .map(|k| (1000 + (p * 2000 + k) % n).to_string())
                .collect();
            let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
            twolibrary_rekordbox::synth::add_playlist(
                &c,
                &format!("pl{p}"),
                &format!("List {p}"),
                0,
                "root",
                &refs,
            )
            .unwrap();
        }
        c.execute_batch("COMMIT").unwrap();
    }
    let dj_db = dir.path().join("MediaLibrary.db");
    {
        let mut l = SynthLibrary::create(&dj_db).unwrap();
        l.conn.execute_batch("BEGIN").unwrap();
        for (i, p) in paths.iter().enumerate() {
            let key = format!("k{i:08}");
            l.add_track(
                &key,
                &format!("Track {i}"),
                "A",
                300.0,
                &format!("file://{}", p.replace(' ', "%20")),
            )
            .unwrap();
            if i % 2 == 0 {
                l.set_cues(
                    &key,
                    &format!("Track {i}"),
                    "A",
                    300.0,
                    vec![cue_point(1.0, -1.0, 0, None)],
                )
                .unwrap();
            }
        }
        for p in 0..10 {
            let items: Vec<(String, String)> = (0..2000)
                .map(|k| (format!("I{p}-{k}"), format!("k{:08}", (p * 2000 + k) % n)))
                .collect();
            let refs: Vec<(&str, &str)> = items
                .iter()
                .map(|(a, b)| (a.as_str(), b.as_str()))
                .collect();
            l.add_playlist(&format!("P{p}"), &format!("List {p}"), ROOT, 1, &refs)
                .unwrap();
        }
        l.conn.execute_batch("COMMIT").unwrap();
    }
    let build = t0.elapsed();
    let mut sess = Session::open(Paths::new(dir.path().join("data"))).unwrap();
    sess.config.rekordbox_db = Some(rb_db);
    sess.config.djay_db = Some(dj_db);
    sess.probe = Box::new(FixedProbe {
        rekordbox: Ok(false),
        djay: Ok(false),
    });
    let t1 = Instant::now();
    let (p, rep) = {
        let o = sess.config.sync_options();
        plan(&mut sess, o)
    }
    .unwrap();
    let first = t1.elapsed();
    let t2 = Instant::now();
    apply(&mut sess, &p.plan_id).unwrap();
    let apply_t = t2.elapsed();
    let t3 = Instant::now();
    let (p2, _) = {
        let o = sess.config.sync_options();
        plan(&mut sess, o)
    }
    .unwrap();
    let steady = t3.elapsed();
    println!(
        "tracks={n} matched={} playlists_paired={} first_plan={:?} (ops {}, conflicts {}, blocked {}) baseline_apply={:?} steady_plan={:?} (ops {}, conflicts {}) files_hashed={} build={:?} peak_rss_kb={:?}",
        rep.matched, rep.playlists_paired, first, p.ops.len(), p.conflicts.len(), p.blocked.len(), apply_t, steady, p2.ops.len(), p2.conflicts.len(), rep.files_hashed, build, peak_rss_kb()
    );
}

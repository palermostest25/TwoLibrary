//! Demo libraries: a small rekordbox `master.db` and djay `MediaLibrary.db`
//! that share some tracks (same files, and same recordings stored in
//! different folders), with cues and playlists that differ. Used for the
//! automated UI screenshots and to try TwoLibrary without touching real
//! libraries.

use crate::sync::Session;
use crate::{AppError, Result};
use twolibrary_djay::library::DjayError;

fn sq(e: rusqlite::Error) -> AppError {
    AppError::Djay(DjayError::Sqlite(e))
}
use std::path::Path;
use twolibrary_djay::synth::{cue_point, SynthLibrary};
use twolibrary_platform::known_keys::REKORDBOX_MASTER_DB;
use twolibrary_rekordbox::synth::{self as rbsynth, SynthTrack};

const TRACKS: [(&str, &str, &str); 6] = [
    ("Midnight Drive", "Nova Lane", "Midnight Drive.mp3"),
    (
        "Paper Planes (Extended Mix)",
        "The Outline",
        "Paper Planes (Extended Mix).mp3",
    ),
    ("Low Tide", "Harbour", "Low Tide.flac"),
    ("Glasshouse", "Kite Theory", "Glasshouse.wav"),
    ("Sunday Static", "Nova Lane", "Sunday Static.mp3"),
    ("Blue Hour", "Meridian", "Blue Hour.aiff"),
];

/// Create both demo libraries in `dir` and point the session at them.
pub fn create(sess: &mut Session, dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let music = dir.join("Music");
    let rb_db = dir.join("master.db");
    let dj_db = dir.join("MediaLibrary.db");
    for p in [&rb_db, &dj_db] {
        let _ = std::fs::remove_file(p);
    }
    let m = music.to_string_lossy().replace('\\', "/");
    let rb_paths: Vec<String> = TRACKS.iter().map(|t| format!("{m}/{}", t.2)).collect();
    let rb_tracks: Vec<SynthTrack> = TRACKS
        .iter()
        .enumerate()
        .map(|(i, t)| SynthTrack {
            id: ["1", "2", "3", "4", "5", "6"][i],
            title: t.0,
            path: &rb_paths[i],
            length_s: 300 + i as i64 * 17,
        })
        .collect();
    let c = rbsynth::create(&rb_db, Some(REKORDBOX_MASTER_DB), &rb_tracks).map_err(sq)?;
    for (i, t) in TRACKS.iter().enumerate() {
        let aid = format!("a{i}");
        c.execute(
            "INSERT OR IGNORE INTO djmdArtist(ID, Name, created_at, updated_at) VALUES (?1, ?2, '2026-01-01', '2026-01-01')",
            [&aid, t.1],
        )
        .map_err(sq)?;
        c.execute(
            "UPDATE djmdContent SET ArtistID = ?1 WHERE ID = ?2",
            [&aid, &(i + 1).to_string()],
        )
        .map_err(sq)?;
    }
    rbsynth::add_cue(&c, "c1", "1", 1, 1_000, -1, "Intro").map_err(sq)?;
    rbsynth::add_cue(&c, "c2", "1", 2, 64_000, -1, "Drop").map_err(sq)?;
    rbsynth::add_cue(&c, "c3", "2", 1, 500, -1, "").map_err(sq)?;
    rbsynth::add_cue(&c, "c4", "3", 3, 32_000, 40_000, "Loop").map_err(sq)?;
    rbsynth::add_playlist(&c, "10", "Friday Set", 0, "root", &["1", "2", "3"]).map_err(sq)?;
    rbsynth::add_playlist(&c, "11", "Warm Up", 0, "root", &["5", "6"]).map_err(sq)?;
    drop(c);

    let mut l = SynthLibrary::create(&dj_db).map_err(sq)?;
    for (i, t) in TRACKS.iter().enumerate().take(5) {
        let key = format!("dj{i}");
        let dur = (300 + i * 17) as f32;
        // Tracks 4 and 5 live in a different folder in djay (matched by
        // title, artist and length).
        let folder = if i >= 3 {
            format!("{m}/djay imports")
        } else {
            m.clone()
        };
        let url = format!("file://{}/{}", folder, t.2).replace(' ', "%20");
        let url = if url.starts_with("file:///") || url.starts_with("file://C") {
            url
        } else {
            url.replacen("file://", "file:///", 1)
        };
        l.add_track(&key, t.0, t.1, dur, &url).map_err(sq)?;
    }
    l.set_cues(
        "dj0",
        TRACKS[0].0,
        TRACKS[0].1,
        300.0,
        vec![
            cue_point(1.0, -1.0, 0, Some("Intro")),
            cue_point(96.0, -1.0, 3, Some("Break")),
        ],
    )
    .map_err(sq)?;
    l.set_cues(
        "dj3",
        TRACKS[3].0,
        TRACKS[3].1,
        351.0,
        vec![
            cue_point(16.0, -1.0, 0, None),
            cue_point(48.0, 56.0, 1, Some("Build")),
        ],
    )
    .map_err(sq)?;
    l.add_playlist(
        "D-1",
        "Imported",
        twolibrary_djay::synth::ROOT,
        1,
        &[("DI-1", "dj0"), ("DI-2", "dj4")],
    )
    .map_err(sq)?;
    drop(l);

    sess.config.rekordbox_db = Some(rb_db);
    sess.config.djay_db = Some(dj_db);
    sess.save_config()?;
    Ok(())
}

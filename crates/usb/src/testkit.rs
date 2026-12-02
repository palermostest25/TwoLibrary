//! Synthetic, redistributable test sticks: self-generated sine tones,
//! synthetic ANLZ files and a OneLibrary database encrypted with a test
//! passphrase. No copyrighted audio, no vendor secrets.

use std::collections::BTreeMap;
use std::path::Path;
use twolibrary_usb_device::anlz::synth::{self, SynthCue};
use twolibrary_usb_onelibrary::{OlPlaylist, OlTrack, OneLibrary};

pub const TEST_PASSPHRASE: &str = "twolibrary-synthetic-test-passphrase";

/// 16-bit mono PCM WAV with a sine tone.
pub fn sine_wav(freq_hz: f64, millis: u32, sample_rate: u32) -> Vec<u8> {
    let n = (sample_rate as u64 * millis as u64 / 1000) as usize;
    let mut data = Vec::with_capacity(n * 2);
    for i in 0..n {
        let v = (f64::sin(2.0 * std::f64::consts::PI * freq_hz * i as f64 / sample_rate as f64)
            * 0.3
            * i16::MAX as f64) as i16;
        data.extend_from_slice(&v.to_le_bytes());
    }
    let mut w = Vec::with_capacity(44 + data.len());
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&sample_rate.to_le_bytes());
    w.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(data.len() as u32).to_le_bytes());
    w.extend_from_slice(&data);
    w
}

pub struct StickSpec {
    pub tracks: u32,
    /// `(id, parent, name, is_folder, entries)`
    pub playlists: Vec<(u32, u32, String, bool, Vec<u32>)>,
    /// Hot cues per track in the extended file only (beyond the basic set).
    pub extended_only_cues: bool,
    pub tone_millis: u32,
    pub leave_wal: bool,
}

impl Default for StickSpec {
    fn default() -> Self {
        StickSpec {
            tracks: 4,
            playlists: vec![
                (1, 0, "Sets".into(), true, vec![]),
                (2, 1, "Friday — Ünïcode".into(), false, vec![1, 2, 1, 3]),
                (3, 0, "All".into(), false, vec![1, 2, 3, 4]),
            ],
            extended_only_cues: false,
            tone_millis: 200,
            leave_wal: true,
        }
    }
}

/// Build a OneLibrary stick under `root` (an ordinary directory).
pub fn make_onelibrary_stick(root: &Path, spec: &StickSpec) -> std::io::Result<OneLibrary> {
    let mut lib = OneLibrary {
        root_dir: "PIONEER".into(),
        db_path: Default::default(),
        files: vec![],
        schema_fingerprint: String::new(),
        device_name: Some("TWOLIBRARY TEST".into()),
        db_version: Some("1000".into()),
        tracks: BTreeMap::new(),
        artists: [
            (1, "Tone Generator".to_string()),
            (2, "Sine Wave Ensemble".to_string()),
        ]
        .into(),
        albums: [(1, (1, "Calibration".to_string()))].into(),
        genres: [(1, "Test Tones".to_string())].into(),
        labels: BTreeMap::new(),
        keys: [(1, "8A".to_string())].into(),
        colors: (1..=8)
            .map(|i| {
                (
                    i,
                    [
                        "Pink", "Red", "Orange", "Yellow", "Green", "Aqua", "Blue", "Purple",
                    ][i as usize - 1]
                        .to_string(),
                )
            })
            .collect(),
        images: BTreeMap::new(),
        playlists: BTreeMap::new(),
        cue_rows: 0,
        warnings: vec![],
    };
    for i in 1..=spec.tracks {
        let artist = if i % 2 == 0 {
            "Sine Wave Ensemble"
        } else {
            "Tone Generator"
        };
        let file = format!("tone {i} ({} Hz).wav", 220 * i);
        let rel = format!("Contents/{artist}/Calibration/{file}");
        let wav = sine_wav(220.0 * i as f64, spec.tone_millis, 44_100);
        let p = root.join(&rel);
        std::fs::create_dir_all(p.parent().unwrap())?;
        std::fs::write(&p, &wav)?;
        let anlz_dir = format!("PIONEER/USBANLZ/P{:03X}/{:08X}", i % 0x1000, i);
        std::fs::create_dir_all(root.join(&anlz_dir))?;
        let dev_path = format!("/{rel}");
        let hot = vec![
            SynthCue {
                hot: 1,
                loop_end_ms: None,
                time_ms: 0,
                color_id: 1,
                comment: String::new(),
            },
            SynthCue {
                hot: 2,
                loop_end_ms: Some(100),
                time_ms: 50,
                color_id: 4,
                comment: "Loop".into(),
            },
        ];
        let mem = vec![SynthCue {
            hot: 0,
            loop_end_ms: None,
            time_ms: 10,
            color_id: 0,
            comment: String::new(),
        }];
        let dat = synth::file(&[
            synth::ppth(&dev_path),
            synth::pqtz(120.0 + i as f64, 8),
            synth::pwav(400),
            synth::pcob(false, &mem),
            synth::pcob(true, &hot),
        ]);
        let mut ext_hot = hot;
        if spec.extended_only_cues {
            ext_hot.push(SynthCue {
                hot: 4,
                loop_end_ms: None,
                time_ms: 150,
                color_id: 6,
                comment: "Extra".into(),
            });
        }
        let ext = synth::file(&[
            synth::ppth(&dev_path),
            synth::pco2(false, &mem),
            synth::pco2(true, &ext_hot),
        ]);
        std::fs::write(root.join(&anlz_dir).join("ANLZ0000.DAT"), dat)?;
        std::fs::write(root.join(&anlz_dir).join("ANLZ0000.EXT"), ext)?;
        lib.tracks.insert(
            i,
            OlTrack {
                content_id: i,
                title: format!("Tone {i}"),
                artist_id: if i % 2 == 0 { 2 } else { 1 },
                album_id: 1,
                genre_id: 1,
                key_id: 1,
                color_id: (i % 8) + 1,
                rating: i % 6,
                bpmx100: 12000 + i * 100,
                length_s: 1,
                path: dev_path,
                file_name: file,
                file_size: wav.len() as u64,
                file_type: 11,
                bitrate: 705,
                bit_depth: 16,
                sample_rate: 44_100,
                analysis_path: format!("/{anlz_dir}/ANLZ0000.DAT"),
                date_added: "2026-12-01".into(),
                comment: "synthetic test tone".into(),
                ..Default::default()
            },
        );
    }
    for (id, parent, name, folder, entries) in &spec.playlists {
        lib.playlists.insert(
            *id,
            OlPlaylist {
                id: *id,
                parent: *parent,
                sequence: *id,
                name: name.clone(),
                attribute: *folder as i64,
                is_folder: *folder,
                entries: entries.clone(),
            },
        );
    }
    let dir = root.join("PIONEER/rekordbox");
    std::fs::create_dir_all(&dir)?;
    twolibrary_usb_onelibrary::synth::write_db(
        &dir.join(twolibrary_usb_onelibrary::DB_FILE),
        TEST_PASSPHRASE,
        &lib,
        spec.leave_wal,
    )
    .map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(lib)
}

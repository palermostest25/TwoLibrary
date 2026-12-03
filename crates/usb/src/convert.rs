//! OneLibrary model -> legacy Device Library model, with per-track validation
//! of the files the legacy database will point at.

use crate::stick::Stick;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use twolibrary_core::paths::safe_relative;
use twolibrary_platform::fsio::{contained, sha256_file};
use twolibrary_usb_device::anlz;
use twolibrary_usb_device::pdb::rows::TrackRow;
use twolibrary_usb_device::pdb::{Export, ExportPlaylist, Preferences};
use twolibrary_usb_device::profiles::HardwareProfile;
use twolibrary_usb_onelibrary::{OlTrack, OneLibrary};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConvertOptions {
    /// Include tracks whose analysis file is missing or unreadable. The player
    /// will show no waveform, beat grid or stored cues for them.
    pub include_without_analysis: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedTrack {
    pub content_id: u32,
    pub title: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TrackReport {
    pub content_id: u32,
    pub title: String,
    pub artist: String,
    /// Device-relative audio path.
    pub path: String,
    pub bpm_x100: u32,
    pub duration_s: u32,
    pub hot_cues_legacy: usize,
    pub hot_cues_extended: usize,
    pub memory_cues: usize,
    pub loops: usize,
    pub has_beat_grid: bool,
    pub has_waveform: bool,
    pub analysis_ok: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistReport {
    pub id: u32,
    pub path: String,
    pub is_folder: bool,
    pub entries: usize,
    /// Entries left out because their track was skipped.
    pub dropped: usize,
}

/// Files the conversion relies on, recorded so that verification can prove
/// that nothing changed them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ReusedFiles {
    /// ANLZ files (small): full SHA-256.
    pub analysis: BTreeMap<String, String>,
    /// Audio files: size and modification time (hashing gigabytes of audio on
    /// every run is not acceptable; audio is never opened for writing).
    pub audio: BTreeMap<String, (u64, i128)>,
}

pub struct Conversion {
    pub export: Export,
    pub tracks: Vec<TrackReport>,
    pub skipped: Vec<SkippedTrack>,
    pub playlists: Vec<PlaylistReport>,
    pub warnings: Vec<String>,
    pub reused: ReusedFiles,
}

fn mtime_ns(p: &Path) -> i128 {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i128)
        .unwrap_or(0)
}

fn resolve(stick: &Stick, device_path: &str) -> Result<(String, PathBuf), String> {
    let rel = safe_relative(device_path)
        .ok_or_else(|| format!("unsafe or empty path {device_path:?}"))?;
    let p = contained(&stick.root, &rel).map_err(|e| e.to_string())?;
    Ok((rel, p))
}

fn ext_of(path: &str) -> String {
    path.rsplit('.').next().unwrap_or("").to_ascii_lowercase()
}

/// Longest comment carried into the legacy row. Larger rows do not fit a
/// DeviceSQL page.
const MAX_COMMENT: usize = 256;

pub fn build(
    stick: &Stick,
    ol: &OneLibrary,
    opts: &ConvertOptions,
    profile: Option<&HardwareProfile>,
    export_date: &str,
) -> Conversion {
    let mut warnings = ol.warnings.clone();
    let mut skipped = Vec::new();
    let mut reports = Vec::new();
    let mut reused = ReusedFiles::default();
    let mut rows = Vec::new();
    let mut ext_only_cues = 0usize;

    for t in ol.tracks.values() {
        let skip = |reason: String| SkippedTrack {
            content_id: t.content_id,
            title: t.title.clone(),
            reason,
        };
        let (audio_rel, audio) = match resolve(stick, &t.path) {
            Ok(x) => x,
            Err(e) => {
                skipped.push(skip(e));
                continue;
            }
        };
        match std::fs::symlink_metadata(&audio) {
            Ok(m) if m.file_type().is_file() => {
                if t.file_size != 0 && m.len() != t.file_size {
                    warnings.push(format!(
                        "{:?}: file size on the stick ({}) differs from the database ({})",
                        t.title,
                        m.len(),
                        t.file_size
                    ));
                }
                reused
                    .audio
                    .insert(audio_rel.clone(), (m.len(), mtime_ns(&audio)));
            }
            _ => {
                skipped.push(skip(format!("audio file missing: {}", t.path)));
                continue;
            }
        }
        if let Some(p) = profile {
            let ext = ext_of(&t.path);
            if !p.audio_extensions.value.contains(&ext.as_str()) {
                warnings.push(format!(
                    "{:?}: .{ext} files may not play on {}",
                    t.title, p.name
                ));
            }
        }
        let mut report = TrackReport {
            content_id: t.content_id,
            title: t.title.clone(),
            artist: ol.artists.get(&t.artist_id).cloned().unwrap_or_default(),
            path: t.path.clone(),
            bpm_x100: t.bpmx100,
            duration_s: t.length_s,
            ..Default::default()
        };
        let analysis = check_analysis(stick, t, &mut report, &mut reused);
        match analysis {
            Ok(()) => report.analysis_ok = true,
            Err(e) if opts.include_without_analysis => {
                warnings.push(format!("{:?}: {e}; included without analysis (no waveform, grid or stored cues on legacy players)", t.title));
            }
            Err(e) => {
                skipped.push(skip(format!(
                    "{e} (use --include-without-analysis to export it anyway)"
                )));
                continue;
            }
        }
        if report.hot_cues_extended > report.hot_cues_legacy {
            ext_only_cues += 1;
        }
        let mut comment = t.comment.clone();
        if comment.chars().count() > MAX_COMMENT {
            comment = comment.chars().take(MAX_COMMENT).collect();
            warnings.push(format!(
                "{:?}: comment shortened to {MAX_COMMENT} characters for the legacy database",
                t.title
            ));
        }
        if t.file_size > u32::MAX as u64 {
            warnings.push(format!(
                "{:?}: file larger than 4 GiB; size field saturated",
                t.title
            ));
        }
        let artwork_id = artwork_for(stick, ol, t.image_id, &mut warnings);
        rows.push(TrackRow {
            id: t.content_id,
            sample_rate: t.sample_rate,
            composer_id: t.composer_id,
            file_size: t.file_size.min(u32::MAX as u64) as u32,
            artwork_id,
            key_id: t.key_id,
            original_artist_id: t.original_artist_id,
            label_id: t.label_id,
            remixer_id: t.remixer_id,
            bitrate: t.bitrate,
            track_number: t.track_no,
            tempo: t.bpmx100,
            genre_id: t.genre_id,
            album_id: t.album_id,
            artist_id: t.artist_id,
            disc_number: t.disc_no.min(u16::MAX as u32) as u16,
            play_count: t.play_count.min(u16::MAX as u32) as u16,
            year: t.release_year.min(u16::MAX as u32) as u16,
            sample_depth: t.bit_depth.min(u16::MAX as u32) as u16,
            duration_seconds: t.length_s.min(u16::MAX as u32) as u16,
            color_id: t.color_id.min(8) as u8,
            rating: t.rating.min(5) as u8,
            file_type: t.file_type.min(u16::MAX as u32) as u16,
            master_content_id: t.master_content_id,
            date_created: t.date_created.clone(),
            release_date: t.release_date.clone(),
            mix_name: t.subtitle.clone(),
            analyze_path: if report.analysis_ok {
                t.analysis_path.clone()
            } else {
                String::new()
            },
            date_added: t.date_added.clone(),
            comment,
            title: t.title.clone(),
            filename: if t.file_name.is_empty() {
                audio_rel.rsplit('/').next().unwrap_or("").to_string()
            } else {
                t.file_name.clone()
            },
            file_path: t.path.clone(),
        });
        reports.push(report);
    }
    if ext_only_cues > 0 {
        warnings.push(format!(
            "{ext_only_cues} tracks have more hot cues in the extended analysis (.EXT) than in the basic one (.DAT); older players show only the basic set"
        ));
    }

    let included: BTreeSet<u32> = rows.iter().map(|r| r.id).collect();
    let mut playlists = Vec::new();
    let mut preports = Vec::new();
    for p in ol.playlists.values() {
        let ids: Vec<u32> = p
            .entries
            .iter()
            .copied()
            .filter(|c| included.contains(c))
            .collect();
        preports.push(PlaylistReport {
            id: p.id,
            path: playlist_path(ol, p.id),
            is_folder: p.is_folder,
            entries: ids.len(),
            dropped: p.entries.len() - ids.len(),
        });
        playlists.push(ExportPlaylist {
            id: p.id,
            parent: if ol.playlists.contains_key(&p.parent) {
                p.parent
            } else {
                0
            },
            sort_order: p.sequence,
            is_folder: p.is_folder,
            name: p.name.clone(),
            track_ids: ids,
        });
    }

    // Lookup tables: only rows the included tracks reference.
    let used = |f: fn(&TrackRow) -> u32| -> BTreeSet<u32> {
        rows.iter().map(f).filter(|v| *v != 0).collect()
    };
    let artist_ids: BTreeSet<u32> = used(|r| r.artist_id)
        .into_iter()
        .chain(used(|r| r.remixer_id))
        .chain(used(|r| r.original_artist_id))
        .chain(used(|r| r.composer_id))
        .chain(
            used(|r| r.album_id)
                .iter()
                .filter_map(|a| ol.albums.get(a).map(|x| x.0))
                .filter(|x| *x != 0),
        )
        .collect();
    let pick = |m: &BTreeMap<u32, String>, ids: &BTreeSet<u32>| -> Vec<(u32, String)> {
        ids.iter()
            .filter_map(|i| m.get(i).map(|n| (*i, n.clone())))
            .collect()
    };
    let mut fix_missing = |what: &str, ids: &BTreeSet<u32>, have: &dyn Fn(u32) -> bool| {
        let missing = ids.iter().filter(|i| !have(**i)).count();
        if missing > 0 {
            warnings.push(format!("{missing} {what} references point at rows that do not exist in the OneLibrary database"));
        }
    };
    fix_missing("artist", &artist_ids, &|i| ol.artists.contains_key(&i));
    let album_ids = used(|r| r.album_id);
    fix_missing("album", &album_ids, &|i| ol.albums.contains_key(&i));

    let artworks: Vec<(u32, String)> = {
        let ids: BTreeSet<u32> = rows
            .iter()
            .map(|r| r.artwork_id)
            .filter(|v| *v != 0)
            .collect();
        ids.iter()
            .filter_map(|i| legacy_artwork_path(stick, ol, *i).map(|p| (*i, p)))
            .collect()
    };

    let export = Export {
        artists: pick(&ol.artists, &artist_ids),
        albums: album_ids
            .iter()
            .filter_map(|i| ol.albums.get(i).map(|(a, n)| (*i, *a, n.clone())))
            .collect(),
        genres: pick(&ol.genres, &used(|r| r.genre_id)),
        labels: pick(&ol.labels, &used(|r| r.label_id)),
        keys: pick(&ol.keys, &used(|r| r.key_id)),
        tracks: rows,
        playlists,
        artworks,
        device_name: ol.device_name.clone().unwrap_or_default(),
        export_date: export_date.to_string(),
        my_tags: vec![],
        my_tag_tracks: vec![],
        preferences: Preferences::default(),
        history_lists: vec![],
        history_entries: vec![],
    };
    Conversion {
        export,
        tracks: reports,
        skipped,
        playlists: preports,
        warnings,
        reused,
    }
}

fn playlist_path(ol: &OneLibrary, id: u32) -> String {
    let mut parts = Vec::new();
    let mut cur = ol.playlists.get(&id);
    let mut guard = 0;
    while let Some(p) = cur {
        parts.push(p.name.clone());
        guard += 1;
        if guard > 64 || p.parent == 0 {
            break;
        }
        cur = ol.playlists.get(&p.parent);
    }
    parts.reverse();
    parts.join(" / ")
}

fn check_analysis(
    stick: &Stick,
    t: &OlTrack,
    report: &mut TrackReport,
    reused: &mut ReusedFiles,
) -> Result<(), String> {
    if t.analysis_path.is_empty() {
        return Err("no analysis file recorded".into());
    }
    let (rel, dat) = resolve(stick, &t.analysis_path)?;
    let bytes =
        std::fs::read(&dat).map_err(|_| format!("analysis file missing: {}", t.analysis_path))?;
    let parsed = anlz::parse(&bytes).map_err(|e| format!("analysis file unreadable ({e})"))?;
    if let Some(p) = &parsed.path {
        if p != &t.path {
            return Err(format!("analysis file belongs to {p:?}, not {:?}", t.path));
        }
    }
    reused
        .analysis
        .insert(rel.clone(), sha256_file(&dat).map_err(|e| e.to_string())?);
    report.has_beat_grid = parsed.beat_grid.as_ref().is_some_and(|g| g.beats > 0);
    report.has_waveform = !parsed.waveform_tags.is_empty();
    report.hot_cues_legacy = parsed.legacy_cues().filter(|c| c.hot_cue > 0).count();
    report.memory_cues = parsed.legacy_cues().filter(|c| c.hot_cue == 0).count();
    report.loops = parsed
        .legacy_cues()
        .filter(|c| c.loop_end_ms.is_some())
        .count();
    // Extended file next to it.
    let ext_rel = format!("{}.EXT", rel.strip_suffix(".DAT").unwrap_or(&rel));
    if let Ok(p) = contained(&stick.root, &ext_rel) {
        if let Ok(b) = std::fs::read(&p) {
            match anlz::parse(&b) {
                Ok(e) => {
                    report.hot_cues_extended = e.extended_cues().filter(|c| c.hot_cue > 0).count();
                    report.has_waveform |= !e.waveform_tags.is_empty();
                    if let Ok(h) = sha256_file(&p) {
                        reused.analysis.insert(ext_rel, h);
                    }
                }
                Err(e) => return Err(format!("extended analysis unreadable ({e})")),
            }
        }
    }
    if !report.has_beat_grid {
        return Err("analysis file has no beat grid".into());
    }
    Ok(())
}

fn artwork_for(stick: &Stick, ol: &OneLibrary, image_id: u32, warnings: &mut Vec<String>) -> u32 {
    if image_id == 0 {
        return 0;
    }
    if legacy_artwork_path(stick, ol, image_id).is_some() {
        image_id
    } else {
        if ol.images.contains_key(&image_id) {
            warnings.push(format!("artwork {image_id} has no legacy-size image on the stick; left out of the legacy library"));
        }
        0
    }
}

/// Legacy players read the small artwork file (`a<N>.jpg`); OneLibrary refers
/// to the larger one (`b<N>.jpg`). Use the small file when it exists.
fn legacy_artwork_path(stick: &Stick, ol: &OneLibrary, image_id: u32) -> Option<String> {
    let p = ol.images.get(&image_id)?;
    let (dir, file) = p.rsplit_once('/')?;
    let candidates = [
        file.strip_prefix('b').map(|rest| format!("{dir}/a{rest}")),
        Some(p.clone()),
    ];
    for c in candidates.into_iter().flatten() {
        if let Some(rel) = safe_relative(&c) {
            if contained(&stick.root, &rel)
                .map(|x| x.is_file())
                .unwrap_or(false)
            {
                return Some(c);
            }
        }
    }
    None
}

//! Data for the app's library browser and backups screen.

use crate::sync::{dj_app, Session};
use crate::{AppError, Result};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use twolibrary_core::cue::{format_ms, slot_letter, CueKind};
use twolibrary_core::model::{PlaylistKind, Side};
use twolibrary_platform::sqlite::{CopiedFile, DbFileSet};

#[derive(Debug, Clone, Serialize)]
pub struct CueView {
    pub kind: String,
    pub pad: Option<String>,
    pub start: String,
    pub end: Option<String>,
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrackView {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: String,
    pub path: Option<String>,
    pub streaming: bool,
    pub cues: Vec<CueView>,
    /// Also in the other app's library (matched by file).
    pub matched: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlaylistView {
    pub id: String,
    pub name: String,
    pub path: String,
    pub kind: String,
    pub depth: usize,
    pub entries: Vec<String>,
    pub read_only_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LibraryView {
    pub side: Side,
    pub app: String,
    pub app_version: Option<String>,
    pub db_path: String,
    pub write_status: String,
    pub tracks: Vec<TrackView>,
    pub playlists: Vec<PlaylistView>,
    pub warnings: Vec<String>,
}

fn kind_name(k: CueKind) -> &'static str {
    match k {
        CueKind::HotCue => "Hot cue",
        CueKind::HotLoop => "Hot loop",
        CueKind::MemoryCue => "Memory cue",
        CueKind::MemoryLoop => "Saved loop",
    }
}

pub fn browse(sess: &Session, side: Side) -> Result<LibraryView> {
    let snap = sess.read_side(side)?;
    let matched: std::collections::HashSet<String> = sess
        .store
        .track_mappings()?
        .into_iter()
        .filter(|m| m.rekordbox.is_some() && m.djay.is_some())
        .filter_map(|m| {
            if side == Side::Rekordbox {
                m.rekordbox
            } else {
                m.djay
            }
        })
        .collect();
    let titles: HashMap<&str, String> = snap
        .tracks
        .values()
        .map(|t| {
            (
                t.native_id.as_str(),
                format!(
                    "{} — {}",
                    t.artist.as_deref().unwrap_or("?"),
                    t.title.as_deref().unwrap_or("?")
                ),
            )
        })
        .collect();
    let mut tracks: Vec<TrackView> = snap
        .live_tracks()
        .map(|t| {
            let mut cues: Vec<CueView> = snap
                .cues
                .get(&t.native_id)
                .map(|v| {
                    v.iter()
                        .map(|c| CueView {
                            kind: kind_name(c.kind).into(),
                            pad: c.slot.map(|s| slot_letter(s).to_string()),
                            start: format_ms(c.start_us / 1000),
                            end: c.end_us.map(|e| format_ms(e / 1000)),
                            label: c.label.clone(),
                        })
                        .collect()
                })
                .unwrap_or_default();
            cues.sort_by(|a, b| a.pad.cmp(&b.pad).then(a.start.cmp(&b.start)));
            TrackView {
                id: t.native_id.clone(),
                title: t.title.clone().unwrap_or_default(),
                artist: t.artist.clone().unwrap_or_default(),
                album: t.album.clone().unwrap_or_default(),
                duration: t
                    .duration_ms
                    .map(|d| format_ms(d as i64))
                    .unwrap_or_default(),
                path: t.local_path.clone().or(t.location_raw.clone()),
                streaming: t.is_streaming,
                cues,
                matched: matched.contains(&t.native_id),
            }
        })
        .collect();
    tracks.sort_by(|a, b| {
        a.artist
            .to_lowercase()
            .cmp(&b.artist.to_lowercase())
            .then(a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    let mut playlists: Vec<PlaylistView> = snap
        .playlists
        .values()
        .filter(|p| snap.listed(&p.native_id))
        .map(|p| {
            let path = snap.playlist_path(&p.native_id);
            PlaylistView {
                id: p.native_id.clone(),
                name: p.name.clone(),
                depth: path.len().saturating_sub(1),
                path: path.join(" / "),
                kind: match p.kind {
                    PlaylistKind::Folder => "folder",
                    PlaylistKind::Static => "playlist",
                    PlaylistKind::Smart => "smart",
                    PlaylistKind::Other => "other",
                }
                .into(),
                entries: p
                    .entries
                    .iter()
                    .map(|e| {
                        titles
                            .get(e.track_native_id.as_str())
                            .cloned()
                            .unwrap_or_else(|| e.track_native_id.clone())
                    })
                    .collect(),
                read_only_reason: p.read_only_reason.clone(),
            }
        })
        .collect();
    playlists.sort_by_key(|p| p.path.to_lowercase());
    Ok(LibraryView {
        side,
        app: snap.source.app.clone(),
        app_version: snap.source.app_version.clone(),
        db_path: snap.source.db_path.clone(),
        write_status: sess.write_status(&snap),
        tracks,
        playlists,
        warnings: snap.warnings.clone(),
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct BackupEntry {
    pub side: String,
    pub dir: PathBuf,
    pub created_unix: u64,
    pub size_bytes: u64,
    pub files: Vec<String>,
}

pub fn list_backups(sess: &Session) -> Vec<BackupEntry> {
    let mut out = Vec::new();
    for side in [Side::Rekordbox, Side::Djay] {
        let root = sess.paths.backups(side.as_str());
        let Ok(rd) = std::fs::read_dir(&root) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if !p.is_dir() || p.file_name().is_some_and(|n| n == "pre-restore") {
                continue;
            }
            let files: Vec<(String, u64)> = std::fs::read_dir(&p)
                .map(|r| {
                    r.flatten()
                        .filter_map(|f| {
                            f.metadata()
                                .ok()
                                .filter(|m| m.is_file())
                                .map(|m| (f.file_name().to_string_lossy().to_string(), m.len()))
                        })
                        .collect()
                })
                .unwrap_or_default();
            if files.is_empty() {
                continue;
            }
            let created = p
                .file_name()
                .and_then(|n| {
                    n.to_string_lossy()
                        .split('-')
                        .next()
                        .and_then(|s| s.parse::<u64>().ok())
                })
                .or_else(|| {
                    e.metadata()
                        .ok()
                        .and_then(|m| m.modified().ok())
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                })
                .unwrap_or(0);
            out.push(BackupEntry {
                side: side.as_str().into(),
                dir: p.clone(),
                created_unix: created,
                size_bytes: files.iter().map(|f| f.1).sum(),
                files: files.into_iter().map(|f| f.0).collect(),
            });
        }
    }
    out.sort_by_key(|b| std::cmp::Reverse(b.created_unix));
    out
}

/// Restore a backup over the live library. The app must be closed; the
/// current files are saved first under `pre-restore/`.
pub fn restore(sess: &Session, side: Side, dir: &Path) -> Result<PathBuf> {
    let root = sess.paths.backups(side.as_str());
    let dir = dir.canonicalize()?;
    if !dir.starts_with(root.canonicalize()?) {
        return Err(AppError::Blocked("not a TwoLibrary backup folder".into()));
    }
    let db = match side {
        Side::Rekordbox => sess.config.rekordbox_db_or_err()?.to_path_buf(),
        Side::Djay => sess.config.djay_db_or_err()?.to_path_buf(),
    };
    let db_name = db.file_name().unwrap().to_string_lossy().to_string();
    let mut files = Vec::new();
    for e in std::fs::read_dir(&dir)?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with(&db_name) {
            files.push(CopiedFile {
                size: e.metadata()?.len(),
                sha256: twolibrary_platform::fsio::sha256_file(&e.path())?,
                name,
            });
        }
    }
    if !files.iter().any(|f| f.name == db_name) {
        return Err(AppError::Blocked(format!(
            "backup does not contain {db_name}"
        )));
    }
    let set = DbFileSet {
        dir: dir.clone(),
        db_name,
        files,
    };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let safety_dir = root.join("pre-restore").join(stamp.to_string());
    twolibrary_platform::txn::restore_backup(
        dj_app(side),
        sess.probe.as_ref(),
        &db,
        &set,
        &safety_dir,
    )?;
    sess.store.journal(
        "restore",
        &serde_json::json!({"side": side.as_str(), "from": dir, "safety": safety_dir}),
    )?;
    Ok(safety_dir)
}

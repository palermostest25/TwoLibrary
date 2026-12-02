//! Independent read-back of a legacy `export.pdb`.
//!
//! The writer is baken's; the reader here is rekordcrate's, a separate
//! implementation of the same format. A written database is accepted only if
//! rekordcrate reads every track and playlist row back with the values the
//! writer was given, and every reference resolves.

use crate::pdb::Export;
use fallible_iterator::FallibleIterator;
use rekordcrate::pdb::io::Database;
use rekordcrate::pdb::{Artist, DatabaseType, PlaylistEntry, PlaylistTreeNode, Track};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReadTrack {
    pub id: u32,
    pub title: String,
    pub artist_id: u32,
    pub file_path: String,
    pub analyze_path: String,
    pub tempo: u32,
    pub duration: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReadPlaylist {
    pub id: u32,
    pub parent: u32,
    pub sort_order: u32,
    pub is_folder: bool,
    pub name: String,
    /// Track ids ordered by entry index.
    pub entries: Vec<u32>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PdbReadback {
    pub tracks: BTreeMap<u32, ReadTrack>,
    pub playlists: BTreeMap<u32, ReadPlaylist>,
    pub artists: BTreeMap<u32, String>,
}

#[derive(Debug, thiserror::Error)]
pub enum VerifyError {
    #[error("independent parser rejected the database: {0}")]
    Parse(String),
    #[error("{0} mismatches between the written database and the plan")]
    Mismatch(usize, Vec<String>),
}

fn s(x: &impl std::fmt::Display) -> String {
    x.to_string()
}

pub fn read_pdb(bytes: &[u8]) -> Result<PdbReadback, VerifyError> {
    let e = |x: rekordcrate::Error| VerifyError::Parse(x.to_string());
    let mut db = Database::open_non_persistent(Cursor::new(bytes.to_vec()), DatabaseType::Plain)
        .map_err(e)?;
    let mut out = PdbReadback::default();
    db.iter_rows::<Track>()
        .map_err(e)?
        .for_each(|t| {
            out.tracks.insert(
                t.id.0,
                ReadTrack {
                    id: t.id.0,
                    title: s(&t.offsets.title),
                    artist_id: t.artist_id.0,
                    file_path: s(&t.offsets.file_path),
                    analyze_path: s(&t.offsets.analyze_path),
                    tempo: t.tempo,
                    duration: t.duration,
                },
            );
            Ok(())
        })
        .map_err(e)?;
    db.iter_rows::<Artist>()
        .map_err(e)?
        .for_each(|a| {
            out.artists.insert(a.id.0, s(&a.offsets.name));
            Ok(())
        })
        .map_err(e)?;
    let mut nodes = Vec::new();
    db.iter_rows::<PlaylistTreeNode>()
        .map_err(e)?
        .for_each(|n| {
            nodes.push(ReadPlaylist {
                id: n.id.0,
                parent: n.parent_id.0,
                sort_order: n.sort_order,
                is_folder: n.node_is_folder != 0,
                name: s(&n.name),
                entries: vec![],
            });
            Ok(())
        })
        .map_err(e)?;
    let mut entries: BTreeMap<u32, BTreeMap<u32, u32>> = BTreeMap::new();
    let mut dup_index = Vec::new();
    db.iter_rows::<PlaylistEntry>()
        .map_err(e)?
        .for_each(|p| {
            if entries
                .entry(p.playlist_id.0)
                .or_default()
                .insert(p.entry_index, p.track_id.0)
                .is_some()
            {
                dup_index.push(p.playlist_id.0);
            }
            Ok(())
        })
        .map_err(e)?;
    if let Some(pid) = dup_index.first() {
        return Err(VerifyError::Parse(format!(
            "playlist {pid} has two entries with the same index"
        )));
    }
    for mut n in nodes {
        n.entries = entries
            .remove(&n.id)
            .map(|m| m.into_values().collect())
            .unwrap_or_default();
        out.playlists.insert(n.id, n);
    }
    if !entries.is_empty() {
        return Err(VerifyError::Parse(format!(
            "{} playlist entry groups refer to no playlist",
            entries.len()
        )));
    }
    Ok(out)
}

/// Compare a read-back database with the model that was written.
pub fn compare(model: &Export, rb: &PdbReadback) -> Vec<String> {
    let mut issues = Vec::new();
    if model.tracks.len() != rb.tracks.len() {
        issues.push(format!(
            "track count: wrote {}, read {}",
            model.tracks.len(),
            rb.tracks.len()
        ));
    }
    for t in &model.tracks {
        match rb.tracks.get(&t.id) {
            None => issues.push(format!("track {} missing", t.id)),
            Some(r) => {
                if r.title != t.title {
                    issues.push(format!(
                        "track {} title {:?} != {:?}",
                        t.id, r.title, t.title
                    ));
                }
                if r.file_path != t.file_path {
                    issues.push(format!(
                        "track {} path {:?} != {:?}",
                        t.id, r.file_path, t.file_path
                    ));
                }
                if r.analyze_path != t.analyze_path {
                    issues.push(format!("track {} analysis path differs", t.id));
                }
                if r.tempo != t.tempo || r.duration != t.duration_seconds {
                    issues.push(format!("track {} tempo/duration differ", t.id));
                }
                if r.artist_id != 0 && !rb.artists.contains_key(&r.artist_id) {
                    issues.push(format!(
                        "track {} refers to missing artist {}",
                        t.id, r.artist_id
                    ));
                }
            }
        }
    }
    let ids: BTreeSet<u32> = rb.playlists.keys().copied().collect();
    if model.playlists.len() != rb.playlists.len() {
        issues.push(format!(
            "playlist count: wrote {}, read {}",
            model.playlists.len(),
            rb.playlists.len()
        ));
    }
    for p in &model.playlists {
        match rb.playlists.get(&p.id) {
            None => issues.push(format!("playlist {} missing", p.id)),
            Some(r) => {
                if r.name != p.name || r.parent != p.parent || r.is_folder != p.is_folder {
                    issues.push(format!("playlist {} header differs", p.id));
                }
                if r.entries != p.track_ids {
                    issues.push(format!(
                        "playlist {:?} entries differ ({} vs {})",
                        p.name,
                        r.entries.len(),
                        p.track_ids.len()
                    ));
                }
                if r.parent != 0 && !ids.contains(&r.parent) {
                    issues.push(format!(
                        "playlist {} has a missing parent {}",
                        p.id, r.parent
                    ));
                }
                for tid in &r.entries {
                    if !rb.tracks.contains_key(tid) {
                        issues.push(format!("playlist {} refers to missing track {tid}", p.id));
                    }
                }
            }
        }
    }
    issues
}

pub fn verify(model: &Export, bytes: &[u8]) -> Result<PdbReadback, VerifyError> {
    let rb = read_pdb(bytes)?;
    let issues = compare(model, &rb);
    if issues.is_empty() {
        Ok(rb)
    } else {
        Err(VerifyError::Mismatch(issues.len(), issues))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdb::rows::TrackRow;
    use crate::pdb::{write, ExportPlaylist};

    pub fn model(n: u32) -> Export {
        let mut e = Export {
            device_name: "TEST".into(),
            export_date: "2026-12-02".into(),
            ..Default::default()
        };
        e.artists.push((1, "Tone Generator".into()));
        for i in 1..=n {
            e.tracks.push(TrackRow {
                id: i,
                artist_id: 1,
                title: format!("Tone {i} — ünïcødé"),
                file_path: format!("/Contents/Tone Generator/Tone {i}.mp3"),
                filename: format!("Tone {i}.mp3"),
                analyze_path: format!("/PIONEER/USBANLZ/P000/{i:08X}/ANLZ0000.DAT"),
                tempo: 12000 + i,
                duration_seconds: 60,
                file_type: 1,
                sample_rate: 44100,
                bitrate: 320,
                ..Default::default()
            });
        }
        e.playlists.push(ExportPlaylist {
            id: 1,
            parent: 0,
            sort_order: 0,
            is_folder: true,
            name: "Sets".into(),
            track_ids: vec![],
        });
        e.playlists.push(ExportPlaylist {
            id: 2,
            parent: 1,
            sort_order: 0,
            is_folder: false,
            name: "Friday".into(),
            track_ids: (1..=n)
                .chain(if n > 0 { vec![1, 1] } else { vec![] })
                .collect(),
        });
        e
    }

    #[test]
    fn written_pdb_reads_back_identically() {
        for n in [0, 1, 5, 300] {
            let m = model(n);
            let bytes = write(&m).unwrap();
            assert_eq!(bytes.len() % 4096, 0);
            let rb = verify(&m, &bytes).unwrap_or_else(|e| panic!("n={n}: {e:?}"));
            assert_eq!(
                rb.playlists[&2].entries.len(),
                if n > 0 { n as usize + 2 } else { 0 },
                "duplicates survive"
            );
        }
    }

    #[test]
    fn mismatch_is_detected() {
        let m = model(3);
        let bytes = write(&m).unwrap();
        let mut other = m.clone();
        other.playlists[1].track_ids.reverse();
        other.tracks[0].title = "changed".into();
        match verify(&other, &bytes) {
            Err(VerifyError::Mismatch(n, _)) => assert!(n >= 2),
            r => panic!("{r:?}"),
        }
    }
}

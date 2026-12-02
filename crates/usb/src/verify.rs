//! Verification of a converted stick, independent of the plan that wrote it.

use crate::stick::{file_state, read_manifest, Stick};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;
use twolibrary_core::paths::safe_relative;
use twolibrary_platform::fsio::contained;
use twolibrary_platform::sqlite::Passphrase;

#[derive(Debug, Clone, Serialize, Default)]
pub struct StickVerification {
    pub has_onelibrary: bool,
    pub has_legacy: bool,
    pub legacy_tracks: usize,
    pub legacy_playlists: usize,
    pub onelibrary_tracks: Option<usize>,
    pub onelibrary_playlists: Option<usize>,
    pub manifest_matches: Option<bool>,
    pub manifest_source_matches: Option<bool>,
    /// Problems that make the stick unfit for use.
    pub errors: Vec<String>,
    /// Things to know.
    pub notes: Vec<String>,
}

impl StickVerification {
    pub fn ok(&self) -> bool {
        self.errors.is_empty()
    }
}

/// Read the legacy library with the independent parser, check every path it
/// references, and cross-check it against the OneLibrary database when a
/// passphrase is available.
pub fn verify_stick(root: &Path, key: Option<&Passphrase>) -> StickVerification {
    let mut v = StickVerification::default();
    let Some(stick) = Stick::detect(root) else {
        v.errors.push("no PIONEER library folder".into());
        return v;
    };
    if stick.journal().exists() {
        v.errors.push(
            "an interrupted TwoLibrary write is pending; run `twolibrary usb recover`".into(),
        );
    }
    v.has_onelibrary = stick.onelibrary_db().is_file();
    let pdb = match std::fs::read(stick.export_pdb()) {
        Ok(b) => {
            v.has_legacy = true;
            b
        }
        Err(_) => {
            v.notes.push("no legacy export.pdb on this stick".into());
            Vec::new()
        }
    };
    let mut legacy_paths: BTreeMap<u32, String> = BTreeMap::new();
    if v.has_legacy {
        match twolibrary_usb_device::verify::read_pdb(&pdb) {
            Ok(rb) => {
                v.legacy_tracks = rb.tracks.len();
                v.legacy_playlists = rb.playlists.len();
                for t in rb.tracks.values() {
                    legacy_paths.insert(t.id, t.file_path.clone());
                    for (what, p) in [("audio", &t.file_path), ("analysis", &t.analyze_path)] {
                        if p.is_empty() {
                            if what == "analysis" {
                                v.notes.push(format!(
                                    "track {:?} has no analysis on legacy players",
                                    t.title
                                ));
                            }
                            continue;
                        }
                        let ok = safe_relative(p)
                            .and_then(|r| contained(&stick.root, &r).ok())
                            .is_some_and(|f| f.is_file());
                        if !ok {
                            v.errors
                                .push(format!("track {:?}: {what} file {p:?} is missing", t.title));
                        }
                    }
                }
                for p in rb.playlists.values() {
                    if p.parent != 0 && !rb.playlists.contains_key(&p.parent) {
                        v.errors
                            .push(format!("playlist {:?} has a missing parent", p.name));
                    }
                    if p.entries.iter().any(|t| !rb.tracks.contains_key(t)) {
                        v.errors
                            .push(format!("playlist {:?} refers to missing tracks", p.name));
                    }
                }
            }
            Err(e) => v.errors.push(format!("export.pdb: {e}")),
        }
    }
    if let Some(m) = read_manifest(&stick) {
        let pdb_ok = file_state(&stick.export_pdb()).ok().flatten().as_ref() == Some(&m.export_pdb);
        let ext_ok = m.export_ext_pdb.is_none()
            || file_state(&stick.export_ext_pdb()).ok().flatten() == m.export_ext_pdb;
        v.manifest_matches = Some(pdb_ok && ext_ok);
        if !(pdb_ok && ext_ok) {
            v.notes.push("the legacy library changed since TwoLibrary wrote it (a player may have recorded history)".into());
        }
        if let Some(k) = key {
            if let Ok(ol) = twolibrary_usb_onelibrary::read(root, k) {
                v.manifest_source_matches = Some(ol.logical_digest() == m.source_logical_digest);
                if ol.logical_digest() != m.source_logical_digest {
                    v.notes.push(
                        "the OneLibrary database changed since the conversion; convert again"
                            .into(),
                    );
                }
            }
        }
    }
    if let (Some(k), true) = (key, v.has_onelibrary) {
        match twolibrary_usb_onelibrary::read(root, k) {
            Ok(ol) => {
                v.onelibrary_tracks = Some(ol.tracks.len());
                v.onelibrary_playlists = Some(ol.playlists.len());
                for (id, p) in &legacy_paths {
                    if let Some(t) = ol.tracks.get(id) {
                        if &t.path != p {
                            v.errors.push(format!(
                                "track {id}: legacy path {p:?} differs from OneLibrary {:?}",
                                t.path
                            ));
                        }
                    }
                }
            }
            Err(e) => v.errors.push(format!("OneLibrary database: {e}")),
        }
    } else if v.has_onelibrary {
        v.notes
            .push("OneLibrary database present; supply the passphrase to cross-check it".into());
    }
    v
}

//! Planning a OneLibrary -> legacy conversion. Planning reads the stick and
//! writes nothing.

use crate::convert::{
    build, ConvertOptions, PlaylistReport, ReusedFiles, SkippedTrack, TrackReport,
};
use crate::stick::{file_state, read_manifest, FileState, Manifest, Stick};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use twolibrary_platform::sqlite::{CopiedFile, Passphrase};
use twolibrary_usb_device::pdb::{read as pdbread, write_ext, Export};
use twolibrary_usb_device::profiles;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ExistingPolicy {
    /// Refuse to touch a legacy library TwoLibrary did not write.
    #[default]
    Ask,
    /// Leave the existing legacy library as it is (the plan becomes a no-op).
    Keep,
    /// Back it up and replace it.
    Replace,
    /// Back it up, replace it, and carry over its playlists whose tracks all
    /// exist in the new library (matched by path) when no playlist of the same
    /// path exists.
    Merge,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PlanOptions {
    pub convert: ConvertOptions,
    pub existing: ExistingPolicy,
    /// Hardware profile id, e.g. `xdj-rr`.
    pub profile: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExistingKind {
    Absent,
    /// Written by TwoLibrary and unchanged since.
    Ours,
    /// Written by TwoLibrary, then changed by something else (rekordbox, a
    /// player writing history, another tool).
    OursModified,
    /// Written by something else.
    Foreign,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExistingState {
    pub kind: ExistingKind,
    pub export_pdb: Option<FileState>,
    pub export_ext_pdb: Option<FileState>,
    pub manifest: Option<Manifest>,
    pub playlists: Option<usize>,
    pub tracks: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanAction {
    /// Nothing to do: output is current.
    UpToDate,
    /// Existing legacy library kept by request.
    KeepExisting,
    /// A decision about the existing legacy library is needed.
    NeedsDecision,
    Write,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsbPlan {
    pub plan_id: String,
    pub mode: String,
    pub created_at: String,
    pub stick_root: PathBuf,
    pub pioneer_dir: String,
    pub volume_identity: String,
    pub filesystem: Option<String>,
    pub available_bytes: Option<u64>,
    pub profile: Option<String>,
    pub options: PlanOptions,
    pub source_files: Vec<CopiedFile>,
    pub source_file_digest: String,
    pub source_logical_digest: String,
    pub source_tracks: usize,
    pub source_playlists: usize,
    pub existing: ExistingState,
    pub action: PlanAction,
    pub output_export_pdb: FileState,
    /// `None` when an existing `exportExt.pdb` is left alone.
    pub output_export_ext_pdb: Option<FileState>,
    pub bytes_to_write: u64,
    /// Audio is reused in place.
    pub bytes_to_copy: u64,
    pub tracks: Vec<TrackReport>,
    pub skipped: Vec<SkippedTrack>,
    pub playlists: Vec<PlaylistReport>,
    pub history_plays_carried: usize,
    pub merged_playlists: Vec<String>,
    pub reused: ReusedFiles,
    pub warnings: Vec<String>,
}

impl UsbPlan {
    pub fn summary(&self) -> String {
        format!(
            "{} tracks ({} skipped), {} playlists; write {} bytes, copy {} bytes; action: {:?}",
            self.tracks.len(),
            self.skipped.len(),
            self.playlists.len(),
            self.bytes_to_write,
            self.bytes_to_copy,
            self.action
        )
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PlanError {
    #[error("no Pioneer library folder on {0}")]
    NoLibrary(PathBuf),
    #[error("an unfinished TwoLibrary write was found on this stick; run recovery first")]
    JournalPresent,
    #[error(transparent)]
    Read(#[from] twolibrary_usb_onelibrary::ReadError),
    #[error("the legacy database cannot hold a row: {0}")]
    RowTooLarge(String),
    #[error("unknown hardware profile {0}")]
    Profile(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

fn today() -> String {
    let now = time::OffsetDateTime::now_utc();
    format!(
        "{:04}-{:02}-{:02}",
        now.year(),
        now.month() as u8,
        now.day()
    )
}

pub(crate) fn state_of(bytes: &[u8]) -> FileState {
    FileState {
        size: bytes.len() as u64,
        sha256: hex::encode(Sha256::digest(bytes)),
    }
}

/// The generated files for a plan. Generation is deterministic for given
/// inputs and date, so `apply` regenerates and compares against the plan.
pub struct Generated {
    pub export: Export,
    pub pdb: Vec<u8>,
    pub ext: Option<Vec<u8>>,
}

pub(crate) struct Prepared {
    pub plan: UsbPlan,
    pub generated: Generated,
}

pub fn plan_onelibrary_to_legacy(
    root: &Path,
    key: &Passphrase,
    opts: &PlanOptions,
) -> Result<UsbPlan, PlanError> {
    Ok(prepare(root, key, opts, None)?.plan)
}

pub(crate) fn prepare(
    root: &Path,
    key: &Passphrase,
    opts: &PlanOptions,
    date: Option<&str>,
) -> Result<Prepared, PlanError> {
    let stick = Stick::detect(root).ok_or_else(|| PlanError::NoLibrary(root.to_path_buf()))?;
    if stick.journal().exists() {
        return Err(PlanError::JournalPresent);
    }
    let profile = match &opts.profile {
        Some(id) => Some(profiles::by_id(id).ok_or_else(|| PlanError::Profile(id.clone()))?),
        None => None,
    };
    let ol = twolibrary_usb_onelibrary::read(root, key)?;
    let vol = twolibrary_platform::volume::probe(root)?;
    let mut warnings = Vec::new();
    if !vol.is_fat32() {
        warnings.push(format!(
            "volume filesystem is {}; older players such as the XDJ-RR need FAT32 (TwoLibrary never formats disks)",
            vol.filesystem.as_deref().unwrap_or("unknown")
        ));
    }

    // Existing legacy library.
    let pdb_state = file_state(&stick.export_pdb())?;
    let ext_state = file_state(&stick.export_ext_pdb())?;
    let manifest = read_manifest(&stick);
    let kind = match (&pdb_state, &manifest) {
        (None, _) => ExistingKind::Absent,
        (Some(s), Some(m))
            if *s == m.export_pdb
                && (m.export_ext_pdb.is_none() || ext_state == m.export_ext_pdb) =>
        {
            ExistingKind::Ours
        }
        (Some(_), Some(_)) => ExistingKind::OursModified,
        (Some(_), None) => ExistingKind::Foreign,
    };
    let old_pdb = if pdb_state.is_some() {
        Some(std::fs::read(stick.export_pdb())?)
    } else {
        None
    };
    let (old_tracks, old_playlists) = match old_pdb
        .as_deref()
        .map(twolibrary_usb_device::verify::read_pdb)
    {
        Some(Ok(rb)) => (Some(rb.tracks.len()), Some(rb.playlists.len())),
        Some(Err(e)) => {
            warnings.push(format!(
                "existing export.pdb is not readable ({e}); it can only be replaced"
            ));
            (None, None)
        }
        None => (None, None),
    };
    let existing = ExistingState {
        kind,
        export_pdb: pdb_state.clone(),
        export_ext_pdb: ext_state.clone(),
        manifest: manifest.clone(),
        playlists: old_playlists,
        tracks: old_tracks,
    };

    // Keep the previous export date when nothing changed, so that an
    // unchanged source regenerates byte-identical output (a no-op).
    let date = date.map(String::from).unwrap_or_else(|| {
        manifest
            .as_ref()
            .filter(|m| {
                kind == ExistingKind::Ours && m.source_logical_digest == ol.logical_digest()
            })
            .map(|m| m.created_at.chars().take(10).collect())
            .unwrap_or_else(today)
    });
    let conv = build(&stick, &ol, &opts.convert, profile.as_ref(), &date);
    warnings.extend(conv.warnings.iter().cloned());
    let mut export = conv.export;

    // Carry player history and preferences from the existing legacy library.
    let mut carried = 0;
    let mut merged = Vec::new();
    if let Some(old) = &old_pdb {
        if let Some((prefs, unreadable)) = pdbread::preferences(old) {
            export.preferences = prefs;
            if !unreadable.is_empty() {
                warnings.push(format!(
                    "player settings kept at defaults: {}",
                    unreadable.join(", ")
                ));
            }
        }
        if let Some(h) = pdbread::PlayerHistory::read(old) {
            let dropped = h.carry_into(&mut export);
            carried = h.entries - dropped.min(h.entries);
            if dropped > 0 {
                warnings.push(format!("{dropped} recorded plays refer to tracks no longer on the stick and are not carried over"));
            }
        }
        if opts.existing == ExistingPolicy::Merge
            && matches!(kind, ExistingKind::Foreign | ExistingKind::OursModified)
        {
            merged = merge_playlists(old, &mut export, &mut warnings);
        }
    }

    let pdb = twolibrary_usb_device::pdb::write(&export)
        .map_err(|e| PlanError::RowTooLarge(e.to_string()))?;
    // exportExt.pdb: write when absent or ours; leave a foreign one alone
    // unless replacing.
    let write_ext_file = match kind {
        ExistingKind::Absent | ExistingKind::Ours => {
            ext_state.is_none()
                || manifest
                    .as_ref()
                    .is_some_and(|m| m.export_ext_pdb.is_some())
        }
        _ => {
            matches!(
                opts.existing,
                ExistingPolicy::Replace | ExistingPolicy::Merge
            ) || ext_state.is_none()
        }
    };
    let ext = if write_ext_file {
        Some(write_ext(&export).map_err(|e| PlanError::RowTooLarge(e.to_string()))?)
    } else {
        None
    };

    let out_pdb = state_of(&pdb);
    let out_ext = ext.as_deref().map(state_of);
    let up_to_date = kind == ExistingKind::Ours
        && manifest
            .as_ref()
            .is_some_and(|m| m.source_logical_digest == ol.logical_digest())
        && pdb_state.as_ref() == Some(&out_pdb)
        && (out_ext.is_none() || ext_state == out_ext);
    let action = if up_to_date {
        PlanAction::UpToDate
    } else {
        match kind {
            ExistingKind::Absent | ExistingKind::Ours => PlanAction::Write,
            ExistingKind::Foreign | ExistingKind::OursModified => match opts.existing {
                ExistingPolicy::Ask => PlanAction::NeedsDecision,
                ExistingPolicy::Keep => PlanAction::KeepExisting,
                ExistingPolicy::Replace | ExistingPolicy::Merge => PlanAction::Write,
            },
        }
    };
    if action == PlanAction::NeedsDecision {
        warnings.push(match kind {
            ExistingKind::OursModified => "export.pdb changed since TwoLibrary wrote it (rekordbox, a player or another tool). Choose keep, replace or merge.".into(),
            _ => format!(
                "the stick already has a legacy library ({} playlists, {} tracks) that TwoLibrary did not write. Choose keep, replace or merge; a backup is made before any replacement.",
                old_playlists.map(|n| n.to_string()).unwrap_or("?".into()),
                old_tracks.map(|n| n.to_string()).unwrap_or("?".into())
            ),
        });
    }
    let bytes_to_write = if action == PlanAction::Write {
        out_pdb.size + out_ext.as_ref().map(|e| e.size).unwrap_or(0)
    } else {
        0
    };
    if action == PlanAction::Write {
        if let Some(avail) = vol.available_bytes {
            // staging + backup of the old files + manifest
            let need = bytes_to_write * 2
                + pdb_state.as_ref().map(|s| s.size).unwrap_or(0)
                + ext_state.as_ref().map(|s| s.size).unwrap_or(0)
                + 64 * 1024;
            if avail < need {
                warnings.push(format!(
                    "only {avail} bytes free; {need} needed for staging and backups"
                ));
            }
        }
    }

    let mut plan = UsbPlan {
        plan_id: String::new(),
        mode: "onelibrary-to-legacy".into(),
        created_at: date.clone(),
        stick_root: root.to_path_buf(),
        pioneer_dir: stick.pioneer.clone(),
        volume_identity: vol.identity.clone(),
        filesystem: vol.filesystem.clone(),
        available_bytes: vol.available_bytes,
        profile: opts.profile.clone(),
        options: opts.clone(),
        source_file_digest: ol.file_digest(),
        source_logical_digest: ol.logical_digest(),
        source_files: ol.files.clone(),
        source_tracks: ol.tracks.len(),
        source_playlists: ol.playlists.len(),
        existing,
        action,
        output_export_pdb: out_pdb,
        output_export_ext_pdb: out_ext,
        bytes_to_write,
        bytes_to_copy: 0,
        tracks: conv.tracks,
        skipped: conv.skipped,
        playlists: conv.playlists,
        history_plays_carried: carried,
        merged_playlists: merged,
        reused: conv.reused,
        warnings,
    };
    let mut h = Sha256::new();
    h.update(
        serde_json::to_vec(&(
            &plan.source_file_digest,
            &plan.output_export_pdb,
            &plan.output_export_ext_pdb,
            &plan.existing,
            &plan.action,
            &plan.volume_identity,
            &plan.created_at,
        ))
        .unwrap(),
    );
    plan.plan_id = hex::encode(h.finalize())[..16].to_string();
    Ok(Prepared {
        plan,
        generated: Generated { export, pdb, ext },
    })
}

/// Carry playlists of an existing legacy library into the new model when all
/// their tracks exist there (by path) and no playlist of the same name exists
/// at the top level. Returns the names carried.
fn merge_playlists(old: &[u8], export: &mut Export, warnings: &mut Vec<String>) -> Vec<String> {
    let Ok(rb) = twolibrary_usb_device::verify::read_pdb(old) else {
        return vec![];
    };
    let by_path: std::collections::HashMap<&str, u32> = export
        .tracks
        .iter()
        .map(|t| (t.file_path.as_str(), t.id))
        .collect();
    let existing_names: std::collections::HashSet<String> = export
        .playlists
        .iter()
        .filter(|p| p.parent == 0)
        .map(|p| p.name.clone())
        .collect();
    let mut next_id = export.playlists.iter().map(|p| p.id).max().unwrap_or(0) + 1;
    let mut next_sort = export
        .playlists
        .iter()
        .filter(|p| p.parent == 0)
        .map(|p| p.sort_order)
        .max()
        .unwrap_or(0)
        + 1;
    let mut carried = Vec::new();
    for p in rb.playlists.values().filter(|p| !p.is_folder) {
        if existing_names.contains(&p.name) {
            continue;
        }
        let ids: Option<Vec<u32>> = p
            .entries
            .iter()
            .map(|t| {
                rb.tracks
                    .get(t)
                    .and_then(|tr| by_path.get(tr.file_path.as_str()).copied())
            })
            .collect();
        match ids {
            Some(ids) => {
                export
                    .playlists
                    .push(twolibrary_usb_device::pdb::ExportPlaylist {
                        id: next_id,
                        parent: 0,
                        sort_order: next_sort,
                        is_folder: false,
                        name: p.name.clone(),
                        track_ids: ids,
                    });
                next_id += 1;
                next_sort += 1;
                carried.push(p.name.clone());
            }
            None => warnings.push(format!(
                "existing playlist {:?} refers to tracks not in the new library; not carried over",
                p.name
            )),
        }
    }
    carried
}

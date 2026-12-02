//! Applying a USB plan.
//!
//! FAT32 has no multi-file transactions, so TwoLibrary does not claim
//! crash-atomicity for the stick. Instead:
//!
//! 1. every precondition from the plan is re-checked (same volume, same
//!    source database bytes, same existing legacy files);
//! 2. the output is regenerated and must hash to what the plan promised;
//! 3. it is staged on the stick, fsynced and read back with an independent
//!    parser;
//! 4. the files being replaced are copied to a backup folder on the stick;
//! 5. an fsynced journal records pre- and post-state hashes;
//! 6. staged files are renamed into place (the old file stays usable until
//!    then) and the directory is fsynced;
//! 7. the result is verified from disk, the manifest is written, the source
//!    is re-read and compared, and the journal is removed.
//!
//! After a crash or removal, [`recover`] classifies the stick by its actual
//! contents: post-state = finish, pre-state = roll back, anything else =
//! uncertain, which blocks further writes until the user restores a backup.

use crate::plan::{prepare, state_of, PlanAction, UsbPlan};
use crate::stick::{file_state, FileState, Manifest, Stick};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use twolibrary_platform::fsio::{atomic_write, copy_synced, fsync_dir};
use twolibrary_platform::sqlite::Passphrase;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Intent,
    Committed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Journal {
    pub plan_id: String,
    pub stage: Stage,
    pub pre_pdb: Option<FileState>,
    pub pre_ext: Option<FileState>,
    pub post_pdb: FileState,
    /// `None` when exportExt.pdb is not part of this write.
    pub post_ext: Option<FileState>,
    pub backup_dir: Option<String>,
    pub manifest: Manifest,
}

/// Points where a test can make `apply` stop, as if the stick were pulled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaultPoint {
    AfterStaging,
    AfterJournal,
    AfterFirstRename,
    AfterRenames,
}

#[derive(Debug, thiserror::Error)]
pub enum ApplyError {
    #[error("plan action is {0:?}; nothing to apply")]
    NotApplicable(PlanAction),
    #[error("precondition changed since planning: {0}. Plan again.")]
    Stale(String),
    #[error("regenerated output differs from the plan; refusing to write")]
    NonDeterministic,
    #[error("independent verification failed before activation: {0}")]
    StagedInvalid(String),
    #[error("verification after writing failed: {0}. The previous files are in {1}")]
    PostVerify(String, String),
    #[error("not enough free space: {need} bytes needed, {avail} available")]
    Space { need: u64, avail: u64 },
    #[error("simulated interruption at {0:?}")]
    Injected(FaultPoint),
    #[error(transparent)]
    Plan(#[from] crate::plan::PlanError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplyReport {
    pub plan_id: String,
    pub wrote: Vec<String>,
    pub backup_dir: Option<String>,
    pub verified_tracks: usize,
    pub verified_playlists: usize,
}

fn check(cond: bool, what: &str) -> Result<(), ApplyError> {
    if cond {
        Ok(())
    } else {
        Err(ApplyError::Stale(what.into()))
    }
}

pub fn apply(
    plan: &UsbPlan,
    key: &Passphrase,
    fault: Option<FaultPoint>,
) -> Result<ApplyReport, ApplyError> {
    if plan.action != PlanAction::Write {
        return Err(ApplyError::NotApplicable(plan.action));
    }
    let root = &plan.stick_root;
    let vol = twolibrary_platform::volume::probe(root)?;
    check(
        vol.identity == plan.volume_identity,
        "a different volume is mounted at this path",
    )?;
    let stick = Stick::detect(root)
        .ok_or_else(|| ApplyError::Stale("library folder disappeared".into()))?;
    check(stick.pioneer == plan.pioneer_dir, "library folder changed")?;
    check(
        file_state(&stick.export_pdb())? == plan.existing.export_pdb,
        "export.pdb changed",
    )?;
    check(
        file_state(&stick.export_ext_pdb())? == plan.existing.export_ext_pdb,
        "exportExt.pdb changed",
    )?;

    // Regenerate from a fresh read of the source; must match the plan exactly.
    let prepared = prepare(root, key, &plan.options, Some(&plan.created_at))?;
    check(
        prepared.plan.source_file_digest == plan.source_file_digest,
        "the OneLibrary database changed (is an export still running?)",
    )?;
    if prepared.plan.output_export_pdb != plan.output_export_pdb
        || prepared.plan.output_export_ext_pdb != plan.output_export_ext_pdb
    {
        return Err(ApplyError::NonDeterministic);
    }
    let gen = prepared.generated;

    let need = plan.bytes_to_write * 2
        + plan
            .existing
            .export_pdb
            .as_ref()
            .map(|s| s.size)
            .unwrap_or(0)
        + plan
            .existing
            .export_ext_pdb
            .as_ref()
            .map(|s| s.size)
            .unwrap_or(0);
    let avail = twolibrary_platform::fsio::available_space(root)?;
    if avail < need {
        return Err(ApplyError::Space { need, avail });
    }

    // 3. Stage and verify independently.
    let staging = stick.staging();
    if staging.exists() {
        std::fs::remove_dir_all(&staging)?;
    }
    std::fs::create_dir_all(&staging)?;
    let staged_pdb = staging.join("export.pdb");
    write_synced(&staged_pdb, &gen.pdb)?;
    let staged_ext = staging.join("exportExt.pdb");
    if let Some(ext) = &gen.ext {
        write_synced(&staged_ext, ext)?;
    }
    fsync_dir(&staging)?;
    let reread = std::fs::read(&staged_pdb)?;
    if state_of(&reread) != plan.output_export_pdb {
        return Err(ApplyError::StagedInvalid(
            "staged export.pdb does not read back byte-identical".into(),
        ));
    }
    twolibrary_usb_device::verify::verify(&gen.export, &reread)
        .map_err(|e| ApplyError::StagedInvalid(e.to_string()))?;
    if fault == Some(FaultPoint::AfterStaging) {
        return Err(ApplyError::Injected(FaultPoint::AfterStaging));
    }

    // 4. Backups of what is replaced.
    let mut backup_dir = None;
    let replacing_ext = gen.ext.is_some() && plan.existing.export_ext_pdb.is_some();
    if plan.existing.export_pdb.is_some() || replacing_ext {
        let dir = stick
            .backups()
            .join(format!("{}-{}", plan.created_at, plan.plan_id));
        if dir.exists() {
            std::fs::remove_dir_all(&dir)?;
        }
        std::fs::create_dir_all(&dir)?;
        if plan.existing.export_pdb.is_some() {
            copy_synced(&stick.export_pdb(), &dir.join("export.pdb"))?;
            check(
                file_state(&dir.join("export.pdb"))? == plan.existing.export_pdb,
                "backup of export.pdb does not match",
            )?;
        }
        if replacing_ext {
            copy_synced(&stick.export_ext_pdb(), &dir.join("exportExt.pdb"))?;
        }
        if let Some(m) = &plan.existing.manifest {
            atomic_write(
                &dir.join(crate::stick::MANIFEST),
                &serde_json::to_vec_pretty(m).unwrap(),
            )?;
        }
        fsync_dir(&dir)?;
        backup_dir = Some(
            dir.strip_prefix(root)
                .unwrap_or(&dir)
                .to_string_lossy()
                .replace('\\', "/"),
        );
    }

    // 5. Journal.
    let manifest = Manifest {
        generator: crate::GENERATOR.into(),
        plan_id: plan.plan_id.clone(),
        created_at: plan.created_at.clone(),
        source_file_digest: plan.source_file_digest.clone(),
        source_logical_digest: plan.source_logical_digest.clone(),
        export_pdb: plan.output_export_pdb.clone(),
        export_ext_pdb: plan.output_export_ext_pdb.clone(),
        tracks: gen.export.tracks.len(),
        playlists: gen.export.playlists.len(),
    };
    let journal = Journal {
        plan_id: plan.plan_id.clone(),
        stage: Stage::Intent,
        pre_pdb: plan.existing.export_pdb.clone(),
        pre_ext: plan.existing.export_ext_pdb.clone(),
        post_pdb: plan.output_export_pdb.clone(),
        post_ext: plan.output_export_ext_pdb.clone(),
        backup_dir: backup_dir.clone(),
        manifest: manifest.clone(),
    };
    atomic_write(
        &stick.journal(),
        &serde_json::to_vec_pretty(&journal).unwrap(),
    )?;
    if fault == Some(FaultPoint::AfterJournal) {
        return Err(ApplyError::Injected(FaultPoint::AfterJournal));
    }

    // 6. Activate. The old manifest no longer describes the files.
    let _ = std::fs::remove_file(stick.manifest());
    let mut wrote = vec![];
    rename_into_place(&staged_pdb, &stick.export_pdb())?;
    wrote.push("export.pdb".to_string());
    if fault == Some(FaultPoint::AfterFirstRename) {
        return Err(ApplyError::Injected(FaultPoint::AfterFirstRename));
    }
    if gen.ext.is_some() {
        rename_into_place(&staged_ext, &stick.export_ext_pdb())?;
        wrote.push("exportExt.pdb".to_string());
    }
    fsync_dir(&stick.rekordbox_dir())?;
    let mut j = journal;
    j.stage = Stage::Committed;
    atomic_write(&stick.journal(), &serde_json::to_vec_pretty(&j).unwrap())?;
    if fault == Some(FaultPoint::AfterRenames) {
        return Err(ApplyError::Injected(FaultPoint::AfterRenames));
    }

    // 7. Verify from disk, then finish.
    let on_disk = std::fs::read(stick.export_pdb())?;
    let bd = backup_dir
        .clone()
        .unwrap_or_else(|| "(no previous files)".into());
    if state_of(&on_disk) != plan.output_export_pdb {
        return Err(ApplyError::PostVerify(
            "export.pdb on the stick differs from what was written".into(),
            bd,
        ));
    }
    let rb = twolibrary_usb_device::verify::verify(&gen.export, &on_disk)
        .map_err(|e| ApplyError::PostVerify(e.to_string(), bd.clone()))?;
    let after = twolibrary_usb_onelibrary::read(root, key)
        .map_err(|e| ApplyError::PostVerify(e.to_string(), bd.clone()))?;
    if after.logical_digest() != plan.source_logical_digest
        || after.file_digest() != plan.source_file_digest
    {
        return Err(ApplyError::PostVerify(
            "the OneLibrary database changed during the conversion".into(),
            bd,
        ));
    }
    finish(&stick, &manifest)?;
    Ok(ApplyReport {
        plan_id: plan.plan_id.clone(),
        wrote,
        backup_dir,
        verified_tracks: rb.tracks.len(),
        verified_playlists: rb.playlists.len(),
    })
}

fn write_synced(p: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(p)?;
    f.write_all(data)?;
    f.sync_all()
}

fn rename_into_place(src: &Path, dst: &Path) -> std::io::Result<()> {
    // `rename` replaces atomically on POSIX file systems and on NTFS; on FAT
    // the old file stays intact until the directory entry is switched.
    std::fs::rename(src, dst)?;
    if let Some(d) = dst.parent() {
        fsync_dir(d)?;
    }
    Ok(())
}

fn finish(stick: &Stick, manifest: &Manifest) -> std::io::Result<()> {
    atomic_write(
        &stick.manifest(),
        &serde_json::to_vec_pretty(manifest).unwrap(),
    )?;
    let _ = std::fs::remove_dir_all(stick.staging());
    std::fs::remove_file(stick.journal())?;
    fsync_dir(&stick.rekordbox_dir())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum RecoveryOutcome {
    NothingToRecover,
    /// The new files were fully in place; bookkeeping completed.
    Completed {
        plan_id: String,
    },
    /// The old files were still in place; staging removed.
    RolledBack {
        plan_id: String,
    },
    /// Mixed state. Writes stay blocked until the user restores the backup.
    Uncertain {
        plan_id: String,
        backup_dir: Option<String>,
        detail: String,
    },
}

/// Inspect an unfinished journal and act only when the outcome is certain.
pub fn recover(root: &Path) -> Result<RecoveryOutcome, ApplyError> {
    let Some(stick) = Stick::detect(root) else {
        return Ok(RecoveryOutcome::NothingToRecover);
    };
    let Ok(text) = std::fs::read_to_string(stick.journal()) else {
        return Ok(RecoveryOutcome::NothingToRecover);
    };
    let j: Journal = serde_json::from_str(&text).map_err(|e| {
        ApplyError::Stale(format!(
            "journal unreadable ({e}); leave the stick unchanged and restore a backup manually"
        ))
    })?;
    let pdb = file_state(&stick.export_pdb())?;
    let ext = file_state(&stick.export_ext_pdb())?;
    let ext_post_ok = match &j.post_ext {
        Some(p) => ext.as_ref() == Some(p),
        None => ext == j.pre_ext,
    };
    if pdb.as_ref() == Some(&j.post_pdb) && ext_post_ok {
        finish(&stick, &j.manifest)?;
        return Ok(RecoveryOutcome::Completed { plan_id: j.plan_id });
    }
    if pdb == j.pre_pdb && ext == j.pre_ext {
        let _ = std::fs::remove_dir_all(stick.staging());
        std::fs::remove_file(stick.journal())?;
        // A previous manifest was removed before activation; restore it from
        // the backup if it was saved there.
        if let Some(b) = &j.backup_dir {
            let saved: PathBuf = stick.root.join(b).join(crate::stick::MANIFEST);
            if saved.is_file() && !stick.manifest().exists() {
                copy_synced(&saved, &stick.manifest())?;
            }
        }
        return Ok(RecoveryOutcome::RolledBack { plan_id: j.plan_id });
    }
    Ok(RecoveryOutcome::Uncertain {
        plan_id: j.plan_id,
        backup_dir: j.backup_dir,
        detail: "export.pdb/exportExt.pdb match neither the state before nor after the interrupted write".into(),
    })
}

/// Restore the backup recorded in an uncertain journal. Requires explicit
/// confirmation from the caller (the CLI asks).
pub fn restore_backup(root: &Path) -> Result<(), ApplyError> {
    let stick = Stick::detect(root).ok_or_else(|| ApplyError::Stale("no library folder".into()))?;
    let j: Journal = serde_json::from_str(&std::fs::read_to_string(stick.journal())?)
        .map_err(|e| ApplyError::Stale(e.to_string()))?;
    match &j.backup_dir {
        Some(b) => {
            let dir = stick.root.join(b);
            for (name, dst, pre) in [
                ("export.pdb", stick.export_pdb(), &j.pre_pdb),
                ("exportExt.pdb", stick.export_ext_pdb(), &j.pre_ext),
            ] {
                let src = dir.join(name);
                if src.is_file() {
                    check(
                        file_state(&src)?.as_ref() == pre.as_ref(),
                        "backup does not match the recorded pre-state",
                    )?;
                    let tmp = stick.rekordbox_dir().join(format!(".{name}.restore"));
                    let _ = std::fs::remove_file(&tmp);
                    copy_synced(&src, &tmp)?;
                    std::fs::rename(&tmp, &dst)?;
                } else if pre.is_none() {
                    let _ = std::fs::remove_file(&dst);
                }
            }
        }
        None => {
            // Nothing existed before: remove what the interrupted write left.
            let _ = std::fs::remove_file(stick.export_pdb());
            if j.pre_ext.is_none() {
                let _ = std::fs::remove_file(stick.export_ext_pdb());
            }
        }
    }
    let _ = std::fs::remove_dir_all(stick.staging());
    std::fs::remove_file(stick.journal())?;
    fsync_dir(&stick.rekordbox_dir())?;
    Ok(())
}

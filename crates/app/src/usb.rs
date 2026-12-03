//! USB operations with plans stored in the state database.

use crate::config::{Config, Paths};
use crate::keys::{self, KeyName};
use crate::{AppError, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};
use twolibrary_platform::sqlite::Passphrase;
use twolibrary_state::Store;
use twolibrary_usb::{PlanOptions, UsbPlan};

pub fn key(paths: &Paths, override_key: Option<Passphrase>) -> Result<Passphrase> {
    override_key.or_else(|| keys::get(paths, KeyName::OneLibrary)).ok_or_else(|| {
        AppError::Config("the OneLibrary passphrase is not configured (set TWOLIBRARY_ONELIBRARY_KEY or run `twolibrary keys set onelibrary`)".into())
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct Inspection {
    pub root: PathBuf,
    pub pioneer_dir: Option<String>,
    pub volume: Option<twolibrary_platform::volume::VolumeInfo>,
    pub has_onelibrary: bool,
    pub has_legacy: bool,
    pub has_ext: bool,
    pub anlz_files: usize,
    pub pending_journal: bool,
    pub onelibrary: Option<OneLibrarySummary>,
    pub legacy: Option<LegacySummary>,
    pub manifest: Option<twolibrary_usb::stick::Manifest>,
    pub profiles: Vec<twolibrary_usb_device::profiles::HardwareProfile>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OneLibrarySummary {
    pub device_name: Option<String>,
    pub db_version: Option<String>,
    pub tracks: usize,
    pub playlists: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LegacySummary {
    pub tracks: usize,
    pub playlists: usize,
}

fn count_anlz(dir: &Path) -> usize {
    let mut n = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        if let Ok(rd) = std::fs::read_dir(&d) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p
                    .file_name()
                    .is_some_and(|f| f.to_string_lossy().starts_with("ANLZ"))
                {
                    n += 1;
                }
            }
        }
    }
    n
}

/// Read-only look at a stick.
pub fn inspect(paths: &Paths, root: &Path, key_override: Option<Passphrase>) -> Inspection {
    let stick = twolibrary_usb::Stick::detect(root);
    let mut notes = Vec::new();
    let mut ins = Inspection {
        root: root.to_path_buf(),
        pioneer_dir: stick.as_ref().map(|s| s.pioneer.clone()),
        volume: twolibrary_platform::volume::probe(root).ok(),
        has_onelibrary: false,
        has_legacy: false,
        has_ext: false,
        anlz_files: 0,
        pending_journal: false,
        onelibrary: None,
        legacy: None,
        manifest: None,
        profiles: twolibrary_usb_device::profiles::all(),
        notes: vec![],
    };
    let Some(stick) = stick else {
        notes.push("no PIONEER or .PIONEER folder found".into());
        ins.notes = notes;
        return ins;
    };
    ins.has_onelibrary = stick.onelibrary_db().is_file();
    ins.has_legacy = stick.export_pdb().is_file();
    ins.has_ext = stick.export_ext_pdb().is_file();
    ins.anlz_files = count_anlz(&stick.pioneer_dir().join("USBANLZ"));
    ins.pending_journal = stick.journal().exists();
    ins.manifest = twolibrary_usb::stick::read_manifest(&stick);
    if ins.has_onelibrary {
        match key(paths, key_override) {
            Ok(k) => match twolibrary_usb_onelibrary::read(root, &k) {
                Ok(ol) => {
                    ins.onelibrary = Some(OneLibrarySummary {
                        device_name: ol.device_name.clone(),
                        db_version: ol.db_version.clone(),
                        tracks: ol.tracks.len(),
                        playlists: ol.playlists.len(),
                        warnings: ol.warnings.clone(),
                    })
                }
                Err(e) => notes.push(format!("OneLibrary database: {e}")),
            },
            Err(e) => notes.push(e.to_string()),
        }
    }
    if ins.has_legacy {
        match std::fs::read(stick.export_pdb())
            .map_err(|e| e.to_string())
            .and_then(|b| twolibrary_usb_device::verify::read_pdb(&b).map_err(|e| e.to_string()))
        {
            Ok(rb) => {
                ins.legacy = Some(LegacySummary {
                    tracks: rb.tracks.len(),
                    playlists: rb.playlists.len(),
                })
            }
            Err(e) => notes.push(format!("export.pdb: {e}")),
        }
    }
    if let Some(v) = &ins.volume {
        if !v.is_fat32() {
            notes.push(format!(
                "filesystem {}: older players (XDJ-RR) need FAT32; TwoLibrary never formats disks",
                v.filesystem.as_deref().unwrap_or("unknown")
            ));
        }
    }
    if ins.pending_journal {
        notes.push("an interrupted conversion is pending; run `twolibrary usb recover`".into());
    }
    ins.notes = notes;
    ins
}

pub fn plan(
    paths: &Paths,
    store: &Store,
    config: &Config,
    root: &Path,
    opts: &PlanOptions,
    key_override: Option<Passphrase>,
) -> Result<UsbPlan> {
    config.check_lock()?;
    let k = key(paths, key_override)?;
    let p = twolibrary_usb::plan_onelibrary_to_legacy(root, &k, opts)?;
    store.save_plan_json(&p.plan_id, "usb", &serde_json::to_string(&p)?)?;
    Ok(p)
}

pub fn load_plan(store: &Store, plan_id: &str) -> Result<UsbPlan> {
    match store.load_plan_json(plan_id)? {
        Some((k, j, _)) if k == "usb" => Ok(serde_json::from_str(&j)?),
        _ => Err(AppError::Blocked(format!("no stored USB plan {plan_id}"))),
    }
}

pub fn apply(
    paths: &Paths,
    store: &Store,
    config: &Config,
    plan_id: &str,
    key_override: Option<Passphrase>,
) -> Result<twolibrary_usb::ApplyReport> {
    config.check_lock()?;
    let p = load_plan(store, plan_id)?;
    let k = key(paths, key_override)?;
    let r = twolibrary_usb::apply(&p, &k, None)?;
    store.set_plan_status(plan_id, "applied")?;
    store.record_usb_manifest(&p.volume_identity, plan_id, &r)?;
    store.journal("usb.apply", &r)?;
    Ok(r)
}

/// Ask the OS to eject the volume. Only after all writes have finished.
pub fn eject(root: &Path) -> Result<String> {
    if let Some(s) = twolibrary_usb::Stick::detect(root) {
        if s.journal().exists() {
            return Err(AppError::Blocked(
                "a conversion is unfinished; recover before ejecting".into(),
            ));
        }
    }
    let out = if cfg!(target_os = "macos") {
        std::process::Command::new("/usr/sbin/diskutil")
            .arg("eject")
            .arg(root)
            .output()?
    } else if cfg!(windows) {
        let drive = root.to_string_lossy().chars().take(2).collect::<String>();
        std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &format!("(New-Object -ComObject Shell.Application).Namespace(17).ParseName('{drive}').InvokeVerb('Eject')")])
            .output()?
    } else {
        std::process::Command::new("udisksctl")
            .arg("unmount")
            .arg("-b")
            .arg(root)
            .output()?
    };
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(AppError::Blocked(format!(
            "eject failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}

/// A mounted volume that could hold a Pioneer library.
#[derive(Debug, Clone, Serialize)]
pub struct VolumeSummary {
    pub path: PathBuf,
    pub name: String,
    pub filesystem: Option<String>,
    pub total_bytes: Option<u64>,
    pub available_bytes: Option<u64>,
    pub has_pioneer: bool,
    pub has_onelibrary: bool,
    pub has_legacy: bool,
    /// Legacy library written by TwoLibrary and unchanged since.
    pub converted: bool,
    pub pending_recovery: bool,
}

fn candidate_mounts() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if cfg!(target_os = "macos") {
        if let Ok(rd) = std::fs::read_dir("/Volumes") {
            for e in rd.flatten() {
                let p = e.path();
                // The boot volume appears as a symlink to "/".
                if std::fs::symlink_metadata(&p)
                    .map(|m| m.file_type().is_symlink())
                    .unwrap_or(true)
                {
                    continue;
                }
                out.push(p);
            }
        }
    } else if cfg!(windows) {
        let system = std::env::var("SystemDrive")
            .unwrap_or_else(|_| "C:".into())
            .to_ascii_uppercase();
        for l in b'A'..=b'Z' {
            let d = format!("{}:", l as char);
            if d == system {
                continue;
            }
            let p = PathBuf::from(format!("{d}\\"));
            if p.exists() {
                out.push(p);
            }
        }
    } else {
        let user = std::env::var("USER").unwrap_or_default();
        for base in [
            format!("/media/{user}"),
            format!("/run/media/{user}"),
            "/media".into(),
            "/mnt".into(),
        ] {
            if let Ok(rd) = std::fs::read_dir(&base) {
                out.extend(rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Summarise one mount point without reading any encrypted database.
pub fn summarize_volume(path: &Path) -> VolumeSummary {
    let vol = twolibrary_platform::volume::probe(path).ok();
    let stick = twolibrary_usb::Stick::detect(path);
    let manifest = stick
        .as_ref()
        .and_then(twolibrary_usb::stick::read_manifest);
    let converted = match (&stick, &manifest) {
        (Some(s), Some(m)) => {
            twolibrary_usb::stick::file_state(&s.export_pdb())
                .ok()
                .flatten()
                .as_ref()
                == Some(&m.export_pdb)
        }
        _ => false,
    };
    VolumeSummary {
        path: path.to_path_buf(),
        name: path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| path.to_string_lossy().to_string()),
        filesystem: vol.as_ref().and_then(|v| v.filesystem.clone()),
        total_bytes: vol.as_ref().and_then(|v| v.total_bytes),
        available_bytes: vol.as_ref().and_then(|v| v.available_bytes),
        has_pioneer: stick.is_some(),
        has_onelibrary: stick.as_ref().is_some_and(|s| s.onelibrary_db().is_file()),
        has_legacy: stick.as_ref().is_some_and(|s| s.export_pdb().is_file()),
        converted,
        pending_recovery: stick.as_ref().is_some_and(|s| s.journal().exists()),
    }
}

/// Mounted removable or secondary volumes, sticks with a Pioneer library first.
pub fn list_volumes() -> Vec<VolumeSummary> {
    let mut v: Vec<VolumeSummary> = candidate_mounts()
        .iter()
        .map(|p| summarize_volume(p))
        .collect();
    v.sort_by_key(|s| (!s.has_onelibrary, !s.has_pioneer, s.name.to_lowercase()));
    v
}

/// Dry run plus apply in one step, for the app's Convert button. The
/// existing-library policy comes from the user's choice in the dialog.
pub fn convert(
    paths: &Paths,
    store: &Store,
    config: &Config,
    root: &Path,
    opts: &PlanOptions,
    key_override: Option<Passphrase>,
) -> Result<(UsbPlan, Option<twolibrary_usb::ApplyReport>)> {
    let p = plan(paths, store, config, root, opts, key_override.clone())?;
    if p.action != twolibrary_usb::plan::PlanAction::Write {
        return Ok((p, None));
    }
    let r = apply(paths, store, config, &p.plan_id, key_override)?;
    Ok((p, Some(r)))
}

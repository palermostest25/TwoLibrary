//! `doctor`: what is installed, where the libraries are, what TwoLibrary can
//! and cannot do with them, and why. Read-only.

use crate::config::{Config, Paths};
use crate::keys::{self, KeyName};
use serde::Serialize;
use std::path::{Path, PathBuf};
use twolibrary_core::compat::CompatRegistry;
use twolibrary_platform::process::{DjApp, ProcessProbe, SystemProbe};

#[derive(Debug, Clone, Serialize)]
pub struct LibraryProbe {
    pub path: PathBuf,
    pub exists: bool,
    pub selected: bool,
    pub encrypted: Option<bool>,
    pub size_bytes: Option<u64>,
    pub readable: Option<bool>,
    pub schema_fingerprint: Option<String>,
    pub write_status: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppProbe {
    pub installs: Vec<twolibrary_platform::apps::AppInstall>,
    pub running: Result<bool, String>,
    pub libraries: Vec<LibraryProbe>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DoctorReport {
    pub version: String,
    pub platform: String,
    pub data_dir: PathBuf,
    pub rekordbox: AppProbe,
    pub djay: AppProbe,
    pub registry_entries: usize,
    pub rekordbox_key: bool,
    pub onelibrary_key: bool,
    pub config: Config,
    pub pending_journals: Vec<String>,
    pub notes: Vec<String>,
}

fn probe_lib(
    path: &Path,
    selected: bool,
    rb_key: Option<&twolibrary_platform::sqlite::Passphrase>,
    rekordbox: bool,
    reg: &CompatRegistry,
    experimental: bool,
) -> LibraryProbe {
    let meta = std::fs::metadata(path).ok();
    let mut p = LibraryProbe {
        path: path.to_path_buf(),
        exists: meta.as_ref().is_some_and(|m| m.is_file()),
        selected,
        encrypted: None,
        size_bytes: meta.map(|m| m.len()),
        readable: None,
        schema_fingerprint: None,
        write_status: None,
        error: None,
    };
    if !p.exists {
        return p;
    }
    p.encrypted = twolibrary_platform::sqlite::is_plain_sqlite(path)
        .ok()
        .map(|plain| !plain);
    let res = if rekordbox {
        match twolibrary_rekordbox::key_for(path, rb_key) {
            Ok(k) => {
                twolibrary_rekordbox::read_library(path, k.as_ref()).map_err(|e| e.to_string())
            }
            Err(e) => Err(e),
        }
    } else {
        twolibrary_djay::read_library(path)
            .map(|r| r.snapshot)
            .map_err(|e| e.to_string())
    };
    match res {
        Ok(s) => {
            p.readable = Some(true);
            p.schema_fingerprint = Some(s.source.schema_fingerprint.clone());
            p.write_status = Some(if !reg.capabilities_for(&s.source).is_empty() {
                "validated for this build".to_string()
            } else if experimental {
                format!(
                    "EXPERIMENTAL writes enabled (testing mode); {}",
                    reg.explain(&s.source)
                )
            } else {
                reg.explain(&s.source)
            });
        }
        Err(e) => {
            p.readable = Some(false);
            p.error = Some(e);
        }
    }
    p
}

pub fn doctor(paths: &Paths, config: &Config) -> DoctorReport {
    let reg = CompatRegistry::embedded().unwrap_or_default();
    let probe = SystemProbe;
    let rb_key = keys::get(paths, KeyName::Rekordbox);
    let mut rb_paths = twolibrary_platform::apps::rekordbox_db_candidates();
    if let Some(p) = &config.rekordbox_db {
        if !rb_paths.contains(p) {
            rb_paths.insert(0, p.clone());
        }
    }
    let mut dj_paths = twolibrary_platform::apps::djay_db_candidates();
    if let Some(p) = &config.djay_db {
        if !dj_paths.contains(p) {
            dj_paths.insert(0, p.clone());
        }
    }
    let mut notes = vec![
        if config.experimental_writes {
            "TESTING MODE: experimental desktop writes are ON for unvalidated app builds. Each write needs an explicit apply, the target app closed, and makes a verified backup first. Use a test library or keep the backups. Turn off with `twolibrary config set experimental-writes false`.".to_string()
        } else {
            "Desktop writes are enabled only for app builds recorded in the compatibility registry; this build's registry has no entries, so both apps are read-only.".to_string()
        },
        "Algoriddim does not support third-party writes to the djay Media Library; validated writes would remain unofficial.".to_string(),
    ];
    if rb_key.is_none() {
        notes.push("No rekordbox passphrase configured: encrypted master.db files cannot be read (set TWOLIBRARY_REKORDBOX_KEY or run `twolibrary keys set rekordbox`).".into());
    }
    let journals: Vec<String> = std::fs::read_dir(paths.journal_dir())
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| n.ends_with(".json"))
                .collect()
        })
        .unwrap_or_default();
    if !journals.is_empty() {
        notes.push(
            "An unfinished write journal exists; run `twolibrary recover` before syncing.".into(),
        );
    }
    DoctorReport {
        version: env!("CARGO_PKG_VERSION").into(),
        platform: twolibrary_platform::platform_id(),
        data_dir: paths.data.clone(),
        rekordbox: AppProbe {
            installs: twolibrary_platform::apps::find_rekordbox(),
            running: probe
                .is_running(DjApp::Rekordbox)
                .map_err(|e| e.to_string()),
            libraries: rb_paths
                .iter()
                .map(|p| {
                    probe_lib(
                        p,
                        Some(p) == config.rekordbox_db.as_ref(),
                        rb_key.as_ref(),
                        true,
                        &reg,
                        config.experimental_writes,
                    )
                })
                .collect(),
        },
        djay: AppProbe {
            installs: twolibrary_platform::apps::find_djay(),
            running: probe.is_running(DjApp::Djay).map_err(|e| e.to_string()),
            libraries: dj_paths
                .iter()
                .map(|p| {
                    probe_lib(
                        p,
                        Some(p) == config.djay_db.as_ref(),
                        None,
                        false,
                        &reg,
                        config.experimental_writes,
                    )
                })
                .collect(),
        },
        registry_entries: reg.entries.len(),
        rekordbox_key: rb_key.is_some(),
        onelibrary_key: keys::get(paths, KeyName::OneLibrary).is_some(),
        config: config.clone(),
        pending_journals: journals,
        notes,
    }
}

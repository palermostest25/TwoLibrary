//! Locating installed DJ applications and reading their versions.
//! Discovery is read-only: nothing is created, migrated or launched.

use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AppInstall {
    pub path: PathBuf,
    pub version: Option<String>,
    pub build: Option<String>,
    /// Where the version came from (`Info.plist`, `folder name`).
    pub version_source: String,
}

/// Read `CFBundleShortVersionString`/`CFBundleVersion` from a macOS bundle.
pub fn read_bundle_version(bundle: &Path) -> Option<(Option<String>, Option<String>)> {
    let v = plist::Value::from_file(bundle.join("Contents").join("Info.plist")).ok()?;
    let d = v.as_dictionary()?;
    let get = |k: &str| d.get(k).and_then(|x| x.as_string()).map(String::from);
    Some((get("CFBundleShortVersionString"), get("CFBundleVersion")))
}

fn version_from_folder(name: &str) -> Option<String> {
    // "rekordbox 7.2.19" -> "7.2.19"
    let v = name.rsplit(' ').next()?;
    if v.chars().next()?.is_ascii_digit() && v.chars().all(|c| c.is_ascii_digit() || c == '.') {
        Some(v.to_string())
    } else {
        None
    }
}

fn scan(dirs: &[PathBuf], accept: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for d in dirs {
        if let Ok(rd) = std::fs::read_dir(d) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_string();
                if accept(&n) {
                    out.push(e.path());
                }
            }
        }
    }
    out.sort();
    out
}

pub fn find_rekordbox() -> Vec<AppInstall> {
    let mut out = Vec::new();
    if cfg!(target_os = "macos") {
        let mut dirs = vec![PathBuf::from("/Applications")];
        if let Some(h) = dirs::home_dir() {
            dirs.push(h.join("Applications"));
        }
        for folder in scan(&dirs, |n| n.starts_with("rekordbox")) {
            let bundle = if folder.extension().is_some_and(|e| e == "app") {
                folder.clone()
            } else {
                folder.join("rekordbox.app")
            };
            if bundle.join("Contents").is_dir() {
                let (v, b) = read_bundle_version(&bundle).unwrap_or((None, None));
                out.push(AppInstall {
                    path: bundle,
                    version: v,
                    build: b,
                    version_source: "Info.plist".into(),
                });
            }
        }
    } else if cfg!(windows) {
        let dirs: Vec<PathBuf> = ["ProgramFiles", "ProgramW6432"]
            .iter()
            .filter_map(std::env::var_os)
            .flat_map(|p| {
                [
                    PathBuf::from(&p).join("Pioneer"),
                    PathBuf::from(&p).join("AlphaTheta"),
                ]
            })
            .collect();
        for folder in scan(&dirs, |n| n.to_lowercase().starts_with("rekordbox")) {
            let exe = folder.join("rekordbox.exe");
            if exe.is_file() {
                let v = version_from_folder(&folder.file_name().unwrap().to_string_lossy());
                out.push(AppInstall {
                    path: exe,
                    version: v,
                    build: None,
                    version_source: "folder name".into(),
                });
            }
        }
    }
    out.dedup();
    out
}

pub fn find_djay() -> Vec<AppInstall> {
    let mut out = Vec::new();
    if cfg!(target_os = "macos") {
        let mut dirs = vec![PathBuf::from("/Applications")];
        if let Some(h) = dirs::home_dir() {
            dirs.push(h.join("Applications"));
        }
        for bundle in scan(&dirs, |n| {
            n.starts_with("djay") && n.ends_with(".app") && !n.to_lowercase().contains("sync")
        }) {
            let (v, b) = read_bundle_version(&bundle).unwrap_or((None, None));
            out.push(AppInstall {
                path: bundle,
                version: v,
                build: b,
                version_source: "Info.plist".into(),
            });
        }
    } else if cfg!(windows) {
        // djay Pro for Windows is distributed through the Microsoft Store and
        // as a desktop installer; the Store package directory is not readable.
        // Only the desktop install is detected here; the library path can
        // always be chosen manually.
        let dirs: Vec<PathBuf> = ["ProgramFiles", "ProgramW6432"]
            .iter()
            .filter_map(std::env::var_os)
            .map(|p| PathBuf::from(p).join("Algoriddim"))
            .collect();
        for folder in scan(&dirs, |n| n.to_lowercase().starts_with("djay")) {
            for exe in ["djay.exe", "djay Pro.exe"] {
                if folder.join(exe).is_file() {
                    out.push(AppInstall {
                        path: folder.join(exe),
                        version: None,
                        build: None,
                        version_source: "unknown".into(),
                    });
                }
            }
        }
    }
    out
}

/// Candidate `master.db` paths (hints; the user can always choose).
pub fn rekordbox_db_candidates() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(h) = dirs::home_dir() {
        if cfg!(target_os = "macos") {
            v.push(h.join("Library/Pioneer/rekordbox/master.db"));
        }
    }
    if cfg!(windows) {
        if let Some(a) = std::env::var_os("APPDATA") {
            v.push(
                PathBuf::from(a)
                    .join("Pioneer")
                    .join("rekordbox")
                    .join("master.db"),
            );
        }
    }
    // rekordboxAgent records a custom database location in options.json.
    for opt in rekordbox_options_files() {
        if let Ok(text) = std::fs::read_to_string(&opt) {
            if let Ok(j) = serde_json::from_str::<serde_json::Value>(&text) {
                if let Some(arr) = j.get("options").and_then(|o| o.as_array()) {
                    for pair in arr {
                        if let Some([k, val]) = pair
                            .as_array()
                            .map(|a| a.as_slice())
                            .and_then(|a| <&[serde_json::Value; 2]>::try_from(a).ok())
                        {
                            if k.as_str() == Some("db-path") {
                                if let Some(p) = val.as_str() {
                                    v.push(PathBuf::from(p).join("master.db"));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    v.dedup();
    v
}

fn rekordbox_options_files() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(h) = dirs::home_dir() {
        v.push(h.join("Library/Application Support/Pioneer/rekordboxAgent/storage/options.json"));
    }
    if let Some(a) = std::env::var_os("APPDATA") {
        v.push(
            PathBuf::from(a)
                .join("Pioneer")
                .join("rekordboxAgent")
                .join("storage")
                .join("options.json"),
        );
    }
    v
}

/// Candidate djay `MediaLibrary.db` paths.
pub fn djay_db_candidates() -> Vec<PathBuf> {
    let mut v = Vec::new();
    let Some(h) = dirs::home_dir() else { return v };
    let root = h.join("Music").join("djay");
    if cfg!(windows) {
        v.push(root.join("djay Media Library").join("MediaLibrary.db"));
    } else {
        v.push(
            root.join("djay Media Library.djayMediaLibrary")
                .join("MediaLibrary.db"),
        );
    }
    if let Ok(rd) = std::fs::read_dir(&root) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "djayMediaLibrary")
                && e.file_type().map(|t| t.is_dir()).unwrap_or(false)
            {
                let db = p.join("MediaLibrary.db");
                if !v.contains(&db) {
                    v.push(db);
                }
            }
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folder_versions() {
        assert_eq!(
            version_from_folder("rekordbox 7.2.19").as_deref(),
            Some("7.2.19")
        );
        assert_eq!(version_from_folder("rekordbox").as_deref(), None);
    }
}

//! Is a DJ application running?
//!
//! A failed probe is reported as an error and callers treat it as "running":
//! writes need positive evidence that the target is closed. TwoLibrary never
//! terminates a DJ application.

use serde::Serialize;
use std::path::PathBuf;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, RefreshKind, System, UpdateKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DjApp {
    Rekordbox,
    Djay,
}

#[derive(Debug, Clone, Serialize)]
pub struct RunningProcess {
    pub pid: u32,
    pub name: String,
    pub exe: Option<PathBuf>,
}

#[derive(Debug, thiserror::Error)]
#[error("could not list processes: {0}")]
pub struct ProbeError(pub String);

pub trait ProcessProbe: Send + Sync {
    fn running(&self, app: DjApp) -> Result<Vec<RunningProcess>, ProbeError>;
    fn is_running(&self, app: DjApp) -> Result<bool, ProbeError> {
        Ok(!self.running(app)?.is_empty())
    }
}

/// Process names/paths that identify each application. TwoLibrary itself and
/// djaySync are excluded explicitly.
pub fn matches(app: DjApp, name_or_path: &str) -> bool {
    let l = name_or_path.to_lowercase().replace('\\', "/");
    if l.contains("twolibrary") || l.contains("djaysync") {
        return false;
    }
    let file = l.rsplit('/').next().unwrap_or(&l);
    match app {
        DjApp::Rekordbox => {
            // Main app only; rekordboxAgent is a background helper that runs
            // while rekordbox is closed and does not hold master.db for writing.
            file == "rekordbox" || file == "rekordbox.exe"
        }
        DjApp::Djay => {
            matches!(
                file,
                "djay pro"
                    | "djay pro.exe"
                    | "djay.exe"
                    | "djay"
                    | "djay pro ai"
                    | "djay pro ai.exe"
            ) || l.contains("djay pro.app/contents/macos/")
                || l.contains("djay.app/contents/macos/")
        }
    }
}

pub struct SystemProbe;

impl ProcessProbe for SystemProbe {
    fn running(&self, app: DjApp) -> Result<Vec<RunningProcess>, ProbeError> {
        let mut sys = System::new_with_specifics(RefreshKind::nothing())
            .map_err(|e| ProbeError(e.to_string()))?;
        let n = sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
        );
        if n == 0 && sys.processes().is_empty() {
            return Err(ProbeError(
                "process table is empty (insufficient permission?)".into(),
            ));
        }
        Ok(sys
            .processes()
            .values()
            .filter(|p| {
                matches(app, &p.name().to_string_lossy())
                    || p.exe().is_some_and(|e| matches(app, &e.to_string_lossy()))
            })
            .map(|p| RunningProcess {
                pid: p.pid().as_u32(),
                name: p.name().to_string_lossy().into_owned(),
                exe: p.exe().map(PathBuf::from),
            })
            .collect())
    }
}

/// Fixed answers, for tests and for the dry-run simulator.
pub struct FixedProbe {
    pub rekordbox: Result<bool, String>,
    pub djay: Result<bool, String>,
}

impl ProcessProbe for FixedProbe {
    fn running(&self, app: DjApp) -> Result<Vec<RunningProcess>, ProbeError> {
        let r = match app {
            DjApp::Rekordbox => &self.rekordbox,
            DjApp::Djay => &self.djay,
        };
        match r {
            Ok(true) => Ok(vec![RunningProcess {
                pid: 1,
                name: format!("{app:?}"),
                exe: None,
            }]),
            Ok(false) => Ok(vec![]),
            Err(e) => Err(ProbeError(e.clone())),
        }
    }
}

/// Launch an application bundle/executable. Never used to stop anything.
pub fn launch(app_path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/bin/open")
            .arg("-a")
            .arg(app_path)
            .spawn()
            .map(|_| ())
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::process::Command::new(app_path).spawn().map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_matching() {
        assert!(matches(
            DjApp::Djay,
            "/Applications/djay Pro.app/Contents/MacOS/djay Pro"
        ));
        assert!(matches(
            DjApp::Djay,
            "C:\\Program Files\\Algoriddim\\djay Pro\\djay.exe"
        ));
        assert!(!matches(
            DjApp::Djay,
            "/Applications/djaySync.app/Contents/MacOS/djaySync"
        ));
        assert!(matches(
            DjApp::Rekordbox,
            "/Applications/rekordbox 7/rekordbox.app/Contents/MacOS/rekordbox"
        ));
        assert!(matches(DjApp::Rekordbox, "rekordbox.exe"));
        assert!(!matches(DjApp::Rekordbox, "rekordboxAgent"));
        assert!(!matches(DjApp::Rekordbox, "TwoLibrary"));
    }

    #[test]
    fn system_probe_runs() {
        let p = SystemProbe;
        assert!(p.running(DjApp::Djay).is_ok());
    }
}

//! Filesystem watching with debouncing. Notifications only trigger a re-read;
//! the decision to sync is always made from actual database state, never by
//! suppressing events in a time window.

use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

pub struct DebouncedWatcher {
    _watcher: RecommendedWatcher,
    rx: Receiver<notify::Result<notify::Event>>,
}

impl DebouncedWatcher {
    /// Watch the directories containing each of `files` (non-recursively), so
    /// that `-wal`/`-shm` siblings and atomic replacements are seen.
    pub fn new(files: &[PathBuf]) -> notify::Result<Self> {
        let (tx, rx) = channel();
        let mut w = notify::recommended_watcher(tx)?;
        let mut dirs: Vec<&Path> = files.iter().filter_map(|f| f.parent()).collect();
        dirs.sort();
        dirs.dedup();
        for d in dirs {
            w.watch(d, RecursiveMode::NonRecursive)?;
        }
        Ok(DebouncedWatcher { _watcher: w, rx })
    }

    /// Wait up to `timeout` for a change, then keep absorbing events until the
    /// directory has been quiet for `quiet`. Returns the paths that changed.
    pub fn next_batch(&self, timeout: Duration, quiet: Duration) -> Vec<PathBuf> {
        let mut out = Vec::new();
        match self.rx.recv_timeout(timeout) {
            Ok(Ok(ev)) => out.extend(ev.paths),
            Ok(Err(_)) => {}
            Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => return out,
        }
        let mut last = Instant::now();
        while last.elapsed() < quiet {
            match self.rx.recv_timeout(quiet) {
                Ok(Ok(ev)) => {
                    out.extend(ev.paths);
                    last = Instant::now();
                }
                Ok(Err(_)) => last = Instant::now(),
                Err(_) => break,
            }
        }
        out.sort();
        out.dedup();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sees_changes() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("x.db");
        std::fs::write(&f, b"1").unwrap();
        let w = DebouncedWatcher::new(std::slice::from_ref(&f)).unwrap();
        std::fs::write(&f, b"2").unwrap();
        let batch = w.next_batch(Duration::from_secs(5), Duration::from_millis(200));
        assert!(!batch.is_empty());
    }
}

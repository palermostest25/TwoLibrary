//! Controlled app switching and the background agent.
//!
//! A controlled switch waits for the outgoing app to quit (it never forces
//! it), syncs what is validated, and then launches the destination. If the
//! destination is already running its library is not written: the change is
//! reported as pending until it quits again.

use crate::sync::{apply, dj_app, plan, Session};
use crate::{AppError, Result};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use twolibrary_core::compat::Capability;
use twolibrary_core::model::Side;
use twolibrary_core::plan::{Action, Blocked};

/// True for permanent cross-app format limits (e.g. djay has no memory cues;
/// rekordbox doesn't support creating new playlists from outside yet). These
/// are informational notes, not errors or pending changes.
pub fn is_permanent_limit(b: &Blocked) -> bool {
    if b.missing.is_empty() {
        return false;
    }
    match b.target {
        Side::Djay => b.missing.iter().all(|c| *c == Capability::WriteMemoryCues),
        Side::Rekordbox => b.missing.iter().all(|c| {
            matches!(
                c,
                Capability::CreatePlaylist
                    | Capability::CreateFolder
                    | Capability::DeletePlaylist
                    | Capability::MovePlaylist
            )
        }),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncState {
    /// Libraries agree on everything TwoLibrary can sync.
    Ready,
    /// Changes are waiting (an app is open, or writes are not validated).
    Pending,
    /// Something prevents syncing (missing library, key, probe failure, lock).
    Blocked,
    /// Changes conflict and need a decision.
    Conflict,
    /// Performance Lock is on.
    Locked,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Status {
    pub state: SyncState,
    pub rekordbox_running: Option<bool>,
    pub djay_running: Option<bool>,
    pub last_plan: Option<String>,
    pub pending_changes: usize,
    pub conflicts: usize,
    pub message: String,
    pub at: String,
}

fn running(sess: &Session, side: Side) -> Option<bool> {
    sess.probe.is_running(dj_app(side)).ok()
}

/// Compute the current status without writing anything.
pub fn status(sess: &mut Session) -> Status {
    let rb = running(sess, Side::Rekordbox);
    let dj = running(sess, Side::Djay);
    let base = |state, msg: String, plan: Option<String>, pending, conflicts| Status {
        state,
        rekordbox_running: rb,
        djay_running: dj,
        last_plan: plan,
        pending_changes: pending,
        conflicts,
        message: msg,
        at: twolibrary_state::now(),
    };
    if sess.config.performance_lock {
        return base(
            SyncState::Locked,
            "Performance Lock is on — pausing scans and writes".into(),
            None,
            0,
            0,
        );
    }
    let opts = sess.config.sync_options();
    match plan(sess, opts) {
        Err(e) => base(SyncState::Blocked, e.to_string(), None, 0, 0),
        Ok((p, scan)) => {
            let actionable_blocked: Vec<&Blocked> = p
                .blocked
                .iter()
                .filter(|b| !is_permanent_limit(b))
                .collect();
            let repairs = p
                .ops
                .iter()
                .filter(|o| matches!(o.action, Action::RepairPlaylist { .. }))
                .count();
            let (state, msg) = if !p.conflicts.is_empty() {
                (
                    SyncState::Conflict,
                    format!(
                        "{} {} need your decision",
                        p.conflicts.len(),
                        if p.conflicts.len() == 1 {
                            "conflict"
                        } else {
                            "conflicts"
                        }
                    ),
                )
            } else if !p.ops.is_empty() {
                let needs_rb = p.ops_for(Side::Rekordbox).next().is_some() && rb == Some(true);
                let needs_dj = p.ops_for(Side::Djay).next().is_some() && dj == Some(true);
                let msg = if repairs == p.ops.len() {
                    if needs_dj {
                        format!(
                            "{repairs} playlists ready to reconnect in djay Pro — quit djay Pro first"
                        )
                    } else {
                        format!("{repairs} playlists ready to reconnect in djay Pro")
                    }
                } else if needs_rb && needs_dj {
                    format!(
                        "{} changes ready — quit rekordbox and djay Pro to sync",
                        p.ops.len()
                    )
                } else if needs_dj {
                    format!("{} changes ready — quit djay Pro to sync", p.ops.len())
                } else if needs_rb {
                    format!("{} changes ready — quit rekordbox to sync", p.ops.len())
                } else {
                    format!(
                        "{} {} ready to sync",
                        p.ops.len(),
                        if p.ops.len() == 1 {
                            "change"
                        } else {
                            "changes"
                        }
                    )
                };
                (SyncState::Pending, msg)
            } else if let Some(problem) = &scan.djay.index_problem {
                (SyncState::Blocked, problem.clone())
            } else if !actionable_blocked.is_empty() {
                (
                    SyncState::Blocked,
                    format!(
                        "{} {} could not be planned — open Sync for details",
                        actionable_blocked.len(),
                        if actionable_blocked.len() == 1 {
                            "item"
                        } else {
                            "items"
                        }
                    ),
                )
            } else {
                (SyncState::Ready, "Libraries are in sync".into())
            };
            base(state, msg, Some(p.plan_id), p.ops.len(), p.conflicts.len())
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SwitchReport {
    pub to: String,
    pub waited_ms: u128,
    pub synced: Option<crate::sync::ApplyReport>,
    pub launched: bool,
    pub notes: Vec<String>,
}

/// Wait for the other app to quit, sync, then open `to`.
pub fn switch_to(
    sess: &mut Session,
    to: Side,
    timeout: Duration,
    launch: bool,
) -> Result<SwitchReport> {
    let from = to.other();
    let start = Instant::now();
    let mut notes = Vec::new();
    loop {
        match sess.probe.is_running(dj_app(from)) {
            Ok(false) => break,
            Ok(true) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(500)),
            Ok(true) => {
                return Err(AppError::Blocked(format!(
                    "{} is still open; quit it to switch (TwoLibrary never closes a running app)",
                    from.display_name()
                )))
            }
            Err(e) => {
                return Err(AppError::Blocked(format!(
                    "cannot tell whether {} is running: {e}",
                    from.display_name()
                )))
            }
        }
    }
    let mut synced = None;
    if sess.config.performance_lock {
        notes.push("Performance Lock is on: no sync before switching".into());
    } else if matches!(sess.probe.is_running(dj_app(to)), Ok(true)) {
        notes.push(format!(
            "{} is already open; its changes stay pending until it quits",
            to.display_name()
        ));
    } else {
        let opts = sess.config.sync_options();
        let (p, _) = plan(sess, opts)?;
        if !p.conflicts.is_empty() {
            notes.push(format!(
                "{} conflicts are waiting; resolve them in TwoLibrary",
                p.conflicts.len()
            ));
        }
        if !p.blocked.is_empty() {
            notes.push(format!(
                "{} changes cannot be written to this app build yet (not validated)",
                p.blocked.len()
            ));
        }
        if p.ops.is_empty() || sess.config.writes_allowed() {
            synced = Some(apply(sess, &p.plan_id)?);
        } else {
            notes.push("writes are not enabled; nothing was written".into());
        }
    }
    let mut launched = false;
    if launch {
        let installs = match to {
            Side::Rekordbox => twolibrary_platform::apps::find_rekordbox(),
            Side::Djay => twolibrary_platform::apps::find_djay(),
        };
        match installs.last() {
            Some(i) => {
                twolibrary_platform::process::launch(&i.path)?;
                launched = true;
            }
            None => notes.push(format!(
                "{} installation not found; open it yourself",
                to.display_name()
            )),
        }
    }
    let r = SwitchReport {
        to: to.as_str().into(),
        waited_ms: start.elapsed().as_millis(),
        synced,
        launched,
        notes,
    };
    sess.store.journal("switch", &r)?;
    Ok(r)
}

fn watch_files(cfg: &crate::config::Config) -> Vec<std::path::PathBuf> {
    [cfg.rekordbox_db.clone(), cfg.djay_db.clone()]
        .into_iter()
        .flatten()
        .collect()
}

/// Background agent: watches both libraries and the two processes; when an
/// app quits and auto-sync is on, plans and applies validated changes.
/// Returns when `stop` is set. Holds the single-instance lock.
pub fn run_agent(
    sess: &mut Session,
    stop: &AtomicBool,
    poll: Duration,
    mut on_status: impl FnMut(&Status),
) -> Result<()> {
    let _lock = twolibrary_platform::lock::ExclusiveLock::try_acquire(&sess.paths.agent_lock())?
        .ok_or_else(|| AppError::Blocked("another TwoLibrary agent is already running".into()))?;
    // Poll at least once per second for setting/process updates (no DB reads
    // happen when nothing changed), so Performance Lock and app quits feel
    // instant without needing a restart.
    let tick = poll.min(Duration::from_secs(1));
    let mut watcher =
        twolibrary_platform::watch::DebouncedWatcher::new(&watch_files(&sess.config)).ok();
    let mut was_running = [running(sess, Side::Rekordbox), running(sess, Side::Djay)];
    let mut st = status(sess);
    sess.store.set_setting("agent_status", &st)?;
    on_status(&st);
    while !stop.load(Ordering::Relaxed) {
        let changed = match &watcher {
            Some(w) => !w.next_batch(tick, Duration::from_millis(600)).is_empty(),
            None => {
                std::thread::sleep(tick);
                false
            }
        };
        // Settings changed in the window (Performance Lock, directions, library
        // paths…) take effect at once, without restarting.
        let fresh = crate::config::Config::load(&sess.store)?;
        let paths_changed =
            fresh.rekordbox_db != sess.config.rekordbox_db || fresh.djay_db != sess.config.djay_db;
        let settings_changed = fresh != sess.config;
        if settings_changed {
            sess.config = fresh;
        }
        if paths_changed {
            watcher =
                twolibrary_platform::watch::DebouncedWatcher::new(&watch_files(&sess.config)).ok();
        }
        let now = [running(sess, Side::Rekordbox), running(sess, Side::Djay)];
        let quit = (0..2).any(|i| was_running[i] == Some(true) && now[i] == Some(false));
        let opened_or_quit = now != was_running;
        was_running = now;
        if !(changed || opened_or_quit || settings_changed) {
            continue;
        }
        st = status(sess);
        if quit
            && sess.config.auto_sync
            && !sess.config.performance_lock
            && st.state == SyncState::Pending
            && sess.config.writes_allowed()
        {
            if let Some(pid) = st.last_plan.clone() {
                match apply(sess, &pid) {
                    Ok(r) => sess.store.journal("agent.autosync", &r)?,
                    Err(e) => sess
                        .store
                        .journal("agent.autosync_failed", &e.to_string())?,
                }
                st = status(sess);
            }
        }
        sess.store.set_setting("agent_status", &st)?;
        on_status(&st);
    }
    Ok(())
}

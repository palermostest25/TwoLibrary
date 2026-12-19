//! Desktop sync: scan, plan, apply.

use crate::config::{Config, Paths};
use crate::keys::{self, KeyName};
use crate::{AppError, Result};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use twolibrary_core::compat::{CapabilitySet, CompatRegistry};
use twolibrary_core::matching::{
    reconcile_with, ContentHasher, MatchOptions, MatchReport, TrackMapping,
};
use twolibrary_core::model::{Availability, LibrarySnapshot, Side};
use twolibrary_core::plan::Plan;
use twolibrary_core::sync::{
    advance_baseline, pair_playlists, plan_sync, record_created, record_registered_tracks,
    SyncInput, SyncOptions,
};
use twolibrary_platform::process::{DjApp, ProcessProbe, SystemProbe};
use twolibrary_platform::sqlite::Passphrase;
use twolibrary_state::Store;

pub fn dj_app(side: Side) -> DjApp {
    match side {
        Side::Rekordbox => DjApp::Rekordbox,
        Side::Djay => DjApp::Djay,
    }
}

pub struct Session {
    pub paths: Paths,
    pub store: Store,
    pub config: Config,
    pub probe: Box<dyn ProcessProbe>,
    pub registry: CompatRegistry,
    /// Passphrase override (native apps pass keychain values here).
    pub rekordbox_key: Option<Passphrase>,
    /// Test builds only: app version reported for synthetic libraries.
    #[cfg(feature = "test-hooks")]
    pub test_app_version: Option<String>,
}

impl Session {
    pub fn open(paths: Paths) -> Result<Self> {
        let store = paths.open_store()?;
        let mut config = Config::load(&store)?;
        if auto_detect_libraries(&mut config) {
            config.save(&store)?;
        }
        Ok(Session {
            paths,
            store,
            config,
            probe: Box::new(SystemProbe),
            registry: CompatRegistry::embedded()?,
            rekordbox_key: None,
            #[cfg(feature = "test-hooks")]
            test_app_version: None,
        })
    }

    pub fn save_config(&self) -> Result<()> {
        self.config.save(&self.store)
    }

    pub fn rb_key(&self, db: &Path) -> Result<Option<Passphrase>> {
        let configured = self
            .rekordbox_key
            .clone()
            .or_else(|| keys::get(&self.paths, KeyName::Rekordbox));
        twolibrary_rekordbox::key_for(db, configured.as_ref()).map_err(AppError::Config)
    }

    pub fn read_side(&self, side: Side) -> Result<LibrarySnapshot> {
        #[allow(unused_mut)]
        let mut snap = self.read_side_inner(side)?;
        #[cfg(feature = "test-hooks")]
        if let Some(v) = &self.test_app_version {
            snap.source.app_version = Some(v.clone());
        }
        Ok(snap)
    }

    fn read_side_inner(&self, side: Side) -> Result<LibrarySnapshot> {
        match side {
            Side::Rekordbox => {
                let db = self.config.rekordbox_db_or_err()?;
                let key = self.rb_key(db)?;
                Ok(twolibrary_rekordbox::read_library(db, key.as_ref())?)
            }
            Side::Djay => {
                let mut snap =
                    twolibrary_djay::read_library(self.config.djay_db_or_err()?)?.snapshot;
                if snap.playlist_index.is_none() {
                    let reason="This library has no recognized djay browser index. Playlist sync is paused.".to_owned();
                    snap.warnings.push(reason.clone());
                    snap.playlist_index = Some(twolibrary_core::model::PlaylistIndex {
                        problem: Some(reason),
                        ..Default::default()
                    });
                    snap.seal();
                }
                Ok(snap)
            }
        }
    }

    /// Validated capabilities, plus (in testing mode) every write path the
    /// adapter for this side implements.
    pub fn capabilities(&self, snap: &LibrarySnapshot) -> CapabilitySet {
        let mut caps = self.registry.capabilities_for(&snap.source);
        if self.config.experimental_writes {
            caps.extend(experimental_capabilities(snap.side));
        }
        caps
    }

    /// Human-readable write status for one side.
    pub fn write_status(&self, snap: &LibrarySnapshot) -> String {
        let validated = self.registry.capabilities_for(&snap.source);
        if !validated.is_empty() {
            return "validated for this build".into();
        }
        if self.config.experimental_writes {
            format!(
                "EXPERIMENTAL writes enabled (testing mode): {} {} is not validated; every write is backed up first",
                snap.source.app,
                snap.source.app_version.as_deref().unwrap_or("(version unknown)")
            )
        } else {
            self.registry.explain(&snap.source)
        }
    }
}

/// Fill in library paths that are not configured yet with the first existing
/// default location. Returns true when something was set. Explicit choices
/// are never replaced.
pub fn auto_detect_libraries(config: &mut Config) -> bool {
    if std::env::var_os("TWOLIBRARY_NO_AUTODETECT").is_some() {
        return false;
    }
    let mut changed = false;
    if config.rekordbox_db.is_none() {
        if let Some(p) = twolibrary_platform::apps::rekordbox_db_candidates()
            .into_iter()
            .find(|p| p.is_file())
        {
            config.rekordbox_db = Some(p);
            changed = true;
        }
    }
    if config.djay_db.is_none() {
        if let Some(p) = twolibrary_platform::apps::djay_db_candidates()
            .into_iter()
            .find(|p| p.is_file())
        {
            config.djay_db = Some(p);
            changed = true;
        }
    }
    changed
}

/// Write paths each adapter implements (used only in testing mode).
/// rekordbox playlist create/delete/move and djay memory cues are not
/// implemented and stay unavailable.
pub fn experimental_capabilities(side: Side) -> CapabilitySet {
    use twolibrary_core::compat::Capability::*;
    match side {
        Side::Rekordbox => [
            WriteHotCues,
            WriteMemoryCues,
            WriteLoops,
            WriteCueLabels,
            WriteCueColors,
            WritePlaylistEntries,
            RenamePlaylist,
        ]
        .into(),
        Side::Djay => [
            RegisterTrack,
            WriteHotCues,
            WriteLoops,
            WriteCueLabels,
            WriteCueColors,
            WritePlaylistEntries,
            RenamePlaylist,
            CreatePlaylist,
            DeletePlaylist,
            MovePlaylist,
        ]
        .into(),
    }
}

/// Hashes files lazily (only candidates of equal size are ever hashed).
pub struct FileHasher {
    pub hashed: usize,
}

impl ContentHasher for FileHasher {
    fn hash(&mut self, p: &str) -> Option<String> {
        let path = std::path::Path::new(p);
        if !path.is_file() {
            return None;
        }
        self.hashed += 1;
        twolibrary_platform::fsio::sha256_file(path).ok()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SideSummary {
    pub app: String,
    pub app_version: Option<String>,
    pub availability: Availability,
    pub tracks: usize,
    pub cues: usize,
    pub playlists: usize,
    pub playlist_records: usize,
    pub unlisted: usize,
    pub inconsistent: usize,
    pub incomplete_playlists: usize,
    pub missing_media_items: usize,
    pub index_problem: Option<String>,
    pub capabilities: Vec<String>,
    pub write_status: String,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScanReport {
    pub rekordbox: SideSummary,
    pub djay: SideSummary,
    pub matched: usize,
    pub ambiguous: usize,
    pub suggestions: usize,
    pub unmatched_rekordbox: usize,
    pub unmatched_djay: usize,
    pub dormant: usize,
    pub playlists_paired: usize,
    pub files_hashed: usize,
    pub notes: Vec<String>,
    /// Up to five unmatched tracks per side, "artist — title (location)".
    pub sample_unmatched_rekordbox: Vec<String>,
    pub sample_unmatched_djay: Vec<String>,
    /// Plain-language explanation when nothing could be compared.
    pub explanation: Option<String>,
    /// Matched tracks by method (exact_path, content_hash, metadata, ...).
    pub matched_by: BTreeMap<String, usize>,
    /// Pairs the user can confirm (up to 500), with readable labels.
    pub suggestion_list: Vec<SuggestionView>,
    #[serde(skip)]
    pub matches: MatchReport,
}

#[derive(Debug, Clone, Serialize)]
pub struct SuggestionView {
    pub rekordbox: String,
    pub djay: String,
    pub rekordbox_label: String,
    pub djay_label: String,
    pub reason: String,
}

fn label(s: &LibrarySnapshot, id: &str) -> String {
    match s.tracks.get(id) {
        Some(t) => {
            let dur = t
                .duration_ms
                .map(|d| format!(" [{}:{:02}]", d / 60_000, (d / 1000) % 60))
                .unwrap_or_default();
            let loc = t
                .local_path
                .as_deref()
                .map(|p| format!(" — {p}"))
                .unwrap_or_default();
            format!(
                "{} — {}{dur}{loc}",
                t.artist.as_deref().unwrap_or("?"),
                t.title.as_deref().unwrap_or("?")
            )
        }
        None => id.to_string(),
    }
}

/// Record user-confirmed pairs (rekordbox id, djay id). Existing pairings of
/// either track are replaced.
pub fn pair_tracks(sess: &mut Session, pairs: &[(String, String)]) -> Result<usize> {
    let existing = sess.store.track_mappings()?;
    let mut maps = Vec::new();
    for (rb, dj) in pairs {
        let canonical = existing
            .iter()
            .find(|m| m.rekordbox.as_deref() == Some(rb) || m.djay.as_deref() == Some(dj))
            .map(|m| m.canonical_id)
            .unwrap_or_else(uuid::Uuid::new_v4);
        maps.push(TrackMapping {
            canonical_id: canonical,
            rekordbox: Some(rb.clone()),
            djay: Some(dj.clone()),
            verified: true,
            method: twolibrary_core::matching::MatchMethod::UserConfirmed,
        });
    }
    sess.store.save_track_mappings(&maps)?;
    Ok(maps.len())
}

fn summary(s: &LibrarySnapshot, sess: &Session) -> SideSummary {
    let caps = sess.capabilities(s);
    SideSummary {
        app: s.source.app.clone(),
        app_version: s.source.app_version.clone(),
        availability: s.availability,
        tracks: s.live_tracks().count(),
        cues: s.cues.values().map(|v| v.len()).sum(),
        playlists: s.playlists.keys().filter(|id| s.listed(id)).count(),
        playlist_records: s.playlists.len(),
        unlisted: s.playlist_index.as_ref().map_or(0, |i| i.unlisted.len()),
        inconsistent: s
            .playlist_index
            .as_ref()
            .map_or(0, |i| i.inconsistent.len()),
        incomplete_playlists: s
            .playlist_index
            .as_ref()
            .map_or(0, |i| i.incomplete_playlists.len()),
        missing_media_items: s
            .playlist_index
            .as_ref()
            .map_or(0, |i| i.missing_media_items.len()),
        index_problem: s.playlist_index.as_ref().and_then(|i| i.problem.clone()),
        capabilities: caps.iter().map(|c| format!("{c:?}")).collect(),
        write_status: sess.write_status(s),
        warnings: s.warnings.clone(),
    }
}

fn samples(s: &LibrarySnapshot, ids: &[String]) -> Vec<String> {
    ids.iter()
        .filter_map(|id| s.tracks.get(id))
        .take(5)
        .map(|t| {
            format!(
                "{} — {} ({})",
                t.artist.as_deref().unwrap_or("?"),
                t.title.as_deref().unwrap_or("?"),
                t.local_path
                    .as_deref()
                    .or(t.location_raw.as_deref())
                    .unwrap_or("no file location")
            )
        })
        .collect()
}

fn explain(r: &ScanReport) -> Option<String> {
    if r.rekordbox.tracks == 0 && r.djay.tracks == 0 {
        return Some("Neither library contains any tracks TwoLibrary could read.".into());
    }
    if r.djay.tracks == 0 {
        return Some("TwoLibrary found no tracks in the djay library. This djay version probably stores its library differently from what TwoLibrary knows — use “Copy diagnostics” and send the report.".into());
    }
    if r.rekordbox.tracks == 0 {
        return Some("TwoLibrary found no tracks in the rekordbox library. Check that the right master.db is selected on the Home page, or use “Copy diagnostics”.".into());
    }
    if r.matched == 0 {
        return Some(format!(
            "None of the {} rekordbox tracks matched any of the {} djay tracks. Tracks match when they use the same audio file, or have the same title, artist and length. {}If both apps really share tracks, use “Copy diagnostics” and send the report.",
            r.rekordbox.tracks,
            r.djay.tracks,
            if r.suggestions > 0 {
                "Check the possible matches below and pair the right ones. "
            } else {
                ""
            }
        ));
    }
    None
}

pub struct Scanned {
    pub rekordbox: LibrarySnapshot,
    pub djay: LibrarySnapshot,
    pub report: ScanReport,
    pub tracks: Vec<TrackMapping>,
    pub playlists: Vec<twolibrary_core::sync::PlaylistMapping>,
}

/// Read both libraries (read-only) and reconcile. New pairings are stored as
/// unverified mappings; nothing is written to either vendor database.
pub fn scan(sess: &mut Session) -> Result<Scanned> {
    let rb = sess.read_side(Side::Rekordbox)?;
    let dj = sess.read_side(Side::Djay)?;
    let existing = sess.store.track_mappings()?;
    let mut hasher = FileHasher { hashed: 0 };
    let m = reconcile_with(
        &rb,
        &dj,
        &existing,
        &mut hasher,
        MatchOptions {
            auto_metadata: sess.config.match_by_metadata,
        },
    );
    // Persist pairs (existing ones are re-saved unchanged).
    sess.store.save_track_mappings(&m.pairs)?;
    let (pls, notes) = pair_playlists(&rb, &dj, &sess.store.playlist_mappings()?);
    sess.store.save_playlist_mappings(&pls)?;
    for (side, s) in [(Side::Rekordbox, &rb), (Side::Djay, &dj)] {
        sess.store.record_source(side, &s.source)?;
        sess.store
            .record_snapshot(side, &s.source.instance_id, &s.revision_digest)?;
        sess.store
            .record_capabilities(side, &s.source.instance_id, &sess.capabilities(s))?;
    }
    let tracks = sess.store.track_mappings()?;
    let report = ScanReport {
        rekordbox: summary(&rb, sess),
        djay: summary(&dj, sess),
        matched: m.pairs.len(),
        ambiguous: m.ambiguous.len(),
        suggestions: m.suggestions.len(),
        unmatched_rekordbox: m.unmatched_rekordbox.len(),
        unmatched_djay: m.unmatched_djay.len(),
        dormant: m.dormant.len(),
        playlists_paired: pls
            .iter()
            .filter(|p| {
                p.rekordbox
                    .as_ref()
                    .is_some_and(|id| rb.playlists.contains_key(id))
                    && p.djay
                        .as_ref()
                        .is_some_and(|id| dj.playlists.contains_key(id) && dj.listed(id))
            })
            .count(),
        files_hashed: hasher.hashed,
        notes,
        sample_unmatched_rekordbox: samples(&rb, &m.unmatched_rekordbox),
        sample_unmatched_djay: samples(&dj, &m.unmatched_djay),
        explanation: None,
        matched_by: m.pairs.iter().fold(BTreeMap::new(), |mut acc, p| {
            let k = serde_json::to_value(p.method)
                .ok()
                .and_then(|v| v.as_str().map(String::from))
                .unwrap_or_default();
            *acc.entry(k).or_insert(0) += 1;
            acc
        }),
        suggestion_list: m
            .suggestions
            .iter()
            .take(500)
            .map(|x| SuggestionView {
                rekordbox: x.rekordbox.clone(),
                djay: x.djay.clone(),
                rekordbox_label: label(&rb, &x.rekordbox),
                djay_label: label(&dj, &x.djay),
                reason: x.reason.clone(),
            })
            .collect(),
        matches: m,
    };
    let mut report = report;
    report.explanation = explain(&report);
    Ok(Scanned {
        rekordbox: rb,
        djay: dj,
        report,
        tracks,
        playlists: pls,
    })
}

/// Scan and compute a plan. The plan is stored and can be applied later by id.
pub fn plan(sess: &mut Session, options: SyncOptions) -> Result<(Plan, ScanReport)> {
    let mut options = options;
    if options.decisions.is_empty() {
        options.decisions = initial_decisions(sess)?;
    }
    let s = scan(sess)?;
    let baseline = sess.store.baseline()?;
    let caps: BTreeMap<Side, CapabilitySet> = [
        (Side::Rekordbox, sess.capabilities(&s.rekordbox)),
        (Side::Djay, sess.capabilities(&s.djay)),
    ]
    .into();
    let plan = plan_sync(&SyncInput {
        rekordbox: &s.rekordbox,
        djay: &s.djay,
        tracks: &s.tracks,
        playlists: &s.playlists,
        baseline: &baseline,
        capabilities: caps,
        options,
    });
    sess.store.save_sync_plan(&plan)?;
    sess.store.retire_conflicts_not_in(&plan)?;
    Ok((plan, s.report))
}

#[derive(Debug, Clone, Serialize)]
pub struct ApplyReport {
    pub plan_id: String,
    pub applied: Vec<String>,
    pub failed: Vec<(String, String)>,
    pub sides_written: Vec<String>,
    pub backups: Vec<String>,
    pub conflicts: usize,
    pub blocked: usize,
    pub baseline_entities: usize,
}

/// Apply a stored plan. If a library changed since the plan was made, the
/// comparison must still produce exactly the reviewed changes.
pub fn apply(sess: &mut Session, plan_id: &str) -> Result<ApplyReport> {
    apply_inner(sess, plan_id, false)
}

fn plan_fn(sess: &mut Session, options: SyncOptions) -> Result<(Plan, ScanReport)> {
    plan(sess, options)
}

fn apply_inner(sess: &mut Session, plan_id: &str, refreshed: bool) -> Result<ApplyReport> {
    sess.config.check_lock()?;
    let plan = sess
        .store
        .load_sync_plan(plan_id)?
        .ok_or_else(|| AppError::Blocked(format!("no stored sync plan {plan_id}")))?;
    if !plan.ops.is_empty() && !sess.config.writes_allowed() {
        return Err(AppError::Blocked(
            "Writing to rekordbox and djay is disabled in this configuration.".into(),
        ));
    }
    let rb = sess.read_side(Side::Rekordbox)?;
    let dj = sess.read_side(Side::Djay)?;
    let stale = [(Side::Rekordbox, &rb), (Side::Djay, &dj)]
        .iter()
        .any(|(side, s)| plan.source_revisions.get(side) != Some(&s.revision_digest));
    if stale {
        // A library changed after the comparison (djay touches its database
        // after quitting, for example). Compare again and write that: every
        // op still checks its own precondition before it changes anything.
        if refreshed {
            return Err(AppError::Blocked(
                "a library keeps changing while TwoLibrary writes; quit rekordbox and djay and try again".into(),
            ));
        }
        let opts = sess.config.sync_options();
        let (fresh, _) = plan_fn(sess, opts)?;
        if fresh.ops != plan.ops || fresh.conflicts != plan.conflicts {
            return Err(AppError::Blocked(
                "Your libraries changed after this preview was made. Review the updated changes, then press Sync again.".into(),
            ));
        }
        return apply_inner(sess, &fresh.plan_id, true);
    }
    for side in Side::BOTH {
        if plan.ops_for(side).next().is_some()
            && !matches!(sess.probe.is_running(dj_app(side)), Ok(false))
        {
            return Err(AppError::Blocked(format!(
                "Quit {} before syncing. Nothing was written.",
                side.display_name()
            )));
        }
    }
    let mut tracks = sess.store.track_mappings()?;
    let mut playlists = sess.store.playlist_mappings()?;
    let mut failed: BTreeMap<String, String> = BTreeMap::new();
    let mut applied = Vec::new();
    let mut sides_written = Vec::new();
    let mut backups = Vec::new();
    // Each side commits independently; cross-app writes are not atomic.
    for side in [Side::Rekordbox, Side::Djay] {
        let ops: Vec<_> = plan.ops_for(side).cloned().collect();
        if ops.is_empty() {
            continue;
        }
        let snap = if side == Side::Rekordbox { &rb } else { &dj };
        let caps = sess.capabilities(snap);
        let backup_root = sess.paths.backups(side.as_str());
        let journal_dir = sess.paths.journal_dir();
        std::fs::create_dir_all(&backup_root)?;
        #[allow(clippy::type_complexity)]
        let result: std::result::Result<
            (
                Option<String>,
                BTreeMap<uuid::Uuid, String>,
                BTreeMap<uuid::Uuid, String>,
                Vec<(String, String)>,
            ),
            String,
        > = match side {
            Side::Rekordbox => {
                let db = sess.config.rekordbox_db_or_err()?.to_path_buf();
                let key = sess.rb_key(&db)?;
                twolibrary_rekordbox::writer::apply_ops(
                    &twolibrary_rekordbox::writer::RbWriteSetup {
                        db_path: &db,
                        key: key.as_ref(),
                        probe: sess.probe.as_ref(),
                        backup_root: &backup_root,
                        journal_dir: &journal_dir,
                        plan_id: &plan.plan_id,
                        capabilities: &caps,
                    },
                    &ops,
                )
                .map(|j| {
                    (
                        Some(j.backup.dir.to_string_lossy().into_owned()),
                        BTreeMap::new(),
                        BTreeMap::new(),
                        vec![],
                    )
                })
                .map_err(|e| e.to_string())
            }
            Side::Djay => {
                let db = sess.config.djay_db_or_err()?.to_path_buf();
                twolibrary_djay::writer::apply_ops(
                    &twolibrary_djay::writer::DjayWriteSetup {
                        db_path: &db,
                        probe: sess.probe.as_ref(),
                        backup_root: &backup_root,
                        journal_dir: &journal_dir,
                        plan_id: &plan.plan_id,
                        capabilities: &caps,
                    },
                    &ops,
                )
                .map(|a| {
                    (
                        a.journal
                            .map(|j| j.backup.dir.to_string_lossy().into_owned()),
                        a.created,
                        a.registered,
                        a.skipped,
                    )
                })
                .map_err(|e| e.to_string())
            }
        };
        match result {
            Ok((backup, created, registered, skipped)) => {
                let mut statuses: Vec<(&str, &str, Option<&str>)> = Vec::with_capacity(ops.len());
                for op in &ops {
                    if let Some((_, why)) = skipped.iter().find(|(id, _)| *id == op.op_id) {
                        statuses.push((op.op_id.as_str(), "failed", Some(why.as_str())));
                        failed.insert(op.op_id.clone(), why.clone());
                        continue;
                    }
                    statuses.push((op.op_id.as_str(), "verified", None));
                    applied.push(op.op_id.clone());
                }
                sess.store.set_op_statuses(&plan.plan_id, &statuses)?;
                for (canonical, native) in created {
                    record_created(&mut playlists, canonical, side, native);
                }
                if !registered.is_empty() {
                    record_registered_tracks(&mut tracks, &plan, side, &registered);
                }
                if let Some(b) = backup {
                    sides_written.push(side.as_str().to_string());
                    backups.push(b);
                }
            }
            Err(e) => {
                let statuses: Vec<(&str, &str, Option<&str>)> = ops
                    .iter()
                    .map(|op| (op.op_id.as_str(), "failed", Some(e.as_str())))
                    .collect();
                sess.store.set_op_statuses(&plan.plan_id, &statuses)?;
                for op in &ops {
                    failed.insert(op.op_id.clone(), e.clone());
                }
                sess.store.journal(
                    "sync.side_failed",
                    &serde_json::json!({"plan": plan.plan_id, "side": side.as_str(), "error": e}),
                )?;
            }
        }
    }
    sess.store.save_track_mappings(&tracks)?;
    sess.store.save_playlist_mappings(&playlists)?;
    // Re-read and advance baselines for verified entities only.
    let rb_after = sess.read_side(Side::Rekordbox)?;
    let dj_after = sess.read_side(Side::Djay)?;
    let failed_ids: BTreeSet<String> = failed.keys().cloned().collect();
    let op_labels: BTreeMap<&str, String> = plan
        .ops
        .iter()
        .map(|o| (o.op_id.as_str(), o.display_summary()))
        .collect();
    let old = sess.store.baseline()?;
    let new = advance_baseline(
        &old,
        &tracks,
        &playlists,
        &rb_after,
        &dj_after,
        &plan,
        &failed_ids,
    );
    let entities = new.cues.len() + new.playlists.len();
    sess.store.save_baseline(&new)?;
    // Pairs that are part of a verified baseline are verified.
    let verified: Vec<TrackMapping> = tracks
        .iter()
        .filter(|m| new.cues.contains_key(&m.canonical_id))
        .map(|m| TrackMapping {
            verified: true,
            ..m.clone()
        })
        .collect();
    sess.store.save_track_mappings(&verified)?;
    sess.store.set_plan_status(
        &plan.plan_id,
        if failed.is_empty() {
            "applied"
        } else {
            "partial"
        },
    )?;
    let report = ApplyReport {
        plan_id: plan.plan_id.clone(),
        applied,
        failed: failed
            .into_iter()
            .map(|(id, why)| {
                let name = op_labels.get(id.as_str()).cloned().unwrap_or(id);
                (name, why)
            })
            .collect(),
        sides_written,
        backups,
        conflicts: plan.conflicts.len(),
        blocked: plan.blocked.len(),
        baseline_entities: entities,
    };
    sess.store.journal("sync.apply", &report)?;
    Ok(report)
}

/// Write a derived rekordbox.xml from one side's current library to `out`.
pub fn export_xml(sess: &Session, from: Side, out: &Path) -> Result<usize> {
    let snap = sess.read_side(from)?;
    let x = twolibrary_rekordbox::xml::write_xml(
        &snap,
        &twolibrary_rekordbox::xml::XmlOptions {
            smart_as_static: false,
            product_version: env!("CARGO_PKG_VERSION").into(),
        },
    );
    // Self-check with the strict reader before writing.
    let lib =
        twolibrary_rekordbox::xml::read_xml(&x).map_err(|e| AppError::Blocked(e.to_string()))?;
    twolibrary_platform::fsio::atomic_write(out, x.as_bytes())?;
    Ok(lib.tracks.len())
}

const DECISIONS: &str = "initial_decisions";

/// Choices made one by one for differences found at the first comparison.
fn initial_decisions(sess: &Session) -> Result<BTreeMap<String, Side>> {
    Ok(sess.store.get_setting(DECISIONS)?.unwrap_or_default())
}

/// Resolve a stored conflict by keeping one app's version.
pub fn resolve_conflict(sess: &mut Session, conflict_id: &str, keep: Side) -> Result<()> {
    resolve_conflicts(sess, &[(conflict_id.to_string(), keep)])
}

/// Resolve stored conflicts, each by keeping one app's version. Nothing is
/// written to a vendor database here; the next plan carries the choice out.
///
/// * First-comparison differences (`initial`) are remembered as decisions
///   that the planner applies like an initial source for that one entity.
/// * Later conflicts rebase the entity's baseline so that the next plan sees
///   the kept side as the changed one and propagates it.
pub fn resolve_conflicts(sess: &mut Session, choices: &[(String, Side)]) -> Result<()> {
    let open: BTreeMap<String, twolibrary_state::StoredConflict> = sess
        .store
        .open_conflicts()?
        .into_iter()
        .map(|c| (c.conflict.conflict_id.clone(), c))
        .collect();
    for (id, _) in choices {
        if !open.contains_key(id) {
            return Err(AppError::Blocked(format!("no open conflict {id}")));
        }
    }
    let mut decisions = initial_decisions(sess)?;
    let later: Vec<(&twolibrary_state::StoredConflict, Side)> = choices
        .iter()
        .filter_map(|(id, keep)| {
            let c = &open[id];
            if c.conflict.initial {
                decisions.insert(id.clone(), *keep);
                None
            } else {
                Some((c, *keep))
            }
        })
        .collect();
    sess.store.set_setting(DECISIONS, &decisions)?;
    if !later.is_empty() {
        let rb = sess.read_side(Side::Rekordbox)?;
        let dj = sess.read_side(Side::Djay)?;
        let tracks = sess.store.track_mappings()?;
        let mut playlists = sess.store.playlist_mappings()?;
        let mut base = sess.store.baseline()?;
        let empty = Plan {
            plan_id: String::new(),
            direction: Default::default(),
            source_revisions: Default::default(),
            ops: vec![],
            conflicts: vec![],
            blocked: vec![],
            held: vec![],
            notes: vec![],
        };
        let fresh = advance_baseline(
            &base,
            &tracks,
            &playlists,
            &rb,
            &dj,
            &empty,
            &BTreeSet::new(),
        );
        for (c, keep) in &later {
            rebase(
                &c.conflict.entity,
                *keep,
                &rb,
                &dj,
                &tracks,
                &mut playlists,
                &mut base,
                &fresh,
            )?;
        }
        sess.store.save_playlist_mappings(&playlists)?;
        sess.store.save_baseline(&base)?;
    }
    for (id, keep) in choices {
        sess.store
            .resolve_conflict(id, &format!("keep {}", keep.as_str()))?;
        sess.store.journal(
            "conflict.resolved",
            &serde_json::json!({"conflict": id, "keep": keep.as_str()}),
        )?;
    }
    Ok(())
}

/// Rebase one entity's baseline so that `keep`'s current version wins.
#[allow(clippy::too_many_arguments)]
fn rebase(
    entity: &twolibrary_core::plan::EntityRef,
    keep: Side,
    rb: &twolibrary_core::model::LibrarySnapshot,
    dj: &twolibrary_core::model::LibrarySnapshot,
    tracks: &[twolibrary_core::matching::TrackMapping],
    playlists: &mut [twolibrary_core::sync::PlaylistMapping],
    base: &mut twolibrary_core::sync::Baseline,
    fresh: &twolibrary_core::sync::Baseline,
) -> Result<()> {
    use twolibrary_core::plan::EntityRef;
    let other = keep.other();
    let initial = || {
        AppError::Blocked("this difference predates the first sync; plan with --initial-cues/--initial-playlists to choose a source".into())
    };
    match entity {
        EntityRef::TrackCue { track, slot } => {
            let b = base.cues.get_mut(track).ok_or_else(initial)?;
            let m = tracks
                .iter()
                .find(|m| m.canonical_id == *track)
                .ok_or_else(|| AppError::Blocked("track mapping missing".into()))?;
            let (osnap, oid) = if other == Side::Rekordbox {
                (rb, m.rekordbox.as_ref())
            } else {
                (dj, m.djay.as_ref())
            };
            let ocur = oid
                .and_then(|id| osnap.cues.get(id))
                .and_then(|l| l.iter().find(|x| &x.key() == slot))
                .cloned();
            for side in [keep, other] {
                let list = if side == Side::Rekordbox {
                    &mut b.rekordbox
                } else {
                    &mut b.djay
                };
                list.retain(|x| &x.key() != slot);
                if let Some(v) = &ocur {
                    list.push(v.clone());
                }
            }
        }
        EntityRef::Playlist { playlist } | EntityRef::PlaylistEntries { playlist } => {
            let m = playlists
                .iter_mut()
                .find(|m| m.canonical_id == *playlist)
                .ok_or_else(|| AppError::Blocked("playlist mapping missing".into()))?;
            let osnap = if other == Side::Rekordbox { rb } else { dj };
            let other_exists = m
                .native(other)
                .is_some_and(|id| osnap.playlists.contains_key(id));
            let f = fresh.playlists.get(playlist).cloned().unwrap_or_default();
            let ostate = if other == Side::Rekordbox {
                f.rekordbox.clone()
            } else {
                f.djay.clone()
            };
            let b = base.playlists.get_mut(playlist).ok_or_else(initial)?;
            if !other_exists {
                // Deleted in `other`, kept in `keep`: forget the deleted copy so
                // the next plan recreates it (when creation is enabled).
                match other {
                    Side::Rekordbox => m.rekordbox = None,
                    Side::Djay => m.djay = None,
                }
                match other {
                    Side::Rekordbox => b.rekordbox = None,
                    Side::Djay => b.djay = None,
                }
            } else {
                // Both sides' baselines become the other side's current state:
                // `other` looks unchanged, `keep` looks changed.
                b.rekordbox = ostate.clone();
                b.djay = ostate;
            }
        }
        EntityRef::Track { .. } => {
            return Err(AppError::Blocked(
                "track-level conflicts are resolved per cue slot".into(),
            ))
        }
    }
    Ok(())
}

//! The sync engine: three-way comparison of both libraries against the last
//! verified baseline, producing a [`Plan`].
//!
//! Rules enforced here:
//! * a change is "a side differs from its own baseline", compared exactly in
//!   that side's native representation — never by wall clock;
//! * one-sided changes propagate, equal changes converge, different changes on
//!   both sides are [`Conflict`]s, delete-versus-edit is a conflict;
//! * deletions are derived only from a [`Availability::Complete`] snapshot;
//! * initial reconciliation never deletes and never picks a winner unless the
//!   user selected an initial source for that domain;
//! * an operation whose capability is not validated for the target build is
//!   reported as [`Blocked`], not dropped, and does not hold back unrelated ops.

use crate::compat::{Capability, CapabilitySet};
use crate::cue::{index_cues, Cue, CueKind, CueSlotKey, CROSS_APP_TOLERANCE_US};
use crate::matching::TrackMapping;
use crate::model::{Availability, LibrarySnapshot, Playlist, PlaylistKind, Side};
use crate::plan::{Action, Blocked, Conflict, CueChange, Direction, EntityRef, Op, Plan};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistMapping {
    pub canonical_id: Uuid,
    pub rekordbox: Option<String>,
    pub djay: Option<String>,
    /// Paired automatically by unique path and not yet confirmed by the user.
    pub confirmed: bool,
}

impl PlaylistMapping {
    pub fn native(&self, side: Side) -> Option<&str> {
        match side {
            Side::Rekordbox => self.rekordbox.as_deref(),
            Side::Djay => self.djay.as_deref(),
        }
    }
    fn set_native(&mut self, side: Side, id: Option<String>) {
        match side {
            Side::Rekordbox => self.rekordbox = id,
            Side::Djay => self.djay = id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "t", content = "v", rename_all = "snake_case")]
pub enum EntryRef {
    Track(Uuid),
    /// A track that exists only in this side's library.
    Unmapped(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", content = "v", rename_all = "snake_case")]
pub enum ParentRef {
    Root,
    Playlist(Uuid),
    Unmapped(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistState {
    pub name: String,
    pub parent: ParentRef,
    pub kind: PlaylistKind,
    pub entries: Vec<EntryRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CueBaseline {
    pub rekordbox: Vec<Cue>,
    pub djay: Vec<Cue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PlaylistBaseline {
    pub rekordbox: Option<PlaylistState>,
    pub djay: Option<PlaylistState>,
}

impl PlaylistBaseline {
    fn side(&self, s: Side) -> Option<&PlaylistState> {
        match s {
            Side::Rekordbox => self.rekordbox.as_ref(),
            Side::Djay => self.djay.as_ref(),
        }
    }
}

impl CueBaseline {
    fn side(&self, s: Side) -> &Vec<Cue> {
        match s {
            Side::Rekordbox => &self.rekordbox,
            Side::Djay => &self.djay,
        }
    }
    fn side_mut(&mut self, s: Side) -> &mut Vec<Cue> {
        match s {
            Side::Rekordbox => &mut self.rekordbox,
            Side::Djay => &mut self.djay,
        }
    }
}

/// Last verified reconciled state per entity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Baseline {
    pub cues: BTreeMap<Uuid, CueBaseline>,
    pub playlists: BTreeMap<Uuid, PlaylistBaseline>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncOptions {
    pub direction: Direction,
    /// Source for cue slots that differ at initial reconciliation.
    pub initial_source_cues: Option<Side>,
    /// Source for playlists that differ at initial reconciliation.
    pub initial_source_playlists: Option<Side>,
    pub excluded_playlists: BTreeSet<Uuid>,
    /// Create playlists that exist on one side only.
    pub create_missing_playlists: bool,
    /// Direction for playlists; `None` uses `direction` (which then applies
    /// to cues only when this is set).
    #[serde(default)]
    pub playlist_direction: Option<Direction>,
    /// At initial reconciliation without a playlist source, combine the
    /// entries of both apps instead of asking.
    #[serde(default)]
    pub merge_playlists: bool,
    /// Per-conflict choices for initial-reconciliation conflicts, by
    /// conflict id (see [`conflict_id`]).
    #[serde(default)]
    pub decisions: BTreeMap<String, Side>,
}

/// Id of a conflict: stable for the same entity and the same difference.
pub fn conflict_id(entity: &EntityRef, description: &str) -> String {
    crate::digest::json_digest(&(entity, description))[..12].to_string()
}

/// Name a playlist is given in an app that cannot hold its folders.
pub const FOLDER_SEPARATOR: &str = " ▸ ";

pub struct SyncInput<'a> {
    pub rekordbox: &'a LibrarySnapshot,
    pub djay: &'a LibrarySnapshot,
    pub tracks: &'a [TrackMapping],
    pub playlists: &'a [PlaylistMapping],
    pub baseline: &'a Baseline,
    pub capabilities: BTreeMap<Side, CapabilitySet>,
    pub options: SyncOptions,
}

impl<'a> SyncInput<'a> {
    fn snap(&self, s: Side) -> &'a LibrarySnapshot {
        match s {
            Side::Rekordbox => self.rekordbox,
            Side::Djay => self.djay,
        }
    }
}

/// Pair playlists between the two libraries. Existing mappings are kept;
/// remaining playlists are paired only when their full name path *and* kind
/// are unique on both sides. Everything else gets a one-sided mapping.
pub fn pair_playlists(
    rb: &LibrarySnapshot,
    dj: &LibrarySnapshot,
    existing: &[PlaylistMapping],
) -> (Vec<PlaylistMapping>, Vec<String>) {
    let mut out: Vec<PlaylistMapping> = Vec::new();
    let mut notes = Vec::new();
    let mut used: BTreeMap<Side, BTreeSet<String>> = BTreeMap::new();
    for m in existing {
        for s in Side::BOTH {
            if let Some(id) = m.native(s) {
                used.entry(s).or_default().insert(id.to_string());
            }
        }
        out.push(m.clone());
    }
    let by_path = |snap: &LibrarySnapshot, side: Side, used: &BTreeMap<Side, BTreeSet<String>>| {
        let mut map: BTreeMap<(Vec<String>, bool), Vec<String>> = BTreeMap::new();
        for p in snap.playlists.values() {
            if used.get(&side).is_some_and(|u| u.contains(&p.native_id)) {
                continue;
            }
            let path = snap.playlist_path(&p.native_id);
            map.entry((path, p.kind == PlaylistKind::Folder))
                .or_default()
                .push(p.native_id.clone());
        }
        map
    };
    let rbp = by_path(rb, Side::Rekordbox, &used);
    let djp = by_path(dj, Side::Djay, &used);
    let mut paired_dj = BTreeSet::new();
    for (key, rids) in &rbp {
        match djp.get(key) {
            Some(dids) if rids.len() == 1 && dids.len() == 1 => {
                out.push(PlaylistMapping {
                    canonical_id: Uuid::new_v4(),
                    rekordbox: Some(rids[0].clone()),
                    djay: Some(dids[0].clone()),
                    confirmed: false,
                });
                paired_dj.insert(dids[0].clone());
                notes.push(format!(
                    "paired playlist {:?} by path (confirm in preview)",
                    key.0.join(" / ")
                ));
            }
            Some(dids) => {
                notes.push(format!(
                    "playlist path {:?} is not unique ({} in rekordbox, {} in djay); left unpaired",
                    key.0.join(" / "),
                    rids.len(),
                    dids.len()
                ));
                for r in rids {
                    out.push(PlaylistMapping {
                        canonical_id: Uuid::new_v4(),
                        rekordbox: Some(r.clone()),
                        djay: None,
                        confirmed: false,
                    });
                }
                for d in dids {
                    paired_dj.insert(d.clone());
                    out.push(PlaylistMapping {
                        canonical_id: Uuid::new_v4(),
                        rekordbox: None,
                        djay: Some(d.clone()),
                        confirmed: false,
                    });
                }
            }
            None => {
                for r in rids {
                    out.push(PlaylistMapping {
                        canonical_id: Uuid::new_v4(),
                        rekordbox: Some(r.clone()),
                        djay: None,
                        confirmed: false,
                    });
                }
            }
        }
    }
    for dids in djp.values() {
        for d in dids {
            if !paired_dj.contains(d) {
                out.push(PlaylistMapping {
                    canonical_id: Uuid::new_v4(),
                    rekordbox: None,
                    djay: Some(d.clone()),
                    confirmed: false,
                });
            }
        }
    }
    (out, notes)
}

struct Ctx<'a> {
    input: &'a SyncInput<'a>,
    track_canon: BTreeMap<Side, HashMap<String, Uuid>>,
    track_native: BTreeMap<Side, HashMap<Uuid, String>>,
    pl_canon: BTreeMap<Side, HashMap<String, Uuid>>,
    pl_native: BTreeMap<Side, HashMap<Uuid, String>>,
    /// Canonical tracks present in both libraries (including local tracks
    /// scheduled for registration into djay in this plan). Playlists are
    /// compared and written over these; tracks one app lacks stay where they are.
    shared: HashSet<Uuid>,
    /// Target native track IDs scheduled for `Action::RegisterTrack` in this
    /// plan (both newly imported local tracks and materialized `mediaItems`).
    pending_tracks: BTreeSet<String>,
    /// Newly-imported `(canonical, rb_native_id, dj_native_id)` pairs so
    /// `plan_cues` can also sync their hot cues in the same pass.
    pending_new_pairs: Vec<(Uuid, String, String)>,
    /// Playlists that may be read but not changed in one app, with why.
    readonly: HashMap<(Side, Uuid), String>,
    plan: Plan,
    counter: usize,
}

impl<'a> Ctx<'a> {
    fn next_id(&mut self, side: Side) -> String {
        self.counter += 1;
        format!("{}-{:04}", side.as_str(), self.counter)
    }

    fn caps(&self, side: Side) -> CapabilitySet {
        self.input
            .capabilities
            .get(&side)
            .cloned()
            .unwrap_or_default()
    }

    fn project(&self, side: Side, p: &Playlist) -> PlaylistState {
        let canon = &self.track_canon[&side];
        let plc = &self.pl_canon[&side];
        PlaylistState {
            name: p.name.clone(),
            parent: match &p.parent_native_id {
                None => ParentRef::Root,
                Some(id) => plc
                    .get(id)
                    .map(|c| ParentRef::Playlist(*c))
                    .unwrap_or(ParentRef::Unmapped(id.clone())),
            },
            kind: p.kind,
            entries: p
                .entries
                .iter()
                .filter_map(|e| canon.get(&e.track_native_id))
                .filter(|c| self.shared.contains(c))
                .map(|c| EntryRef::Track(*c))
                .collect(),
        }
    }

    /// Native entries for `target`: `want` (shared tracks) in order, with the
    /// target's own tracks that the other app lacks kept where they were.
    fn merge_native(&self, target: Side, want: &[EntryRef], cur: &Playlist) -> Vec<String> {
        let canon = &self.track_canon[&target];
        let native = &self.track_native[&target];
        let mut kept: Vec<(usize, String)> = Vec::new();
        let mut seen = 0;
        for e in &cur.entries {
            match canon.get(&e.track_native_id) {
                Some(c) if self.shared.contains(c) => seen += 1,
                _ => kept.push((seen, e.track_native_id.clone())),
            }
        }
        let mut out = Vec::with_capacity(want.len() + kept.len());
        let mut k = kept.iter().peekable();
        for (i, w) in want.iter().enumerate() {
            while let Some((_, n)) = k.next_if(|(pos, _)| *pos <= i) {
                out.push(n.clone());
            }
            if let EntryRef::Track(c) = w {
                if let Some(n) = native.get(c) {
                    out.push(n.clone());
                }
            }
        }
        out.extend(k.map(|(_, n)| n.clone()));
        out
    }

    /// The name a playlist from `from` should have in `target`: its folder
    /// path when `target` holds it at the top level because the folders
    /// could not be created there.
    fn name_in(&self, target: Side, from: Side, p: &Playlist) -> String {
        let flattened = match &p.parent_native_id {
            None => false,
            Some(parent) => self.pl_canon[&from]
                .get(parent)
                .is_none_or(|pc| !self.pl_native[&target].contains_key(pc)),
        };
        if flattened {
            self.input
                .snap(from)
                .playlist_path(&p.native_id)
                .join(FOLDER_SEPARATOR)
        } else {
            p.name.clone()
        }
    }

    /// The user's choice for an initial conflict, if made.
    fn decision(&self, entity: &EntityRef, description: &str) -> Option<Side> {
        self.input
            .options
            .decisions
            .get(&conflict_id(entity, description))
            .copied()
    }

    /// Translate canonical entries to target native track ids.
    fn entries_to_native(&self, target: Side, entries: &[EntryRef]) -> Result<Vec<String>, usize> {
        let map = &self.track_native[&target];
        let mut out = Vec::with_capacity(entries.len());
        let mut missing = 0;
        for e in entries {
            match e {
                EntryRef::Track(c) => match map.get(c) {
                    Some(n) => out.push(n.clone()),
                    None => missing += 1,
                },
                EntryRef::Unmapped(_) => missing += 1,
            }
        }
        if missing > 0 {
            Err(missing)
        } else {
            Ok(out)
        }
    }

    fn parent_to_native(&self, target: Side, parent: &ParentRef) -> Result<Option<String>, ()> {
        match parent {
            ParentRef::Root => Ok(None),
            ParentRef::Playlist(c) => self.pl_native[&target].get(c).cloned().map(Some).ok_or(()),
            ParentRef::Unmapped(_) => Err(()),
        }
    }

    fn op_label(&self, action: &Action, entity: &EntityRef) -> String {
        match action {
            Action::RegisterTrack { .. } => action.summary(),
            Action::UpdateCues { changes, .. } => {
                let parts: Vec<String> = changes
                    .iter()
                    .map(|c| match (&c.before, &c.after) {
                        (None, Some(_)) => format!("add {}", c.key),
                        (Some(_), None) => format!("remove {}", c.key),
                        _ => format!("update {}", c.key),
                    })
                    .collect();
                let track = match entity {
                    EntityRef::Track { track } | EntityRef::TrackCue { track, .. } => {
                        self.label(&EntityRef::Track { track: *track })
                    }
                    _ => self.label(entity),
                };
                format!("{track} · {}", parts.join(", "))
            }
            Action::SetPlaylistEntries {
                expected, desired, ..
            } => {
                let name = match entity {
                    EntityRef::Playlist { playlist } | EntityRef::PlaylistEntries { playlist } => {
                        self.label(&EntityRef::Playlist {
                            playlist: *playlist,
                        })
                    }
                    _ => self.label(entity),
                };
                format!("{name} · {} → {} tracks", expected.len(), desired.len())
            }
            Action::CreatePlaylist {
                name,
                entries,
                kind,
                ..
            } => {
                if *kind == PlaylistKind::Folder {
                    format!("Create folder “{name}”")
                } else {
                    format!("Create “{name}” · {} tracks", entries.len())
                }
            }
            Action::RepairPlaylist {
                expected_name,
                expected_entries,
                ..
            } => format!(
                "Reconnect “{expected_name}” in djay Pro · {} tracks",
                expected_entries.len()
            ),
            Action::RenamePlaylist {
                expected, desired, ..
            } => format!("Rename “{expected}” → “{desired}”"),
            Action::MovePlaylist { .. } => format!("Move “{}”", self.label(entity)),
            Action::DeletePlaylist { expected_name, .. } => {
                format!("Delete “{expected_name}”")
            }
        }
    }

    fn push_op(
        &mut self,
        target: Side,
        requires: Vec<Capability>,
        action: Action,
        reason: String,
        entity: EntityRef,
    ) {
        let from = target.other();
        let label = self.op_label(&action, &entity);
        let direction_ok = match &action {
            Action::RegisterTrack {
                materialize_only, ..
            } => {
                let cdir = self.input.options.direction;
                let pdir = self.input.options.playlist_direction.unwrap_or(cdir);
                cdir.allows_from(from)
                    || pdir.allows_from(from)
                    || (*materialize_only && pdir != Direction::Off)
            }
            Action::RepairPlaylist { .. } => {
                let pdir = self
                    .input
                    .options
                    .playlist_direction
                    .unwrap_or(self.input.options.direction);
                pdir != Direction::Off
            }
            _ => {
                let direction = match entity {
                    EntityRef::Playlist { .. } | EntityRef::PlaylistEntries { .. } => self
                        .input
                        .options
                        .playlist_direction
                        .unwrap_or(self.input.options.direction),
                    _ => self.input.options.direction,
                };
                direction.allows_from(from)
            }
        };
        if !direction_ok {
            self.plan.held.push(Blocked {
                entity,
                target,
                reason: format!("sync direction excludes {} -> {}", from, target),
                missing: vec![],
                summary: label,
            });
            return;
        }
        let pl = match &entity {
            EntityRef::Playlist { playlist } | EntityRef::PlaylistEntries { playlist } => {
                Some(*playlist)
            }
            _ => None,
        };
        if let Some(why) = pl.and_then(|c| self.readonly.get(&(target, c))) {
            self.plan.blocked.push(Blocked {
                entity,
                target,
                reason: format!(
                    "this playlist can't be changed in {} ({why})",
                    target.display_name()
                ),
                missing: vec![],
                summary: label,
            });
            return;
        }
        let caps = self.caps(target);
        let missing: Vec<Capability> = requires
            .iter()
            .copied()
            .filter(|c| !caps.contains(c))
            .collect();
        if !missing.is_empty() {
            let things: Vec<&str> = missing.iter().map(|c| capability_words(*c)).collect();
            self.plan.blocked.push(Blocked {
                entity,
                target,
                reason: format!(
                    "{} can't receive {} yet; they stay in {}",
                    target.display_name(),
                    things.join(" or "),
                    target.other().display_name()
                ),
                missing,
                summary: label,
            });
            return;
        }
        let op_id = self.next_id(target);
        self.plan.ops.push(Op {
            op_id,
            target,
            requires,
            action,
            depends_on: vec![],
            reason,
            label,
        });
    }

    fn conflict(
        &mut self,
        entity: EntityRef,
        description: String,
        base: serde_json::Value,
        rb: serde_json::Value,
        dj: serde_json::Value,
    ) {
        self.push_conflict(entity, description, base, rb, dj, false);
    }

    /// A difference found at the first comparison of an entity (no baseline).
    fn initial_conflict(
        &mut self,
        entity: EntityRef,
        description: String,
        rb: serde_json::Value,
        dj: serde_json::Value,
    ) {
        self.push_conflict(entity, description, serde_json::Value::Null, rb, dj, true);
    }

    fn push_conflict(
        &mut self,
        entity: EntityRef,
        description: String,
        base: serde_json::Value,
        rb: serde_json::Value,
        dj: serde_json::Value,
        initial: bool,
    ) {
        let id = conflict_id(&entity, &description);
        let label = self.label(&entity);
        let rekordbox_text = describe_value(&entity, &rb);
        let djay_text = describe_value(&entity, &dj);
        self.plan.conflicts.push(Conflict {
            conflict_id: id,
            entity,
            description,
            base,
            rekordbox: rb,
            djay: dj,
            initial,
            label,
            rekordbox_text,
            djay_text,
        });
    }

    /// What a person would call the thing in conflict.
    fn label(&self, entity: &EntityRef) -> String {
        let track = |c: &Uuid| -> String {
            for s in Side::BOTH {
                if let Some(t) = self.track_native[&s]
                    .get(c)
                    .and_then(|n| self.input.snap(s).tracks.get(n))
                {
                    let title = t.title.clone().unwrap_or_else(|| "Untitled".into());
                    return match &t.artist {
                        Some(a) if !a.is_empty() => format!("{a} – {title}"),
                        _ => title,
                    };
                }
            }
            "Unknown track".into()
        };
        let playlist = |c: &Uuid| -> String {
            for s in Side::BOTH {
                if let Some(n) = self.pl_native[&s].get(c) {
                    return self.input.snap(s).playlist_path(n).join(" / ");
                }
            }
            "Unknown playlist".into()
        };
        match entity {
            EntityRef::TrackCue { track: t, slot } => format!("{} · {slot}", track(t)),
            EntityRef::Track { track: t } => track(t),
            EntityRef::Playlist { playlist: p } => playlist(p),
            EntityRef::PlaylistEntries { playlist: p } => format!("{} · tracks", playlist(p)),
        }
    }
}

fn neutral(c: &Cue) -> Cue {
    Cue {
        source_key: None,
        native: Default::default(),
        ..c.clone()
    }
}

fn cue_caps(c: &Cue) -> Vec<Capability> {
    let mut v = vec![match c.kind {
        CueKind::HotCue | CueKind::HotLoop => Capability::WriteHotCues,
        CueKind::MemoryCue | CueKind::MemoryLoop => Capability::WriteMemoryCues,
    }];
    if c.kind.is_loop() {
        v.push(Capability::WriteLoops);
    }
    if c.label.as_deref().is_some_and(|l| !l.trim().is_empty()) {
        v.push(Capability::WriteCueLabels);
    }
    if c.color.is_some() {
        v.push(Capability::WriteCueColors);
    }
    v
}

fn equiv(a: Option<&Cue>, b: Option<&Cue>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => x.equivalent(y, CROSS_APP_TOLERANCE_US),
        _ => false,
    }
}

fn js<T: Serialize>(v: &T) -> serde_json::Value {
    serde_json::to_value(v).unwrap_or(serde_json::Value::Null)
}

pub fn plan_sync(input: &SyncInput) -> Plan {
    let mut ctx = Ctx {
        input,
        track_canon: BTreeMap::new(),
        track_native: BTreeMap::new(),
        pl_canon: BTreeMap::new(),
        pl_native: BTreeMap::new(),
        shared: input
            .tracks
            .iter()
            .filter(|m| m.rekordbox.is_some() && m.djay.is_some())
            .map(|m| m.canonical_id)
            .collect(),
        pending_tracks: BTreeSet::new(),
        pending_new_pairs: Vec::new(),
        readonly: HashMap::new(),
        plan: Plan {
            plan_id: String::new(),
            direction: input.options.direction,
            source_revisions: [
                (Side::Rekordbox, input.rekordbox.revision_digest.clone()),
                (Side::Djay, input.djay.revision_digest.clone()),
            ]
            .into(),
            ops: vec![],
            conflicts: vec![],
            blocked: vec![],
            held: vec![],
            notes: vec![],
        },
        counter: 0,
    };
    for s in Side::BOTH {
        ctx.track_canon.insert(s, HashMap::new());
        ctx.track_native.insert(s, HashMap::new());
        ctx.pl_canon.insert(s, HashMap::new());
        ctx.pl_native.insert(s, HashMap::new());
    }
    for m in input.tracks {
        if let Some(r) = &m.rekordbox {
            ctx.track_canon
                .get_mut(&Side::Rekordbox)
                .unwrap()
                .insert(r.clone(), m.canonical_id);
            ctx.track_native
                .get_mut(&Side::Rekordbox)
                .unwrap()
                .insert(m.canonical_id, r.clone());
        }
        if let Some(d) = &m.djay {
            ctx.track_canon
                .get_mut(&Side::Djay)
                .unwrap()
                .insert(d.clone(), m.canonical_id);
            ctx.track_native
                .get_mut(&Side::Djay)
                .unwrap()
                .insert(m.canonical_id, d.clone());
        }
    }
    for m in input.playlists {
        for s in Side::BOTH {
            if let Some(n) = m.native(s) {
                if input.snap(s).playlists.contains_key(n) {
                    ctx.pl_canon
                        .get_mut(&s)
                        .unwrap()
                        .insert(n.to_string(), m.canonical_id);
                    ctx.pl_native
                        .get_mut(&s)
                        .unwrap()
                        .insert(m.canonical_id, n.to_string());
                }
            }
        }
    }
    for s in Side::BOTH {
        if input.snap(s).availability == Availability::Unavailable {
            ctx.plan.notes.push(format!(
                "{} library is unavailable; nothing is planned",
                s.display_name()
            ));
            ctx.plan.seal();
            return ctx.plan;
        }
    }
    plan_register_djay_tracks(&mut ctx);
    plan_cues(&mut ctx);
    plan_playlists(&mut ctx);
    let mut plan = ctx.plan;
    plan.seal();
    plan
}

fn deterministic_uuid(tag: &str, key: &str) -> Uuid {
    let d = crate::digest::json_digest(&(tag, key));
    let mut bytes = [0u8; 16];
    for (i, slot) in bytes.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&d[i * 2..i * 2 + 2], 16).unwrap_or(0);
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

fn file_stem(path: &str) -> Option<String> {
    let name = path.rsplit(['/', '\\']).next()?;
    let stem = match name.rfind('.') {
        Some(i) if i > 0 => &name[..i],
        _ => name,
    };
    let s = stem.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// Plan `Action::RegisterTrack` ops for djay Pro:
/// 1. Materialize missing `mediaItems` rows for existing local djay tracks
///    referenced by playlists (fixes blank rows in djay Pro).
/// 2. Import unmatched local rekordbox tracks referenced by synced playlists
///    or carrying hot cues, and expose them to `plan_cues` and `plan_playlists`.
fn plan_register_djay_tracks(ctx: &mut Ctx) {
    if !ctx.caps(Side::Djay).contains(&Capability::RegisterTrack) {
        return;
    }
    let input = ctx.input;
    if input
        .djay
        .playlist_index
        .as_ref()
        .is_some_and(|i| i.problem.is_some())
    {
        return;
    }
    let cdir = input.options.direction;
    let pdir = input.options.playlist_direction.unwrap_or(cdir);
    let pl_to_djay = pdir.allows_from(Side::Rekordbox);
    let cue_to_djay = cdir.allows_from(Side::Rekordbox);
    let pl_active = pdir != Direction::Off;

    // 1. Repair invalid `mediaItems` TSAF tags (e.g. v0.6.0's `0x0b` artistUUIDs),
    //    link unbookmarked rekordbox-matched local tracks with `third-party:rekordbox:`,
    //    and materialize missing `mediaItems` rows for playlist tracks.
    if let Some(idx) = &input.djay.playlist_index {
        let mut needed: BTreeSet<String> = BTreeSet::new();
        // Always repair malformed `NSOrderedSet` tags unconditionally so djay Pro 6
        // cannot crash on launch.
        for did in &idx.repairable_media_items {
            needed.insert(did.clone());
        }
        // Link unbookmarked local tracks whenever they match a rekordbox track.
        for did in &idx.unlinked_local_tracks {
            let has_rb = ctx.track_canon[&Side::Djay]
                .get(did)
                .and_then(|c| ctx.track_native[&Side::Rekordbox].get(c))
                .is_some();
            if has_rb {
                needed.insert(did.clone());
            }
        }
        if pl_active && !idx.missing_media_items.is_empty() {
            for m in input.playlists {
                if input.options.excluded_playlists.contains(&m.canonical_id) {
                    continue;
                }
                if let Some(dp) = m.djay.as_ref().and_then(|id| input.djay.playlists.get(id)) {
                    if dp.kind == PlaylistKind::Static
                        && dp.is_writable()
                        && !idx.inconsistent.contains(&dp.native_id)
                    {
                        for e in &dp.entries {
                            if idx.missing_media_items.contains(&e.track_native_id) {
                                needed.insert(e.track_native_id.clone());
                            }
                        }
                    }
                }
                if pl_to_djay {
                    if let Some(rp) = m
                        .rekordbox
                        .as_ref()
                        .and_then(|id| input.rekordbox.playlists.get(id))
                    {
                        if rp.kind == PlaylistKind::Static {
                            for e in &rp.entries {
                                if let Some(c) =
                                    ctx.track_canon[&Side::Rekordbox].get(&e.track_native_id)
                                {
                                    if let Some(did) = ctx.track_native[&Side::Djay].get(c) {
                                        if idx.missing_media_items.contains(did) {
                                            needed.insert(did.clone());
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        for did in needed {
            let Some(dj_track) = input.djay.tracks.get(&did) else {
                continue;
            };
            let is_tag_repair = idx.repairable_media_items.contains(&did);
            if !is_tag_repair && (dj_track.deleted || dj_track.is_streaming) {
                continue;
            }
            let existing_canon = ctx.track_canon[&Side::Djay].get(&did).copied();
            let rid = existing_canon
                .and_then(|c| ctx.track_native[&Side::Rekordbox].get(&c))
                .cloned();
            let rb_track = rid.as_deref().and_then(|id| input.rekordbox.tracks.get(id));
            let local_path = dj_track
                .local_path
                .clone()
                .or_else(|| rb_track.and_then(|t| t.local_path.clone()));
            if !is_tag_repair && local_path.is_none() {
                continue;
            }
            let title = dj_track
                .title
                .clone()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    rb_track
                        .and_then(|t| t.title.clone())
                        .filter(|s| !s.trim().is_empty())
                })
                .or_else(|| local_path.as_deref().and_then(file_stem))
                .unwrap_or_else(|| "Untitled".into());
            let artist = dj_track
                .artist
                .clone()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    rb_track
                        .and_then(|t| t.artist.clone())
                        .filter(|s| !s.trim().is_empty())
                });
            let album = dj_track
                .album
                .clone()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    rb_track
                        .and_then(|t| t.album.clone())
                        .filter(|s| !s.trim().is_empty())
                });
            let duration_ms = dj_track
                .duration_ms
                .or_else(|| rb_track.and_then(|t| t.duration_ms));
            let canonical = existing_canon
                .unwrap_or_else(|| deterministic_uuid("twolibrary:djay:materialize", &did));
            let reason = if is_tag_repair || idx.unlinked_local_tracks.contains(&did) {
                "Repair track metadata format and link for djay Pro"
            } else {
                "Add collection entry so playlist tracks display in djay Pro"
            };
            let before = ctx.plan.ops.len();
            ctx.push_op(
                Side::Djay,
                vec![Capability::RegisterTrack],
                Action::RegisterTrack {
                    canonical,
                    source_native_id: rid,
                    target_native_id: did.clone(),
                    materialize_only: true,
                    title,
                    artist,
                    album,
                    duration_ms,
                    local_path,
                },
                reason.into(),
                EntityRef::Track { track: canonical },
            );
            if ctx.plan.ops.len() > before {
                ctx.pending_tracks.insert(did);
            }
        }
    }

    // 2. Import unmatched local rekordbox tracks into djay Pro.
    if !(pl_to_djay || cue_to_djay) {
        return;
    }
    let mut needed_rb: BTreeSet<String> = BTreeSet::new();
    if pl_to_djay {
        let idx = input.djay.playlist_index.as_ref();
        for m in input.playlists {
            if input.options.excluded_playlists.contains(&m.canonical_id) {
                continue;
            }
            let Some(rp) = m
                .rekordbox
                .as_ref()
                .and_then(|id| input.rekordbox.playlists.get(id))
            else {
                continue;
            };
            if rp.kind != PlaylistKind::Static {
                continue;
            }
            let dp = m.djay.as_ref().and_then(|id| input.djay.playlists.get(id));
            if let Some(d) = dp {
                if !d.is_writable()
                    || idx.is_some_and(|i| {
                        i.unlisted.contains(&d.native_id) || i.inconsistent.contains(&d.native_id)
                    })
                {
                    continue;
                }
                // If this is a first comparison where the user explicitly asked
                // djay to win playlists, don't import rekordbox-only tracks for it.
                if pdir == Direction::Both
                    && !input.baseline.playlists.contains_key(&m.canonical_id)
                    && input.options.initial_source_playlists == Some(Side::Djay)
                {
                    continue;
                }
            } else {
                let existed_in_djay = m.djay.is_some()
                    || input
                        .baseline
                        .playlists
                        .get(&m.canonical_id)
                        .is_some_and(|b| b.djay.is_some());
                if existed_in_djay || !input.options.create_missing_playlists {
                    continue;
                }
            }
            for e in &rp.entries {
                let already_shared = ctx.track_canon[&Side::Rekordbox]
                    .get(&e.track_native_id)
                    .is_some_and(|c| ctx.shared.contains(c));
                if !already_shared {
                    needed_rb.insert(e.track_native_id.clone());
                }
            }
        }
    }
    if cue_to_djay {
        for (rid, cues) in &input.rekordbox.cues {
            if !cues.iter().any(|c| c.kind.is_hot()) {
                continue;
            }
            let already_shared = ctx.track_canon[&Side::Rekordbox]
                .get(rid)
                .is_some_and(|c| ctx.shared.contains(c));
            if !already_shared {
                needed_rb.insert(rid.clone());
            }
        }
    }
    for rid in needed_rb {
        let Some(t) = input.rekordbox.tracks.get(&rid) else {
            continue;
        };
        if t.deleted || t.is_streaming {
            continue;
        }
        let Some(local_path) = t.local_path.as_deref() else {
            continue;
        };
        let canonical = ctx.track_canon[&Side::Rekordbox]
            .get(&rid)
            .copied()
            .unwrap_or_else(|| {
                deterministic_uuid(
                    "twolibrary:track",
                    &format!("{}:{rid}", input.rekordbox.source.instance_id),
                )
            });
        let path_key =
            crate::paths::compare_key(local_path, crate::paths::default_case_rule(local_path));
        let mut target_id =
            crate::digest::json_digest(&("twolibrary:djay:track", &path_key))[..32].to_string();
        if input.djay.tracks.contains_key(&target_id) || ctx.pending_tracks.contains(&target_id) {
            target_id = crate::digest::json_digest(&("twolibrary:djay:track:alt", &path_key, &rid))
                [..32]
                .to_string();
        }
        let title = t
            .title
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| file_stem(local_path))
            .unwrap_or_else(|| "Untitled".into());
        let artist = t.artist.clone().filter(|s| !s.trim().is_empty());
        let album = t.album.clone().filter(|s| !s.trim().is_empty());
        let before = ctx.plan.ops.len();
        ctx.push_op(
            Side::Djay,
            vec![Capability::RegisterTrack],
            Action::RegisterTrack {
                canonical,
                source_native_id: Some(rid.clone()),
                target_native_id: target_id.clone(),
                materialize_only: false,
                title,
                artist,
                album,
                duration_ms: t.duration_ms,
                local_path: Some(local_path.to_string()),
            },
            "Import local rekordbox track into djay Pro".into(),
            EntityRef::Track { track: canonical },
        );
        if ctx.plan.ops.len() > before {
            ctx.track_canon
                .get_mut(&Side::Rekordbox)
                .unwrap()
                .insert(rid.clone(), canonical);
            ctx.track_native
                .get_mut(&Side::Rekordbox)
                .unwrap()
                .insert(canonical, rid.clone());
            ctx.track_canon
                .get_mut(&Side::Djay)
                .unwrap()
                .insert(target_id.clone(), canonical);
            ctx.track_native
                .get_mut(&Side::Djay)
                .unwrap()
                .insert(canonical, target_id.clone());
            ctx.shared.insert(canonical);
            ctx.pending_tracks.insert(target_id.clone());
            ctx.pending_new_pairs.push((canonical, rid, target_id));
        }
    }
}

fn plan_cues(ctx: &mut Ctx) {
    let input = ctx.input;
    if input.options.direction == Direction::Off {
        return;
    }
    let one_way = input.options.direction.source_side();
    let mut pairs: Vec<(Uuid, String, String, bool)> = input
        .tracks
        .iter()
        .filter_map(|m| {
            let (Some(rid), Some(did)) = (&m.rekordbox, &m.djay) else {
                return None;
            };
            Some((m.canonical_id, rid.clone(), did.clone(), false))
        })
        .collect();
    for (c, rid, did) in &ctx.pending_new_pairs {
        pairs.push((*c, rid.clone(), did.clone(), true));
    }
    let empty_cues: Vec<Cue> = Vec::new();
    for (canonical_id, rid, did, is_new_djay) in pairs {
        let Some(rc) = input.rekordbox.cues.get(&rid) else {
            continue;
        };
        let dc = if is_new_djay {
            &empty_cues
        } else {
            let Some(c) = input.djay.cues.get(&did) else {
                continue;
            };
            c
        };
        let (Ok(ri), Ok(di)) = (index_cues(rc), index_cues(dc)) else {
            ctx.plan.notes.push(format!(
                "track {canonical_id} has two cues in one slot on one side; skipped"
            ));
            continue;
        };
        let base = input.baseline.cues.get(&canonical_id);
        let (bri, bdi) = match base {
            Some(b) => match (index_cues(&b.rekordbox), index_cues(&b.djay)) {
                (Ok(x), Ok(y)) => (Some(x), Some(y)),
                _ => (None, None),
            },
            None => (None, None),
        };
        let keys: BTreeSet<CueSlotKey> = ri
            .keys()
            .chain(di.keys())
            .chain(bri.iter().flat_map(|b| b.keys()))
            .chain(bdi.iter().flat_map(|b| b.keys()))
            .cloned()
            .collect();
        let mut changes: BTreeMap<Side, Vec<CueChange>> = BTreeMap::new();
        let mut push =
            |target: Side, key: &CueSlotKey, before: Option<&Cue>, after: Option<&Cue>| {
                changes.entry(target).or_default().push(CueChange {
                    key: key.clone(),
                    before: before.cloned(),
                    after: after.map(neutral),
                });
            };
        for k in &keys {
            let r = ri.get(k);
            let d = di.get(k);
            let entity = EntityRef::TrackCue {
                track: canonical_id,
                slot: k.clone(),
            };
            match (&bri, &bdi) {
                (Some(br), Some(bd)) => {
                    let rch = r != br.get(k);
                    let dch = d != bd.get(k);
                    // A cue disappearing from an incomplete snapshot is unknown, not deleted.
                    let r_del_unknown = rch
                        && r.is_none()
                        && input.rekordbox.availability != Availability::Complete;
                    let d_del_unknown =
                        dch && d.is_none() && input.djay.availability != Availability::Complete;
                    if r_del_unknown || d_del_unknown {
                        continue;
                    }
                    match (rch, dch) {
                        (false, false) => {}
                        (true, false) => {
                            if !equiv(r, d) {
                                push(Side::Djay, k, d, r);
                            }
                        }
                        (false, true) => {
                            if !equiv(r, d) {
                                push(Side::Rekordbox, k, r, d);
                            }
                        }
                        (true, true) => {
                            if !equiv(r, d) {
                                match one_way {
                                    Some(Side::Rekordbox) => push(Side::Djay, k, d, r),
                                    Some(Side::Djay) => push(Side::Rekordbox, k, r, d),
                                    None => {
                                        let what = match (r, d) {
                                            (None, Some(_)) | (Some(_), None) => {
                                                "deleted on one side and edited on the other"
                                            }
                                            _ => "edited differently in both apps",
                                        };
                                        ctx.conflict(
                                            entity,
                                            format!("{k} {what}"),
                                            js(&br.get(k)),
                                            js(&r),
                                            js(&d),
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
                _ => match (r, d) {
                    (Some(_), None) => push(Side::Djay, k, None, r),
                    (None, Some(_)) => push(Side::Rekordbox, k, None, d),
                    (Some(x), Some(y)) if !x.equivalent(y, CROSS_APP_TOLERANCE_US) => {
                        let desc = format!("{k} differs between the apps (initial reconciliation; choose a source)");
                        match one_way
                            .or(input.options.initial_source_cues)
                            .or_else(|| ctx.decision(&entity, &desc))
                        {
                            Some(Side::Rekordbox) => push(Side::Djay, k, d, r),
                            Some(Side::Djay) => push(Side::Rekordbox, k, r, d),
                            None => ctx.initial_conflict(entity, desc, js(&r), js(&d)),
                        }
                    }
                    _ => {}
                },
            }
        }
        for (target, list) in changes {
            let native = if target == Side::Rekordbox {
                rid.clone()
            } else {
                did.clone()
            };
            // Split by capability so that one unsupported cue does not hold
            // back the others.
            let caps = ctx.caps(target);
            let (ok, blocked): (Vec<CueChange>, Vec<CueChange>) = list.into_iter().partition(|c| {
                let need = c
                    .after
                    .as_ref()
                    .or(c.before.as_ref())
                    .map(cue_caps)
                    .unwrap_or_default();
                need.iter().all(|n| caps.contains(n))
            });
            for c in blocked {
                let need = c
                    .after
                    .as_ref()
                    .or(c.before.as_ref())
                    .map(cue_caps)
                    .unwrap_or_default();
                let action = Action::UpdateCues {
                    track_native_id: native.clone(),
                    canonical: canonical_id,
                    changes: vec![c.clone()],
                };
                ctx.push_op(
                    target,
                    need,
                    action,
                    "cue changed in the other app".into(),
                    EntityRef::TrackCue {
                        track: canonical_id,
                        slot: c.key,
                    },
                );
            }
            if !ok.is_empty() {
                let mut need: BTreeSet<Capability> = BTreeSet::new();
                for c in &ok {
                    need.extend(
                        c.after
                            .as_ref()
                            .or(c.before.as_ref())
                            .map(cue_caps)
                            .unwrap_or_default(),
                    );
                }
                let entity = EntityRef::Track {
                    track: canonical_id,
                };
                let action = Action::UpdateCues {
                    track_native_id: native.clone(),
                    canonical: canonical_id,
                    changes: ok,
                };
                ctx.push_op(
                    target,
                    need.into_iter().collect(),
                    action,
                    "cue changed in the other app".into(),
                    entity,
                );
            }
        }
    }
}

fn plan_playlists(ctx: &mut Ctx) {
    let input = ctx.input;
    let pdir = input
        .options
        .playlist_direction
        .unwrap_or(input.options.direction);
    if pdir == Direction::Off {
        return;
    }
    // Parents before children so creations can depend on each other.
    let mut order: Vec<&PlaylistMapping> = input.playlists.iter().collect();
    let depth = |m: &PlaylistMapping| -> usize {
        Side::BOTH
            .iter()
            .filter_map(|s| m.native(*s).map(|n| input.snap(*s).playlist_path(n).len()))
            .max()
            .unwrap_or(0)
    };
    order.sort_by_key(|m| depth(m));
    let mut created: HashMap<(Side, Uuid), String> = HashMap::new();
    let mut flattened_folders = 0usize;
    let mut unsupported = 0usize;

    for m in order {
        let c = m.canonical_id;
        if input.options.excluded_playlists.contains(&c) {
            continue;
        }
        let entity = EntityRef::Playlist { playlist: c };
        let rp = m
            .rekordbox
            .as_ref()
            .and_then(|id| input.rekordbox.playlists.get(id));
        let dp = m.djay.as_ref().and_then(|id| input.djay.playlists.get(id));
        if let Some(index) = &input.djay.playlist_index {
            let hidden = dp.is_some_and(|p| index.unlisted.contains(&p.native_id));
            let mismatch = dp.is_some_and(|p| index.inconsistent.contains(&p.native_id));
            if hidden || mismatch || index.problem.is_some() {
                // Reconnect any cleanly unlisted static djay playlist that
                // TwoLibrary already paired/synced with rekordbox (e.g. written
                // before v0.5.0 without YapDatabase browser entries).
                if hidden && !mismatch && index.problem.is_none() {
                    if let (Some(d), Some(r)) = (dp, rp) {
                        let d_state = ctx.project(Side::Djay, d);
                        let r_state = ctx.project(Side::Rekordbox, r);
                        let known_pair = input
                            .baseline
                            .playlists
                            .get(&c)
                            .is_some_and(|b| b.rekordbox.is_some())
                            || d_state.entries == r_state.entries;
                        if d.is_writable() && d.kind == PlaylistKind::Static && known_pair {
                            ctx.push_op(
                                Side::Djay,
                                vec![Capability::CreatePlaylist, Capability::WritePlaylistEntries],
                                Action::RepairPlaylist {
                                    playlist_native_id: d.native_id.clone(),
                                    canonical: c,
                                    expected_name: d.name.clone(),
                                    expected_entries: d
                                        .entries
                                        .iter()
                                        .map(|e| e.track_native_id.clone())
                                        .collect(),
                                },
                                "Reconnect this playlist into djay Pro’s browser so it appears in djay without creating a duplicate".into(),
                                entity,
                            );
                            continue;
                        }
                    }
                }
                ctx.plan.blocked.push(Blocked {
                    entity,
                    target: Side::Djay,
                    missing: vec![],
                    reason: index.problem.clone().unwrap_or_else(|| {
                        "The djay browser and its playlist records disagree. Left untouched to avoid duplicates.".into()
                    }),
                    summary: dp.or(rp).map(|p| p.name.clone()).unwrap_or_default(),
                });
                continue;
            }
        }
        let readable = |p: &Playlist| matches!(p.kind, PlaylistKind::Static | PlaylistKind::Folder);
        if rp.is_some_and(|p| !readable(p)) || dp.is_some_and(|p| !readable(p)) {
            unsupported += 1; // smart playlists and unknown kinds
            continue;
        }
        // A read-only playlist can still be copied from; only changes to it
        // are held back (see push_op).
        for (side, p) in [(Side::Rekordbox, rp), (Side::Djay, dp)] {
            if let Some(why) = p.and_then(|p| p.read_only_reason.clone()) {
                ctx.readonly.insert((side, c), why);
            }
        }
        // Older baselines may list tracks one app lacks; compare shared ones.
        let base_owned = input.baseline.playlists.get(&c).map(|b| PlaylistBaseline {
            rekordbox: b.rekordbox.as_ref().map(|s| shared_state(s, &ctx.shared)),
            djay: b.djay.as_ref().map(|s| shared_state(s, &ctx.shared)),
        });
        let base = base_owned.as_ref();
        match (rp, dp) {
            (Some(r), Some(d)) => {
                if (r.kind == PlaylistKind::Folder) != (d.kind == PlaylistKind::Folder) {
                    ctx.conflict(
                        entity,
                        format!(
                            "{:?} is a folder in one app and a playlist in the other",
                            r.name
                        ),
                        serde_json::Value::Null,
                        js(&r.kind),
                        js(&d.kind),
                    );
                    continue;
                }
                let rs = ctx.project(Side::Rekordbox, r);
                let ds = ctx.project(Side::Djay, d);
                plan_pair(ctx, c, r, d, &rs, &ds, base);
                maybe_repair_incomplete(ctx, c, d);
            }
            (Some(one), None) | (None, Some(one)) => {
                let have = if rp.is_some() {
                    Side::Rekordbox
                } else {
                    Side::Djay
                };
                let missing = have.other();
                let state = ctx.project(have, one);
                let target_known = m.native(missing).is_some();
                let base_has_target = base.and_then(|b| b.side(missing)).is_some();
                if target_known || base_has_target {
                    // It existed on `missing` and is gone: deletion there.
                    if input.snap(missing).availability != Availability::Complete {
                        continue;
                    }
                    let unchanged_here = base.and_then(|b| b.side(have)) == Some(&state);
                    let one_way = pdir.source_side();
                    if unchanged_here || one_way == Some(missing) {
                        let expected = one
                            .entries
                            .iter()
                            .map(|e| e.track_native_id.clone())
                            .collect();
                        ctx.push_op(
                            have,
                            vec![Capability::DeletePlaylist],
                            Action::DeletePlaylist {
                                playlist_native_id: one.native_id.clone(),
                                canonical: c,
                                expected_name: one.name.clone(),
                                expected_entries: expected,
                            },
                            format!("deleted in {}", missing.display_name()),
                            entity,
                        );
                    } else if one_way == Some(have) {
                        // Authoritative source still has (and edited) this playlist: skip conflict.
                        ctx.plan.held.push(Blocked {
                            entity,
                            target: have,
                            reason: format!("sync direction excludes {} -> {}", missing, have),
                            missing: vec![],
                            summary: format!("delete {:?}", one.name),
                        });
                    } else {
                        ctx.conflict(
                            entity,
                            format!(
                                "{:?} was deleted in {} but changed in {}",
                                one.name,
                                missing.display_name(),
                                have.display_name()
                            ),
                            js(&base),
                            js(&(have == Side::Rekordbox).then_some(&state)),
                            js(&(have == Side::Djay).then_some(&state)),
                        );
                    }
                } else if !input.options.create_missing_playlists {
                    ctx.plan.blocked.push(Blocked {
                        entity,
                        target: missing,
                        reason: "creating playlists that exist in one app only is turned off in Settings".into(),
                        missing: vec![],
                        summary: format!("create {:?}", one.name),
                    });
                } else {
                    let can_folder = ctx.caps(missing).contains(&Capability::CreateFolder);
                    if one.kind == PlaylistKind::Folder && !can_folder {
                        // Its playlists go to the top level, named with the path.
                        flattened_folders += 1;
                        continue;
                    }
                    let parent_native = match &state.parent {
                        ParentRef::Root => Ok(None),
                        ParentRef::Playlist(pc) => ctx.pl_native[&missing]
                            .get(pc)
                            .cloned()
                            .map(Some)
                            .ok_or(*pc),
                        ParentRef::Unmapped(_) => Err(Uuid::nil()),
                    };
                    let parent_created = match &parent_native {
                        Err(pc) if created.contains_key(&(missing, *pc)) => {
                            Some(created[&(missing, *pc)].clone())
                        }
                        _ => None,
                    };
                    let flatten = parent_native.is_err() && parent_created.is_none() && !can_folder;
                    let parent_native = if flatten { Ok(None) } else { parent_native };
                    if parent_native.is_err() && parent_created.is_none() {
                        ctx.plan.blocked.push(Blocked {
                            entity,
                            target: missing,
                            reason: "its parent folder does not exist in the other app".into(),
                            missing: vec![],
                            summary: format!("create {:?}", one.name),
                        });
                        continue;
                    }
                    let skipped = one.entries.len() - state.entries.len();
                    let entries = match ctx.entries_to_native(missing, &state.entries) {
                        Ok(e) => e,
                        Err(n) => {
                            ctx.plan.blocked.push(Blocked {
                                entity,
                                target: missing,
                                reason: format!(
                                    "{n} of its tracks are not in {} yet (import them first)",
                                    missing.display_name()
                                ),
                                missing: vec![],
                                summary: format!("create {:?}", one.name),
                            });
                            continue;
                        }
                    };
                    let cap = if one.kind == PlaylistKind::Folder {
                        Capability::CreateFolder
                    } else {
                        Capability::CreatePlaylist
                    };
                    let mut reqs = vec![cap];
                    if !entries.is_empty() {
                        reqs.push(Capability::WritePlaylistEntries);
                    }
                    let before = ctx.plan.ops.len();
                    ctx.push_op(
                        missing,
                        reqs,
                        Action::CreatePlaylist {
                            canonical: c,
                            parent_native_id: parent_native.ok().flatten(),
                            name: if flatten {
                                input.snap(have).playlist_path(&one.native_id).join(FOLDER_SEPARATOR)
                            } else {
                                one.name.clone()
                            },
                            kind: one.kind,
                            entries,
                        },
                        if skipped > 0 {
                            format!(
                                "exists only in {}; {skipped} of its {} tracks are not in {} and are left out",
                                have.display_name(),
                                one.entries.len(),
                                missing.display_name()
                            )
                        } else {
                            format!("exists only in {}", have.display_name())
                        },
                        entity,
                    );
                    if ctx.plan.ops.len() > before {
                        let id = ctx.plan.ops.last().unwrap().op_id.clone();
                        if let Some(dep) = parent_created {
                            ctx.plan.ops.last_mut().unwrap().depends_on.push(dep);
                        }
                        created.insert((missing, c), id);
                    }
                }
                if have == Side::Djay {
                    maybe_repair_incomplete(ctx, c, one);
                }
            }
            (None, None) => {}
        }
    }
    if unsupported > 0 {
        ctx.plan.notes.push(format!(
            "{unsupported} smart or unsupported playlists are not synced"
        ));
    }
    if flattened_folders > 0 {
        ctx.plan.notes.push(format!(
            "{flattened_folders} folders cannot be created in the other app yet; their playlists are created at the top level, named with the folder path (\"Folder{FOLDER_SEPARATOR}Playlist\")"
        ));
    }
}

fn maybe_repair_incomplete(ctx: &mut Ctx, c: Uuid, d: &Playlist) {
    let Some(idx) = &ctx.input.djay.playlist_index else {
        return;
    };
    if idx.problem.is_some()
        || !idx.incomplete_playlists.contains(&d.native_id)
        || !d.is_writable()
        || d.kind != PlaylistKind::Static
    {
        return;
    }
    let already_rebuilding = ctx.plan.ops.iter().any(|o| {
        o.target == Side::Djay
            && matches!(
                &o.action,
                Action::SetPlaylistEntries {
                    playlist_native_id,
                    ..
                } | Action::DeletePlaylist {
                    playlist_native_id,
                    ..
                } | Action::RepairPlaylist {
                    playlist_native_id,
                    ..
                } if playlist_native_id == &d.native_id
            )
    });
    if already_rebuilding {
        return;
    }
    // Only repair if every track in this playlist already has (or is about to
    // receive) a `mediaItems` collection row.
    let all_ready = d.entries.iter().all(|e| {
        !idx.missing_media_items.contains(&e.track_native_id)
            || ctx.pending_tracks.contains(&e.track_native_id)
    });
    if !all_ready {
        return;
    }
    ctx.push_op(
        Side::Djay,
        vec![Capability::CreatePlaylist, Capability::WritePlaylistEntries],
        Action::RepairPlaylist {
            playlist_native_id: d.native_id.clone(),
            canonical: c,
            expected_name: d.name.clone(),
            expected_entries: d
                .entries
                .iter()
                .map(|e| e.track_native_id.clone())
                .collect(),
        },
        "Reconnect playlist track links in djay Pro so songs display properly".into(),
        EntityRef::Playlist { playlist: c },
    );
}

fn plan_pair(
    ctx: &mut Ctx,
    c: Uuid,
    r: &Playlist,
    d: &Playlist,
    rs: &PlaylistState,
    ds: &PlaylistState,
    base: Option<&PlaylistBaseline>,
) {
    let entity = EntityRef::Playlist { playlist: c };
    let (br, bd) = match base {
        Some(PlaylistBaseline {
            rekordbox: Some(x),
            djay: Some(y),
        }) => (Some(x), Some(y)),
        _ => (None, None),
    };
    let initial = br.is_none();
    let pdir = ctx
        .input
        .options
        .playlist_direction
        .unwrap_or(ctx.input.options.direction);
    let one_way = pdir.source_side();
    let src = ctx.input.options.initial_source_playlists;
    let initial_name_desc = format!("named differently: {:?} vs {:?}", rs.name, ds.name);

    // Name. A playlist held at the top level of an app that cannot hold its
    // folders carries the folder path in its name; that is the same name.
    let same_name = rs.name == ds.name
        || ds.name == ctx.name_in(Side::Djay, Side::Rekordbox, r)
        || rs.name == ctx.name_in(Side::Rekordbox, Side::Djay, d);
    if !same_name {
        let decision = if initial {
            one_way
                .or(src)
                .or_else(|| ctx.decision(&entity, &initial_name_desc))
        } else {
            match (rs.name != br.unwrap().name, ds.name != bd.unwrap().name) {
                (true, false) => Some(Side::Rekordbox),
                (false, true) => Some(Side::Djay),
                (true, true) => one_way,
                (false, false) => None,
            }
        };
        // Different since before the last sync (e.g. a folder path added
        // where folders cannot be created) and changed by neither: nothing to do.
        let unchanged = !initial && rs.name == br.unwrap().name && ds.name == bd.unwrap().name;
        match decision {
            Some(from) => {
                let (fp, tp) = if from == Side::Rekordbox {
                    (r, d)
                } else {
                    (d, r)
                };
                let desired = ctx.name_in(from.other(), from, fp);
                ctx.push_op(
                    from.other(),
                    vec![Capability::RenamePlaylist],
                    Action::RenamePlaylist {
                        playlist_native_id: tp.native_id.clone(),
                        canonical: c,
                        expected: tp.name.clone(),
                        desired,
                    },
                    format!("renamed in {}", from.display_name()),
                    entity.clone(),
                );
            }
            None if unchanged => {}
            None if initial => ctx.initial_conflict(
                entity.clone(),
                initial_name_desc.clone(),
                js(&rs.name),
                js(&ds.name),
            ),
            None => ctx.conflict(
                entity.clone(),
                format!("renamed differently: {:?} vs {:?}", rs.name, ds.name),
                js(&br.map(|b| &b.name)),
                js(&rs.name),
                js(&ds.name),
            ),
        }
    }

    // Parent (move)
    if rs.parent != ds.parent && !initial && !same_name_flattened(ctx, r, d) {
        let decision = match (
            rs.parent != br.unwrap().parent,
            ds.parent != bd.unwrap().parent,
        ) {
            (true, false) => Some(Side::Rekordbox),
            (false, true) => Some(Side::Djay),
            (true, true) => one_way,
            (false, false) => None,
        };
        let unchanged = rs.parent == br.unwrap().parent && ds.parent == bd.unwrap().parent;
        match decision {
            None if unchanged => {}
            Some(from) => {
                let to = from.other();
                let (fs, tp) = if from == Side::Rekordbox {
                    (rs, d)
                } else {
                    (ds, r)
                };
                match ctx.parent_to_native(to, &fs.parent) {
                    Ok(dest) => ctx.push_op(
                        to,
                        vec![Capability::MovePlaylist],
                        Action::MovePlaylist {
                            playlist_native_id: tp.native_id.clone(),
                            canonical: c,
                            expected_parent: tp.parent_native_id.clone(),
                            desired_parent: dest,
                        },
                        format!("moved in {}", from.display_name()),
                        entity.clone(),
                    ),
                    Err(()) => ctx.plan.blocked.push(Blocked {
                        entity: entity.clone(),
                        target: to,
                        reason: "destination folder is not paired between the apps".into(),
                        missing: vec![],
                        summary: format!("move {:?}", tp.name),
                    }),
                }
            }
            None => ctx.conflict(
                entity.clone(),
                "moved to different folders in both apps".into(),
                js(&br.map(|b| &b.parent)),
                js(&rs.parent),
                js(&ds.parent),
            ),
        }
    }

    // Entries
    if r.kind == PlaylistKind::Folder || rs.entries == ds.entries {
        return;
    }
    let eentity = EntityRef::PlaylistEntries { playlist: c };
    let initial_entries_desc =
        "entries differ between the apps (initial reconciliation; choose a source)";
    let merged: Result<Vec<EntryRef>, String> = if initial {
        match one_way
            .or(src)
            .or_else(|| ctx.decision(&eentity, initial_entries_desc))
        {
            Some(Side::Rekordbox) => Ok(rs.entries.clone()),
            Some(Side::Djay) => Ok(ds.entries.clone()),
            None if ctx.input.options.merge_playlists => {
                Ok(union_entries(&rs.entries, &ds.entries))
            }
            None => Err(initial_entries_desc.into()),
        }
    } else {
        let (br, bd) = (br.unwrap(), bd.unwrap());
        let rch = rs.entries != br.entries;
        let dch = ds.entries != bd.entries;
        match (rch, dch) {
            (false, false) => {
                // Same as their baselines but different from each other:
                // a previous propagation is still pending (blocked).
                return;
            }
            (true, false) => Ok(rs.entries.clone()),
            (false, true) => Ok(ds.entries.clone()),
            (true, true) => match one_way {
                Some(Side::Rekordbox) => Ok(rs.entries.clone()),
                Some(Side::Djay) => Ok(ds.entries.clone()),
                None if br.entries == bd.entries => {
                    crate::merge::diff3(&br.entries, &rs.entries, &ds.entries).map_err(|e| {
                        format!(
                            "entries changed in both apps at overlapping positions (base index {})",
                            e.base_start
                        )
                    })
                }
                None => Err("entries changed in both apps".into()),
            },
        }
    };
    match merged {
        Err(msg) if initial => ctx.initial_conflict(eentity, msg, js(&rs.entries), js(&ds.entries)),
        Err(msg) => ctx.conflict(
            eentity,
            msg,
            js(&br.map(|b| &b.entries)),
            js(&rs.entries),
            js(&ds.entries),
        ),
        Ok(want) => {
            for (target, cur_state, cur) in [(Side::Rekordbox, rs, r), (Side::Djay, ds, d)] {
                if cur_state.entries == want {
                    continue;
                }
                {
                    {
                        let desired = ctx.merge_native(target, &want, cur);
                        let expected = cur
                            .entries
                            .iter()
                            .map(|e| e.track_native_id.clone())
                            .collect();
                        ctx.push_op(
                            target,
                            vec![Capability::WritePlaylistEntries],
                            Action::SetPlaylistEntries {
                                playlist_native_id: cur.native_id.clone(),
                                canonical: c,
                                expected,
                                desired,
                            },
                            format!("entries changed in {}", target.other().display_name()),
                            eentity.clone(),
                        );
                    }
                }
            }
        }
    }
}

/// Compute the next baseline after a plan was applied and both libraries were
/// re-read. Entities with conflicts, blocked or held changes, or failed ops
/// keep their previous baseline so the difference stays visible.
pub fn advance_baseline(
    old: &Baseline,
    tracks: &[TrackMapping],
    playlists: &[PlaylistMapping],
    rb_after: &LibrarySnapshot,
    dj_after: &LibrarySnapshot,
    plan: &Plan,
    failed_ops: &BTreeSet<String>,
) -> Baseline {
    let mut frozen_slots: BTreeSet<(Uuid, CueSlotKey)> = BTreeSet::new();
    let mut frozen_tracks: BTreeSet<Uuid> = BTreeSet::new();
    let mut frozen_pl: BTreeSet<Uuid> = BTreeSet::new();
    let mut freeze = |e: &EntityRef| match e {
        EntityRef::TrackCue { track, slot } => {
            frozen_slots.insert((*track, slot.clone()));
        }
        EntityRef::Track { track } => {
            frozen_tracks.insert(*track);
        }
        EntityRef::Playlist { playlist } | EntityRef::PlaylistEntries { playlist } => {
            frozen_pl.insert(*playlist);
        }
    };
    for c in &plan.conflicts {
        freeze(&c.entity);
    }
    for b in plan.blocked.iter().chain(plan.held.iter()) {
        freeze(&b.entity);
    }
    let mut repaired_pl: BTreeSet<Uuid> = BTreeSet::new();
    for op in &plan.ops {
        if failed_ops.contains(&op.op_id) {
            match &op.action {
                Action::RegisterTrack { canonical, .. } | Action::UpdateCues { canonical, .. } => {
                    freeze(&EntityRef::Track { track: *canonical })
                }
                Action::SetPlaylistEntries { canonical, .. }
                | Action::RenamePlaylist { canonical, .. }
                | Action::MovePlaylist { canonical, .. }
                | Action::CreatePlaylist { canonical, .. }
                | Action::RepairPlaylist { canonical, .. }
                | Action::DeletePlaylist { canonical, .. } => freeze(&EntityRef::Playlist {
                    playlist: *canonical,
                }),
            }
        } else if let Action::RepairPlaylist { canonical, .. } = &op.action {
            repaired_pl.insert(*canonical);
        }
    }

    let mut out = Baseline::default();
    for m in tracks {
        let (Some(rid), Some(did)) = (&m.rekordbox, &m.djay) else {
            continue;
        };
        let (Some(rc), Some(dc)) = (rb_after.cues.get(rid), dj_after.cues.get(did)) else {
            if let Some(b) = old.cues.get(&m.canonical_id) {
                out.cues.insert(m.canonical_id, b.clone());
            }
            continue;
        };
        if frozen_tracks.contains(&m.canonical_id) {
            if let Some(b) = old.cues.get(&m.canonical_id) {
                out.cues.insert(m.canonical_id, b.clone());
            }
            continue;
        }
        let mut nb = CueBaseline {
            rekordbox: rc.clone(),
            djay: dc.clone(),
        };
        if let Some(ob) = old.cues.get(&m.canonical_id) {
            for s in Side::BOTH {
                let mut idx: BTreeMap<CueSlotKey, Cue> =
                    nb.side(s).iter().map(|c| (c.key(), c.clone())).collect();
                let oidx: BTreeMap<CueSlotKey, Cue> =
                    ob.side(s).iter().map(|c| (c.key(), c.clone())).collect();
                for (t, k) in &frozen_slots {
                    if *t == m.canonical_id {
                        match oidx.get(k) {
                            Some(c) => {
                                idx.insert(k.clone(), c.clone());
                            }
                            None => {
                                idx.remove(k);
                            }
                        }
                    }
                }
                *nb.side_mut(s) = idx.into_values().collect();
            }
        } else if frozen_slots.iter().any(|(t, _)| *t == m.canonical_id) {
            // No previous baseline and something is unresolved: keep it absent
            // so that initial reconciliation runs again.
            continue;
        }
        out.cues.insert(m.canonical_id, nb);
    }

    let canon =
        |side: Side, snap: &LibrarySnapshot| -> (HashMap<String, Uuid>, HashMap<String, Uuid>) {
            let t: HashMap<String, Uuid> = tracks
                .iter()
                .filter_map(|m| match side {
                    Side::Rekordbox => m.rekordbox.clone().map(|n| (n, m.canonical_id)),
                    Side::Djay => m.djay.clone().map(|n| (n, m.canonical_id)),
                })
                .collect();
            let p: HashMap<String, Uuid> = playlists
                .iter()
                .filter_map(|m| {
                    m.native(side)
                        .filter(|n| snap.playlists.contains_key(*n))
                        .map(|n| (n.to_string(), m.canonical_id))
                })
                .collect();
            (t, p)
        };
    let created: BTreeSet<Uuid> = plan
        .ops
        .iter()
        .filter(|o| !failed_ops.contains(&o.op_id))
        .filter_map(|o| match &o.action {
            Action::CreatePlaylist { canonical, .. } => Some(*canonical),
            _ => None,
        })
        .collect();
    let shared: HashSet<Uuid> = tracks
        .iter()
        .filter(|m| m.rekordbox.is_some() && m.djay.is_some())
        .map(|m| m.canonical_id)
        .collect();
    let (rt, rpm) = canon(Side::Rekordbox, rb_after);
    let (dt, dpm) = canon(Side::Djay, dj_after);
    let proj =
        |p: &Playlist, t: &HashMap<String, Uuid>, pm: &HashMap<String, Uuid>| PlaylistState {
            name: p.name.clone(),
            parent: match &p.parent_native_id {
                None => ParentRef::Root,
                Some(id) => pm
                    .get(id)
                    .map(|c| ParentRef::Playlist(*c))
                    .unwrap_or(ParentRef::Unmapped(id.clone())),
            },
            kind: p.kind,
            entries: p
                .entries
                .iter()
                .filter_map(|e| t.get(&e.track_native_id))
                .filter(|c| shared.contains(c))
                .map(|c| EntryRef::Track(*c))
                .collect(),
        };
    for m in playlists {
        if frozen_pl.contains(&m.canonical_id) {
            if let Some(b) = old.playlists.get(&m.canonical_id) {
                out.playlists.insert(m.canonical_id, b.clone());
            }
            continue;
        }
        let r = m
            .rekordbox
            .as_ref()
            .and_then(|id| rb_after.playlists.get(id))
            .map(|p| proj(p, &rt, &rpm));
        let d = m
            .djay
            .as_ref()
            .and_then(|id| dj_after.playlists.get(id))
            .map(|p| proj(p, &dt, &dpm));
        if r.is_none() && d.is_none() {
            continue; // gone on both sides
        }
        // A playlist that exists on one side only is recorded only if it
        // never existed on the other; otherwise the old baseline is kept until
        // the deletion is resolved.
        if (r.is_none() || d.is_none())
            && old
                .playlists
                .get(&m.canonical_id)
                .is_some_and(|b| b.rekordbox.is_some() && b.djay.is_some())
        {
            out.playlists
                .insert(m.canonical_id, old.playlists[&m.canonical_id].clone());
            continue;
        }
        // Do not establish a baseline for pairs whose entries still differ at
        // initial reconciliation (unresolved).
        if let (Some(x), Some(y)) = (&r, &d) {
            if !old.playlists.contains_key(&m.canonical_id)
                && !created.contains(&m.canonical_id)
                && (x.entries != y.entries || x.name != y.name)
            {
                continue;
            }
        }
        // A repair only restored browser membership: if rekordbox and djay
        // still differ on entries after repair, keep the old baseline so the
        // follow-up comparison propagates those edits cleanly.
        if repaired_pl.contains(&m.canonical_id) {
            if let (Some(x), Some(y)) = (&r, &d) {
                if x.entries != y.entries {
                    if let Some(b) = old.playlists.get(&m.canonical_id) {
                        out.playlists.insert(m.canonical_id, b.clone());
                    }
                    continue;
                }
            }
        }
        out.playlists.insert(
            m.canonical_id,
            PlaylistBaseline {
                rekordbox: r,
                djay: d,
            },
        );
    }
    out
}

/// Record the native id of a playlist created by an applied op.
pub fn record_created(
    playlists: &mut [PlaylistMapping],
    canonical: Uuid,
    side: Side,
    native_id: String,
) {
    if let Some(m) = playlists.iter_mut().find(|m| m.canonical_id == canonical) {
        m.set_native(side, Some(native_id));
    }
}

/// Record newly registered tracks in the persistent track mapping list so
/// subsequent scans and baseline updates pair them immediately.
pub fn record_registered_tracks(
    tracks: &mut Vec<TrackMapping>,
    plan: &Plan,
    side: Side,
    registered: &BTreeMap<Uuid, String>,
) {
    for op in &plan.ops {
        if op.target != side {
            continue;
        }
        let Action::RegisterTrack {
            canonical,
            source_native_id,
            ..
        } = &op.action
        else {
            continue;
        };
        let Some(target_id) = registered.get(canonical) else {
            continue;
        };
        if let Some(m) = tracks.iter_mut().find(|m| m.canonical_id == *canonical) {
            match side {
                Side::Rekordbox => m.rekordbox = Some(target_id.clone()),
                Side::Djay => m.djay = Some(target_id.clone()),
            }
            m.verified = true;
            continue;
        }
        if let Some(src_id) = source_native_id {
            let (rekordbox, djay) = match side {
                Side::Djay => (Some(src_id.clone()), Some(target_id.clone())),
                Side::Rekordbox => (Some(target_id.clone()), Some(src_id.clone())),
            };
            tracks.push(TrackMapping {
                canonical_id: *canonical,
                rekordbox,
                djay,
                verified: true,
                method: crate::matching::MatchMethod::ExactPath,
            });
        }
    }
}

/// A playlist state reduced to the tracks both apps have.
fn shared_state(s: &PlaylistState, shared: &HashSet<Uuid>) -> PlaylistState {
    PlaylistState {
        entries: s
            .entries
            .iter()
            .filter(|e| matches!(e, EntryRef::Track(c) if shared.contains(c)))
            .cloned()
            .collect(),
        ..s.clone()
    }
}

/// rekordbox's order, then djay's tracks that rekordbox lacks, in djay's
/// order. A track listed twice stays twice if either app lists it twice.
fn union_entries(a: &[EntryRef], b: &[EntryRef]) -> Vec<EntryRef> {
    let mut count: BTreeMap<&EntryRef, usize> = BTreeMap::new();
    for e in a {
        *count.entry(e).or_default() += 1;
    }
    let mut out = a.to_vec();
    for e in b {
        match count.get_mut(e) {
            Some(n) if *n > 0 => *n -= 1,
            _ => out.push(e.clone()),
        }
    }
    out
}

/// One side's value in a conflict, as a person reads it.
fn describe_value(entity: &EntityRef, v: &serde_json::Value) -> String {
    if v.is_null() {
        return match entity {
            EntityRef::TrackCue { .. } => "no cue".into(),
            _ => "not there".into(),
        };
    }
    match entity {
        EntityRef::TrackCue { .. } => match serde_json::from_value::<Cue>(v.clone()) {
            Ok(c) => describe_cue(&c),
            Err(_) => v.to_string(),
        },
        EntityRef::PlaylistEntries { .. } => match v.as_array() {
            Some(a) if a.len() == 1 => "1 track".into(),
            Some(a) => format!("{} tracks", a.len()),
            None => v.to_string(),
        },
        _ => match v {
            serde_json::Value::String(s) => s.clone(),
            other => other.to_string(),
        },
    }
}

fn clock(us: i64) -> String {
    let ms = us.max(0) / 1000;
    format!(
        "{}:{:02}.{}",
        ms / 60_000,
        (ms / 1000) % 60,
        (ms % 1000) / 100
    )
}

/// "1:23.4, loop 8.0 s, “Drop”".
pub fn describe_cue(c: &Cue) -> String {
    let mut s = clock(c.start_us);
    if let Some(e) = c.end_us.filter(|_| c.kind.is_loop()) {
        s.push_str(&format!(
            ", loop {:.1} s",
            (e - c.start_us) as f64 / 1_000_000.0
        ));
    }
    if let Some(l) = c.label.as_deref().filter(|l| !l.is_empty()) {
        s.push_str(&format!(", \u{201c}{l}\u{201d}"));
    }
    s
}

/// One side holds the playlist at the top level, named with the other side's
/// folder path, because folders cannot be created there.
fn same_name_flattened(ctx: &Ctx, r: &Playlist, d: &Playlist) -> bool {
    (d.parent_native_id.is_none()
        && r.parent_native_id.is_some()
        && d.name != r.name
        && d.name == ctx.name_in(Side::Djay, Side::Rekordbox, r))
        || (r.parent_native_id.is_none()
            && d.parent_native_id.is_some()
            && r.name != d.name
            && r.name == ctx.name_in(Side::Rekordbox, Side::Djay, d))
}

/// A capability as a person would say it.
fn capability_words(c: Capability) -> &'static str {
    match c {
        Capability::WriteHotCues => "hot cues",
        Capability::WriteMemoryCues => "memory cues",
        Capability::WriteLoops => "loops",
        Capability::WriteCueLabels => "cue names",
        Capability::WriteCueColors => "cue colours",
        Capability::WritePlaylistEntries => "playlist tracks",
        Capability::RenamePlaylist => "playlist renames",
        Capability::CreatePlaylist => "new playlists",
        Capability::DeletePlaylist => "playlist deletions",
        Capability::MovePlaylist => "playlist moves",
        Capability::CreateFolder => "folders",
        Capability::RegisterTrack => "new tracks",
    }
}

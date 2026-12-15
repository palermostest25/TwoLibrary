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
use std::collections::{BTreeMap, BTreeSet, HashMap};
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
}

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
                .map(|e| {
                    canon
                        .get(&e.track_native_id)
                        .map(|c| EntryRef::Track(*c))
                        .unwrap_or(EntryRef::Unmapped(e.track_native_id.clone()))
                })
                .collect(),
        }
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

    fn push_op(
        &mut self,
        target: Side,
        requires: Vec<Capability>,
        action: Action,
        reason: String,
        entity: EntityRef,
    ) {
        let from = target.other();
        if !self.input.options.direction.allows_from(from) {
            self.plan.held.push(Blocked {
                entity,
                target,
                reason: format!("sync direction excludes {} -> {}", from, target),
                missing: vec![],
                summary: action.summary(),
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
            let reason = self.input.snap(target).source.app.clone();
            self.plan.blocked.push(Blocked {
                entity,
                target,
                reason: format!(
                    "{} is not validated for writes on this {} build",
                    missing
                        .iter()
                        .map(|c| format!("{c:?}"))
                        .collect::<Vec<_>>()
                        .join(", "),
                    reason
                ),
                missing,
                summary: action.summary(),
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
        let id = crate::digest::json_digest(&(&entity, &description))[..12].to_string();
        self.plan.conflicts.push(Conflict {
            conflict_id: id,
            entity,
            description,
            base,
            rekordbox: rb,
            djay: dj,
            initial,
        });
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
    plan_cues(&mut ctx);
    plan_playlists(&mut ctx);
    let mut plan = ctx.plan;
    plan.seal();
    plan
}

fn plan_cues(ctx: &mut Ctx) {
    let input = ctx.input;
    for m in input.tracks {
        let (Some(rid), Some(did)) = (&m.rekordbox, &m.djay) else {
            continue;
        };
        let (Some(rc), Some(dc)) = (input.rekordbox.cues.get(rid), input.djay.cues.get(did)) else {
            continue;
        };
        let (Ok(ri), Ok(di)) = (index_cues(rc), index_cues(dc)) else {
            ctx.plan.notes.push(format!(
                "track {} has two cues in one slot on one side; skipped",
                m.canonical_id
            ));
            continue;
        };
        let base = input.baseline.cues.get(&m.canonical_id);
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
                track: m.canonical_id,
                slot: k.clone(),
            };
            match (&bri, &bdi) {
                (Some(br), Some(bd)) => {
                    let rch = r != br.get(k);
                    let dch = d != bd.get(k);
                    // A cue disappearing from an incomplete snapshot is unknown, not deleted.
                    let r_del_unknown = rch && r.is_none() && input.rekordbox.availability != Availability::Complete;
                    let d_del_unknown = dch && d.is_none() && input.djay.availability != Availability::Complete;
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
                                let what = match (r, d) {
                                    (None, Some(_)) | (Some(_), None) => "deleted on one side and edited on the other",
                                    _ => "edited differently in both apps",
                                };
                                ctx.conflict(entity, format!("{k} {what}"), js(&br.get(k)), js(&r), js(&d));
                            }
                        }
                    }
                }
                _ => match (r, d) {
                    (Some(_), None) => push(Side::Djay, k, None, r),
                    (None, Some(_)) => push(Side::Rekordbox, k, None, d),
                    (Some(x), Some(y)) if !x.equivalent(y, CROSS_APP_TOLERANCE_US) => match input.options.initial_source_cues {
                        Some(Side::Rekordbox) => push(Side::Djay, k, d, r),
                        Some(Side::Djay) => push(Side::Rekordbox, k, r, d),
                        None => ctx.initial_conflict(
                            entity,
                            format!("{k} differs between the apps (initial reconciliation; choose a source)"),
                            js(&r),
                            js(&d),
                        ),
                    },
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
                    canonical: m.canonical_id,
                    changes: vec![c.clone()],
                };
                ctx.push_op(
                    target,
                    need,
                    action,
                    "cue changed in the other app".into(),
                    EntityRef::TrackCue {
                        track: m.canonical_id,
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
                    track: m.canonical_id,
                };
                let action = Action::UpdateCues {
                    track_native_id: native.clone(),
                    canonical: m.canonical_id,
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
        if rp.is_some_and(|p| p.kind == PlaylistKind::Smart)
            || dp.is_some_and(|p| p.kind == PlaylistKind::Smart)
        {
            continue; // smart playlists are read-only
        }
        let base = input.baseline.playlists.get(&c);
        match (rp, dp) {
            (Some(r), Some(d)) => {
                if !r.is_writable() || !d.is_writable() {
                    let why = r
                        .read_only_reason
                        .clone()
                        .or(d.read_only_reason.clone())
                        .unwrap_or_else(|| "unsupported kind".into());
                    ctx.plan
                        .notes
                        .push(format!("playlist {:?} is read-only: {why}", r.name));
                    continue;
                }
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
                    if unchanged_here {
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
                } else if input.options.create_missing_playlists && one.is_writable() {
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
                            name: one.name.clone(),
                            kind: one.kind,
                            entries,
                        },
                        format!("exists only in {}", have.display_name()),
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
            }
            (None, None) => {}
        }
    }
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
    let src = ctx.input.options.initial_source_playlists;

    // Name
    if rs.name != ds.name {
        let decision = if initial {
            src
        } else {
            match (rs.name != br.unwrap().name, ds.name != bd.unwrap().name) {
                (true, false) => Some(Side::Rekordbox),
                (false, true) => Some(Side::Djay),
                _ => None,
            }
        };
        match decision {
            Some(from) => {
                let (fp, tp) = if from == Side::Rekordbox {
                    (r, d)
                } else {
                    (d, r)
                };
                ctx.push_op(
                    from.other(),
                    vec![Capability::RenamePlaylist],
                    Action::RenamePlaylist {
                        playlist_native_id: tp.native_id.clone(),
                        canonical: c,
                        expected: tp.name.clone(),
                        desired: fp.name.clone(),
                    },
                    format!("renamed in {}", from.display_name()),
                    entity.clone(),
                );
            }
            None if initial => ctx.initial_conflict(
                entity.clone(),
                format!("named differently: {:?} vs {:?}", rs.name, ds.name),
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
    if rs.parent != ds.parent && !initial {
        let decision = match (
            rs.parent != br.unwrap().parent,
            ds.parent != bd.unwrap().parent,
        ) {
            (true, false) => Some(Side::Rekordbox),
            (false, true) => Some(Side::Djay),
            _ => None,
        };
        match decision {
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
    let merged: Result<Vec<EntryRef>, String> = if initial {
        match src {
            Some(Side::Rekordbox) => Ok(rs.entries.clone()),
            Some(Side::Djay) => Ok(ds.entries.clone()),
            None => Err(
                "entries differ between the apps (initial reconciliation; choose a source)".into(),
            ),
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
            (true, true) if br.entries == bd.entries => {
                crate::merge::diff3(&br.entries, &rs.entries, &ds.entries).map_err(|e| {
                    format!(
                        "entries changed in both apps at overlapping positions (base index {})",
                        e.base_start
                    )
                })
            }
            (true, true) => Err("entries changed in both apps".into()),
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
                match ctx.entries_to_native(target, &want) {
                    Ok(desired) => {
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
                    Err(n) => ctx.plan.blocked.push(Blocked {
                        entity: eentity.clone(),
                        target,
                        reason: format!(
                            "{n} entries refer to tracks that are not in {} (import them first)",
                            target.display_name()
                        ),
                        missing: vec![],
                        summary: format!("update entries of {:?}", cur.name),
                    }),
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
    for op in &plan.ops {
        if failed_ops.contains(&op.op_id) {
            match &op.action {
                Action::UpdateCues { canonical, .. } => {
                    freeze(&EntityRef::Track { track: *canonical })
                }
                Action::SetPlaylistEntries { canonical, .. }
                | Action::RenamePlaylist { canonical, .. }
                | Action::MovePlaylist { canonical, .. }
                | Action::CreatePlaylist { canonical, .. }
                | Action::DeletePlaylist { canonical, .. } => freeze(&EntityRef::Playlist {
                    playlist: *canonical,
                }),
            }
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
                .map(|e| {
                    t.get(&e.track_native_id)
                        .map(|c| EntryRef::Track(*c))
                        .unwrap_or(EntryRef::Unmapped(e.track_native_id.clone()))
                })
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
                && (x.entries != y.entries || x.name != y.name)
            {
                continue;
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

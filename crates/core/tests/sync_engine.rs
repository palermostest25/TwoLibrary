//! Behavioural tests of the three-way sync engine on synthetic snapshots.

use std::collections::{BTreeMap, BTreeSet};
use twolibrary_core::compat::{Capability, CapabilitySet};
use twolibrary_core::cue::{Cue, CueKind};
use twolibrary_core::matching::{MatchMethod, TrackMapping};
use twolibrary_core::model::*;
use twolibrary_core::plan::{Action, Direction};
use twolibrary_core::sync::*;
use uuid::Uuid;

fn hot(slot: u8, ms: i64) -> Cue {
    Cue {
        kind: CueKind::HotCue,
        slot: Some(slot),
        start_us: ms * 1000,
        end_us: None,
        label: None,
        color: None,
        source_key: None,
        native: Default::default(),
    }
}

fn snap(side: Side, n: usize) -> LibrarySnapshot {
    let mut s = LibrarySnapshot::empty(
        side,
        SourceInfo {
            app: side.as_str().into(),
            ..Default::default()
        },
    );
    for i in 0..n {
        let id = format!("{}{}", &side.as_str()[..1], i);
        s.tracks.insert(
            id.clone(),
            Track {
                native_id: id.clone(),
                ..Default::default()
            },
        );
        s.cues.insert(id, vec![]);
    }
    s
}

fn pl(id: &str, name: &str, entries: &[&str]) -> Playlist {
    Playlist {
        native_id: id.into(),
        parent_native_id: None,
        kind: PlaylistKind::Static,
        name: name.into(),
        sort_index: 0,
        entries: entries
            .iter()
            .enumerate()
            .map(|(i, t)| PlaylistEntry {
                occurrence_id: format!("{id}-{i}"),
                track_native_id: t.to_string(),
            })
            .collect(),
        read_only_reason: None,
    }
}

fn mappings(n: usize) -> Vec<TrackMapping> {
    (0..n)
        .map(|i| TrackMapping {
            canonical_id: Uuid::from_u128(i as u128 + 1),
            rekordbox: Some(format!("r{i}")),
            djay: Some(format!("d{i}")),
            verified: true,
            method: MatchMethod::ExistingMapping,
        })
        .collect()
}

fn all_caps() -> BTreeMap<Side, CapabilitySet> {
    Side::BOTH
        .iter()
        .map(|s| (*s, Capability::ALL.iter().copied().collect()))
        .collect()
}

struct World {
    rb: LibrarySnapshot,
    dj: LibrarySnapshot,
    tracks: Vec<TrackMapping>,
    playlists: Vec<PlaylistMapping>,
    baseline: Baseline,
}

impl World {
    fn new(n: usize) -> Self {
        World {
            rb: snap(Side::Rekordbox, n),
            dj: snap(Side::Djay, n),
            tracks: mappings(n),
            playlists: vec![],
            baseline: Baseline::default(),
        }
    }
    fn plan(
        &self,
        caps: BTreeMap<Side, CapabilitySet>,
        opts: SyncOptions,
    ) -> twolibrary_core::plan::Plan {
        plan_sync(&SyncInput {
            rekordbox: &self.rb,
            djay: &self.dj,
            tracks: &self.tracks,
            playlists: &self.playlists,
            baseline: &self.baseline,
            capabilities: caps,
            options: opts,
        })
    }
    /// Simulate a successful apply by an adapter, then advance the baseline.
    fn apply_and_advance(&mut self, plan: &twolibrary_core::plan::Plan) {
        let mut registered: BTreeMap<Side, BTreeMap<Uuid, String>> = BTreeMap::new();
        for op in &plan.ops {
            let snap = if op.target == Side::Rekordbox {
                &mut self.rb
            } else {
                &mut self.dj
            };
            match &op.action {
                Action::RegisterTrack {
                    canonical,
                    target_native_id,
                    title,
                    artist,
                    album,
                    duration_ms,
                    local_path,
                    ..
                } => {
                    snap.tracks
                        .entry(target_native_id.clone())
                        .or_insert_with(|| Track {
                            native_id: target_native_id.clone(),
                            title: Some(title.clone()),
                            artist: artist.clone(),
                            album: album.clone(),
                            duration_ms: *duration_ms,
                            local_path: local_path.clone(),
                            ..Default::default()
                        });
                    snap.cues.entry(target_native_id.clone()).or_default();
                    if let Some(idx) = &mut snap.playlist_index {
                        idx.missing_media_items.remove(target_native_id);
                    }
                    registered
                        .entry(op.target)
                        .or_default()
                        .insert(*canonical, target_native_id.clone());
                }
                Action::UpdateCues {
                    track_native_id,
                    changes,
                    ..
                } => {
                    let list = snap.cues.get_mut(track_native_id).unwrap();
                    for c in changes {
                        list.retain(|x| x.key() != c.key);
                        if let Some(a) = &c.after {
                            list.push(a.clone());
                        }
                    }
                }
                Action::SetPlaylistEntries {
                    playlist_native_id,
                    desired,
                    ..
                } => {
                    let p = snap.playlists.get_mut(playlist_native_id).unwrap();
                    p.entries = desired
                        .iter()
                        .enumerate()
                        .map(|(i, t)| PlaylistEntry {
                            occurrence_id: format!("n{i}"),
                            track_native_id: t.clone(),
                        })
                        .collect();
                    if let Some(idx) = &mut snap.playlist_index {
                        idx.incomplete_playlists.remove(playlist_native_id);
                    }
                }
                Action::RenamePlaylist {
                    playlist_native_id,
                    desired,
                    ..
                } => {
                    snap.playlists.get_mut(playlist_native_id).unwrap().name = desired.clone();
                }
                Action::DeletePlaylist {
                    playlist_native_id, ..
                } => {
                    snap.playlists.remove(playlist_native_id);
                }
                Action::CreatePlaylist {
                    canonical,
                    name,
                    entries,
                    ..
                } => {
                    let id = format!("new-{}", name);
                    let e: Vec<&str> = entries.iter().map(String::as_str).collect();
                    snap.playlists.insert(id.clone(), pl(&id, name, &e));
                    record_created(&mut self.playlists, *canonical, op.target, id);
                }
                Action::MovePlaylist {
                    playlist_native_id,
                    desired_parent,
                    ..
                } => {
                    snap.playlists
                        .get_mut(playlist_native_id)
                        .unwrap()
                        .parent_native_id = desired_parent.clone();
                }
                Action::RepairPlaylist {
                    playlist_native_id, ..
                } => {
                    if let Some(idx) = &mut snap.playlist_index {
                        idx.unlisted.remove(playlist_native_id);
                        idx.incomplete_playlists.remove(playlist_native_id);
                    }
                }
            }
        }
        for (side, reg) in registered {
            record_registered_tracks(&mut self.tracks, plan, side, &reg);
        }
        self.baseline = advance_baseline(
            &self.baseline,
            &self.tracks,
            &self.playlists,
            &self.rb,
            &self.dj,
            plan,
            &BTreeSet::new(),
        );
    }
}

#[test]
fn initial_union_then_one_sided_edit_propagates() {
    let mut w = World::new(2);
    w.rb.cues.insert("r0".into(), vec![hot(0, 1000)]);
    w.dj.cues.insert("d0".into(), vec![hot(1, 2000)]);
    let p = w.plan(all_caps(), SyncOptions::default());
    assert!(p.conflicts.is_empty());
    assert_eq!(p.ops.len(), 2, "{:#?}", p.ops);
    w.apply_and_advance(&p);
    assert_eq!(w.rb.cues["r0"].len(), 2);
    assert_eq!(w.dj.cues["d0"].len(), 2);

    // No change: no-op.
    assert!(w.plan(all_caps(), SyncOptions::default()).is_noop());

    // Move hot cue A in djay.
    w.dj.cues
        .get_mut("d0")
        .unwrap()
        .iter_mut()
        .find(|c| c.slot == Some(0))
        .unwrap()
        .start_us = 5_000_000;
    let p = w.plan(all_caps(), SyncOptions::default());
    assert_eq!(p.ops.len(), 1);
    assert_eq!(p.ops[0].target, Side::Rekordbox);
    w.apply_and_advance(&p);
    assert_eq!(
        w.rb.cues["r0"]
            .iter()
            .find(|c| c.slot == Some(0))
            .unwrap()
            .start_us,
        5_000_000
    );
    assert!(w.plan(all_caps(), SyncOptions::default()).is_noop());
}

#[test]
fn concurrent_edit_is_conflict_and_stays_until_resolved() {
    let mut w = World::new(1);
    w.rb.cues.insert("r0".into(), vec![hot(0, 1000)]);
    w.dj.cues.insert("d0".into(), vec![hot(0, 1000)]);
    let p = w.plan(all_caps(), SyncOptions::default());
    assert!(p.is_noop());
    w.apply_and_advance(&p);
    w.rb.cues.get_mut("r0").unwrap()[0].start_us = 3_000_000;
    w.dj.cues.get_mut("d0").unwrap()[0].start_us = 4_000_000;
    let p = w.plan(all_caps(), SyncOptions::default());
    assert_eq!(p.conflicts.len(), 1);
    assert!(!p.conflicts[0].initial);
    assert!(p.ops.is_empty());
    w.apply_and_advance(&p);
    // Conflict persists.
    assert_eq!(
        w.plan(all_caps(), SyncOptions::default()).conflicts.len(),
        1
    );
}

#[test]
fn delete_vs_edit_conflicts_and_delete_propagates() {
    let mut w = World::new(1);
    w.rb.cues
        .insert("r0".into(), vec![hot(0, 1000), hot(1, 2000)]);
    w.dj.cues
        .insert("d0".into(), vec![hot(0, 1000), hot(1, 2000)]);
    let p = w.plan(all_caps(), SyncOptions::default());
    w.apply_and_advance(&p);
    // Delete B in rekordbox, edit A in rekordbox, delete A in djay.
    w.rb.cues.insert("r0".into(), vec![hot(0, 1500)]);
    w.dj.cues.insert("d0".into(), vec![hot(1, 2000)]);
    let p = w.plan(all_caps(), SyncOptions::default());
    assert_eq!(p.conflicts.len(), 1, "{:#?}", p);
    assert_eq!(p.ops.len(), 1);
    match &p.ops[0].action {
        Action::UpdateCues { changes, .. } => assert!(changes[0].after.is_none()),
        a => panic!("{a:?}"),
    }
}

#[test]
fn partial_snapshot_never_deletes() {
    let mut w = World::new(1);
    w.rb.cues.insert("r0".into(), vec![hot(0, 1000)]);
    w.dj.cues.insert("d0".into(), vec![hot(0, 1000)]);
    let p = w.plan(all_caps(), SyncOptions::default());
    w.apply_and_advance(&p);
    w.dj.cues.insert("d0".into(), vec![]);
    w.dj.availability = Availability::Partial;
    assert!(w.plan(all_caps(), SyncOptions::default()).is_noop());
    w.dj.availability = Availability::Unavailable;
    let p = w.plan(all_caps(), SyncOptions::default());
    assert!(p.is_noop() && !p.notes.is_empty());
}

#[test]
fn missing_capability_blocks_without_holding_back_others() {
    let mut w = World::new(1);
    let mut lp = hot(1, 2000);
    lp.kind = CueKind::HotLoop;
    lp.end_us = Some(4_000_000);
    w.rb.cues.insert("r0".into(), vec![hot(0, 1000), lp]);
    let mut caps = all_caps();
    caps.get_mut(&Side::Djay)
        .unwrap()
        .remove(&Capability::WriteLoops);
    let p = w.plan(caps.clone(), SyncOptions::default());
    assert_eq!(p.ops.len(), 1);
    assert_eq!(p.blocked.len(), 1);
    w.apply_and_advance(&p);
    // Blocked loop stays pending; hot cue A is settled.
    let p = w.plan(caps, SyncOptions::default());
    assert_eq!(p.ops.len(), 0);
    assert_eq!(p.blocked.len(), 1, "{p:#?}");
}

#[test]
fn production_registry_blocks_everything() {
    let mut w = World::new(1);
    w.rb.cues.insert("r0".into(), vec![hot(0, 1000)]);
    let p = w.plan(BTreeMap::new(), SyncOptions::default());
    assert!(p.ops.is_empty());
    assert_eq!(p.blocked.len(), 1);
}

#[test]
fn direction_holds_changes() {
    let mut w = World::new(1);
    w.dj.cues.insert("d0".into(), vec![hot(0, 1000)]);
    let p = w.plan(
        all_caps(),
        SyncOptions {
            direction: Direction::RekordboxToDjay,
            ..Default::default()
        },
    );
    assert!(p.ops.is_empty());
    assert_eq!(p.held.len(), 1);
}

#[test]
fn playlists_pair_merge_and_duplicates() {
    let mut w = World::new(4);
    w.rb.playlists
        .insert("P1".into(), pl("P1", "Set", &["r0", "r1", "r0"]));
    w.dj.playlists
        .insert("Q1".into(), pl("Q1", "Set", &["d0", "d1", "d0"]));
    let (maps, notes) = pair_playlists(&w.rb, &w.dj, &[]);
    assert_eq!(maps.len(), 1);
    assert!(!notes.is_empty());
    w.playlists = maps;
    let p = w.plan(all_caps(), SyncOptions::default());
    assert!(p.is_noop());
    w.apply_and_advance(&p);
    // rekordbox appends r2; djay prepends d3 -> both merge.
    w.rb.playlists
        .insert("P1".into(), pl("P1", "Set", &["r0", "r1", "r0", "r2"]));
    w.dj.playlists
        .insert("Q1".into(), pl("Q1", "Set", &["d3", "d0", "d1", "d0"]));
    let p = w.plan(all_caps(), SyncOptions::default());
    assert!(p.conflicts.is_empty(), "{p:#?}");
    assert_eq!(p.ops.len(), 2);
    w.apply_and_advance(&p);
    let names: Vec<_> = w.rb.playlists["P1"]
        .entries
        .iter()
        .map(|e| e.track_native_id.clone())
        .collect();
    assert_eq!(names, ["r3", "r0", "r1", "r0", "r2"]);
    assert!(w.plan(all_caps(), SyncOptions::default()).is_noop());
}

#[test]
fn same_named_playlists_are_not_conflated() {
    let mut w = World::new(1);
    w.rb.playlists.insert("P1".into(), pl("P1", "Dup", &[]));
    w.rb.playlists.insert("P2".into(), pl("P2", "Dup", &[]));
    w.dj.playlists.insert("Q1".into(), pl("Q1", "Dup", &[]));
    let (maps, _) = pair_playlists(&w.rb, &w.dj, &[]);
    assert!(maps
        .iter()
        .all(|m| m.rekordbox.is_none() || m.djay.is_none()));
}

#[test]
fn rename_delete_and_create() {
    let mut w = World::new(2);
    w.rb.playlists.insert("P1".into(), pl("P1", "A", &["r0"]));
    w.dj.playlists.insert("Q1".into(), pl("Q1", "A", &["d0"]));
    w.rb.playlists.insert("P2".into(), pl("P2", "B", &["r1"]));
    w.dj.playlists.insert("Q2".into(), pl("Q2", "B", &["d1"]));
    w.playlists = pair_playlists(&w.rb, &w.dj, &[]).0;
    let p = w.plan(all_caps(), SyncOptions::default());
    w.apply_and_advance(&p);
    w.dj.playlists.get_mut("Q1").unwrap().name = "A renamed".into();
    w.dj.playlists.remove("Q2");
    w.rb.playlists
        .insert("P3".into(), pl("P3", "New", &["r0", "r1"]));
    w.playlists = pair_playlists(&w.rb, &w.dj, &w.playlists).0;
    let p = w.plan(
        all_caps(),
        SyncOptions {
            create_missing_playlists: true,
            ..Default::default()
        },
    );
    let kinds: Vec<String> = p.ops.iter().map(|o| o.action.summary()).collect();
    assert_eq!(p.ops.len(), 3, "{kinds:?}");
    w.apply_and_advance(&p);
    assert_eq!(w.rb.playlists["P1"].name, "A renamed");
    assert!(!w.rb.playlists.contains_key("P2"));
    assert!(w.dj.playlists.contains_key("new-New"));
    assert!(w
        .plan(
            all_caps(),
            SyncOptions {
                create_missing_playlists: true,
                ..Default::default()
            }
        )
        .is_noop());
}

#[test]
fn delete_vs_edit_playlist_conflicts() {
    let mut w = World::new(2);
    w.rb.playlists.insert("P1".into(), pl("P1", "A", &["r0"]));
    w.dj.playlists.insert("Q1".into(), pl("Q1", "A", &["d0"]));
    w.playlists = pair_playlists(&w.rb, &w.dj, &[]).0;
    let p = w.plan(all_caps(), SyncOptions::default());
    w.apply_and_advance(&p);
    w.dj.playlists.remove("Q1");
    w.rb.playlists
        .insert("P1".into(), pl("P1", "A", &["r0", "r1"]));
    let p = w.plan(all_caps(), SyncOptions::default());
    assert_eq!(p.conflicts.len(), 1);
    assert!(p.ops.is_empty());
}

fn track(id: &str) -> Track {
    Track {
        native_id: id.into(),
        ..Default::default()
    }
}

fn entries(p: &Playlist) -> Vec<&str> {
    p.entries
        .iter()
        .map(|e| e.track_native_id.as_str())
        .collect()
}

fn no_folders() -> BTreeMap<Side, CapabilitySet> {
    Side::BOTH
        .iter()
        .map(|s| {
            (
                *s,
                Capability::ALL
                    .iter()
                    .copied()
                    .filter(|c| *c != Capability::CreateFolder)
                    .collect(),
            )
        })
        .collect()
}

fn creating() -> SyncOptions {
    SyncOptions {
        create_missing_playlists: true,
        ..Default::default()
    }
}

#[test]
fn tracks_one_app_lacks_do_not_block_a_playlist() {
    let mut w = World::new(1);
    w.rb.tracks.insert("rx".into(), track("rx"));
    w.rb.playlists.insert("P1".into(), pl("P1", "A", &["r0"]));
    w.dj.playlists.insert("Q1".into(), pl("Q1", "A", &["d0"]));
    w.playlists = pair_playlists(&w.rb, &w.dj, &[]).0;
    let p = w.plan(all_caps(), SyncOptions::default());
    w.apply_and_advance(&p);
    // A track djay does not have: nothing to write, nothing blocked.
    w.rb.playlists
        .insert("P1".into(), pl("P1", "A", &["r0", "rx"]));
    let p = w.plan(all_caps(), SyncOptions::default());
    assert!(p.ops.is_empty(), "{p:#?}");
    assert!(p.blocked.is_empty(), "{p:#?}");
    assert!(p.conflicts.is_empty(), "{p:#?}");
}

#[test]
fn shared_change_keeps_the_targets_own_tracks() {
    let mut w = World::new(2);
    w.dj.tracks.insert("dy".into(), track("dy"));
    w.rb.playlists.insert("P1".into(), pl("P1", "A", &["r0"]));
    w.dj.playlists
        .insert("Q1".into(), pl("Q1", "A", &["d0", "dy"]));
    w.playlists = pair_playlists(&w.rb, &w.dj, &[]).0;
    let p = w.plan(all_caps(), SyncOptions::default());
    assert!(p.is_noop(), "only djay's own track differs: {p:#?}");
    w.apply_and_advance(&p);
    w.rb.playlists
        .insert("P1".into(), pl("P1", "A", &["r0", "r1"]));
    let p = w.plan(all_caps(), SyncOptions::default());
    assert_eq!(p.ops.len(), 1, "{p:#?}");
    w.apply_and_advance(&p);
    assert_eq!(entries(&w.dj.playlists["Q1"]), ["d0", "dy", "d1"]);
    assert!(w.plan(all_caps(), SyncOptions::default()).is_noop());
}

#[test]
fn playlist_is_created_with_the_tracks_the_other_app_has() {
    let mut w = World::new(2);
    w.rb.tracks.insert("rx".into(), track("rx"));
    w.dj.playlists.insert("Q0".into(), pl("Q0", "Other", &[]));
    w.rb.playlists
        .insert("P1".into(), pl("P1", "Set", &["r0", "rx", "r1"]));
    w.playlists = pair_playlists(&w.rb, &w.dj, &[]).0;
    let p = w.plan(all_caps(), creating());
    let create = p
        .ops
        .iter()
        .find_map(|o| match &o.action {
            Action::CreatePlaylist { name, entries, .. } => {
                Some((name.clone(), entries.clone(), o.reason.clone()))
            }
            _ => None,
        })
        .expect("a create op");
    assert_eq!(create.0, "Set");
    assert_eq!(create.1, ["d0", "d1"]);
    assert!(create.2.contains("1 of its 3 tracks"), "{}", create.2);
    assert!(p.blocked.is_empty(), "{p:#?}");
}

#[test]
fn playlists_in_folders_are_flattened_where_folders_cannot_be_made() {
    let mut w = World::new(1);
    let mut folder = pl("F", "House", &[]);
    folder.kind = PlaylistKind::Folder;
    let mut child = pl("P1", "Deep", &["r0"]);
    child.parent_native_id = Some("F".into());
    w.rb.playlists.insert("F".into(), folder);
    w.rb.playlists.insert("P1".into(), child);
    w.playlists = pair_playlists(&w.rb, &w.dj, &[]).0;
    let p = w.plan(no_folders(), creating());
    assert!(p.blocked.is_empty(), "{p:#?}");
    let names: Vec<String> = p
        .ops
        .iter()
        .filter_map(|o| match &o.action {
            Action::CreatePlaylist {
                name,
                parent_native_id,
                ..
            } => {
                assert!(parent_native_id.is_none());
                Some(name.clone())
            }
            _ => None,
        })
        .collect();
    assert_eq!(names, [format!("House{FOLDER_SEPARATOR}Deep")]);
    w.apply_and_advance(&p);
    // Stable afterwards: the different name and parent are not conflicts.
    let p = w.plan(no_folders(), creating());
    assert!(p.conflicts.is_empty() && p.ops.is_empty(), "{p:#?}");
    // A rename in rekordbox keeps the folder path in djay.
    w.rb.playlists.get_mut("P1").unwrap().name = "Deeper".into();
    let p = w.plan(no_folders(), creating());
    let renamed = p.ops.iter().find_map(|o| match &o.action {
        Action::RenamePlaylist { desired, .. } => Some(desired.clone()),
        _ => None,
    });
    assert_eq!(renamed, Some(format!("House{FOLDER_SEPARATOR}Deeper")));
}

#[test]
fn cues_and_playlists_have_their_own_direction() {
    let mut w = World::new(1);
    w.rb.cues.insert("r0".into(), vec![hot(0, 1000)]);
    w.dj.cues.insert("d0".into(), vec![hot(0, 1000)]);
    w.rb.playlists.insert("P1".into(), pl("P1", "A", &[]));
    w.dj.playlists.insert("Q1".into(), pl("Q1", "A", &[]));
    w.playlists = pair_playlists(&w.rb, &w.dj, &[]).0;
    let p = w.plan(all_caps(), SyncOptions::default());
    w.apply_and_advance(&p);
    w.rb.cues.insert("r0".into(), vec![hot(0, 2000)]);
    w.rb.playlists.insert("P1".into(), pl("P1", "A", &["r0"]));
    let opts = SyncOptions {
        direction: Direction::DjayToRekordbox,
        playlist_direction: Some(Direction::RekordboxToDjay),
        ..Default::default()
    };
    let p = w.plan(all_caps(), opts);
    assert_eq!(p.ops.len(), 1, "{p:#?}");
    assert!(matches!(p.ops[0].action, Action::SetPlaylistEntries { .. }));
    assert_eq!(p.held.len(), 1, "the rekordbox cue change is held: {p:#?}");
}

#[test]
fn first_sync_conflicts_can_be_decided_one_by_one() {
    let mut w = World::new(2);
    w.rb.cues.insert("r0".into(), vec![hot(0, 1000)]);
    w.dj.cues.insert("d0".into(), vec![hot(0, 9000)]);
    w.rb.cues.insert("r1".into(), vec![hot(0, 1000)]);
    w.dj.cues.insert("d1".into(), vec![hot(0, 9000)]);
    let p = w.plan(all_caps(), SyncOptions::default());
    assert_eq!(p.conflicts.len(), 2);
    assert!(p.conflicts.iter().all(|c| c.initial && !c.label.is_empty()));
    assert_eq!(p.conflicts[0].rekordbox_text, "0:01.0");
    assert_eq!(p.conflicts[0].djay_text, "0:09.0");
    let id = p.conflicts[0].conflict_id.clone();
    let opts = SyncOptions {
        decisions: [(id, Side::Djay)].into(),
        ..Default::default()
    };
    let p = w.plan(all_caps(), opts);
    assert_eq!(p.conflicts.len(), 1, "the other one still waits");
    assert_eq!(p.ops.len(), 1);
    assert_eq!(p.ops[0].target, Side::Rekordbox);
}

#[test]
fn first_sync_playlists_can_be_merged() {
    let mut w = World::new(3);
    w.rb.playlists
        .insert("P1".into(), pl("P1", "A", &["r0", "r1"]));
    w.dj.playlists
        .insert("Q1".into(), pl("Q1", "A", &["d1", "d2"]));
    w.playlists = pair_playlists(&w.rb, &w.dj, &[]).0;
    let p = w.plan(all_caps(), SyncOptions::default());
    assert_eq!(p.conflicts.len(), 1);
    let opts = SyncOptions {
        merge_playlists: true,
        ..Default::default()
    };
    let p = w.plan(all_caps(), opts.clone());
    assert!(p.conflicts.is_empty(), "{p:#?}");
    w.apply_and_advance(&p);
    assert_eq!(entries(&w.rb.playlists["P1"]), ["r0", "r1", "r2"]);
    assert_eq!(entries(&w.dj.playlists["Q1"]), ["d0", "d1", "d2"]);
    assert!(w.plan(all_caps(), opts).is_noop());
}

#[test]
fn initial_difference_requires_choice() {
    let mut w = World::new(1);
    w.rb.cues.insert("r0".into(), vec![hot(0, 1000)]);
    w.dj.cues.insert("d0".into(), vec![hot(0, 9000)]);
    let p = w.plan(all_caps(), SyncOptions::default());
    assert_eq!(p.conflicts.len(), 1);
    assert!(
        p.conflicts[0].initial,
        "a first-comparison difference is initial"
    );
    let p = w.plan(
        all_caps(),
        SyncOptions {
            initial_source_cues: Some(Side::Djay),
            ..Default::default()
        },
    );
    assert_eq!(p.ops.len(), 1);
    assert_eq!(p.ops[0].target, Side::Rekordbox);
}

#[test]
fn plan_ids_are_deterministic() {
    let mut w = World::new(1);
    w.rb.cues.insert("r0".into(), vec![hot(0, 1000)]);
    let a = w.plan(all_caps(), SyncOptions::default());
    let b = w.plan(all_caps(), SyncOptions::default());
    assert_eq!(a.plan_id, b.plan_id);
}

#[test]
fn read_only_playlists_are_still_copied_from() {
    let mut w = World::new(1);
    w.dj.playlists.insert("Q0".into(), pl("Q0", "Other", &[]));
    let mut p1 = pl("P1", "Gaps", &["r0"]);
    p1.read_only_reason = Some("entry numbering has gaps or repeats".into());
    w.rb.playlists.insert("P1".into(), p1);
    w.playlists = pair_playlists(&w.rb, &w.dj, &[]).0;
    let p = w.plan(all_caps(), creating());
    assert!(
        p.ops
            .iter()
            .any(|o| matches!(&o.action, Action::CreatePlaylist { name, .. } if name == "Gaps")),
        "{p:#?}"
    );
    w.apply_and_advance(&p);
    // A change in djay cannot go into the read-only rekordbox playlist: it
    // is listed as blocked, not silently dropped.
    w.dj.playlists.get_mut("new-Gaps").unwrap().entries.clear();
    let p = w.plan(all_caps(), creating());
    assert!(p.ops.is_empty(), "{p:#?}");
    assert_eq!(p.blocked.len(), 1, "{p:#?}");
    assert!(p.blocked[0]
        .reason
        .contains("can't be changed in rekordbox"));
}

#[test]
fn playlists_not_created_when_turned_off_are_listed() {
    let mut w = World::new(1);
    w.dj.playlists.insert("Q0".into(), pl("Q0", "Other", &[]));
    w.rb.playlists.insert("P1".into(), pl("P1", "Set", &["r0"]));
    w.playlists = pair_playlists(&w.rb, &w.dj, &[]).0;
    let p = w.plan(all_caps(), SyncOptions::default());
    assert!(p.ops.is_empty());
    assert!(
        p.blocked
            .iter()
            .any(|b| b.reason.contains("turned off in Settings")),
        "{p:#?}"
    );
}

#[test]
fn direction_off_skips_domain_completely() {
    let mut w = World::new(2);
    w.rb.cues.insert("r0".into(), vec![hot(0, 1000)]);
    w.dj.cues.insert("d0".into(), vec![hot(0, 9000)]);
    w.rb.playlists
        .insert("P1".into(), pl("P1", "Club", &["r0"]));
    w.dj.playlists.insert("Q0".into(), pl("Q0", "Other", &[]));
    w.playlists = pair_playlists(&w.rb, &w.dj, &[]).0;

    // Cues off, playlists rekordbox -> djay: no cue ops/conflicts, playlist created.
    let opts = SyncOptions {
        direction: Direction::Off,
        playlist_direction: Some(Direction::RekordboxToDjay),
        create_missing_playlists: true,
        ..Default::default()
    };
    let p = w.plan(all_caps(), opts);
    assert!(p.conflicts.is_empty(), "{p:#?}");
    assert_eq!(p.ops.len(), 1, "{p:#?}");
    assert!(matches!(
        &p.ops[0].action,
        Action::CreatePlaylist { name, .. } if name == "Club"
    ));

    // Playlists off, cues rekordbox -> djay: cue synced, no playlist ops/blocked.
    let opts = SyncOptions {
        direction: Direction::RekordboxToDjay,
        playlist_direction: Some(Direction::Off),
        create_missing_playlists: true,
        ..Default::default()
    };
    let p = w.plan(all_caps(), opts);
    assert!(p.conflicts.is_empty(), "{p:#?}");
    assert_eq!(p.ops.len(), 1, "{p:#?}");
    assert!(matches!(&p.ops[0].action, Action::UpdateCues { .. }));
    assert!(p.blocked.is_empty(), "{p:#?}");
}

#[test]
fn one_way_sync_never_creates_conflicts_even_after_concurrent_edits() {
    let mut w = World::new(3);
    w.rb.tracks.get_mut("r0").unwrap().title = Some("Track 0".into());
    w.rb.cues.insert("r0".into(), vec![hot(0, 1000)]);
    w.dj.cues.insert("d0".into(), vec![hot(0, 1000)]);
    w.rb.playlists
        .insert("P1".into(), pl("P1", "Friday", &["r0"]));
    w.dj.playlists
        .insert("Q1".into(), pl("Q1", "Friday", &["d0"]));
    w.playlists = pair_playlists(&w.rb, &w.dj, &[]).0;
    let init = w.plan(all_caps(), SyncOptions::default());
    w.apply_and_advance(&init);

    // Edit both sides concurrently after baseline.
    w.rb.cues.insert("r0".into(), vec![hot(0, 2000)]);
    w.dj.cues.insert("d0".into(), vec![hot(0, 8000)]);
    w.rb.playlists
        .insert("P1".into(), pl("P1", "Friday", &["r0", "r1"]));
    w.dj.playlists
        .insert("Q1".into(), pl("Q1", "Friday", &["d0", "d2"]));

    // One-way rekordbox -> djay: 0 conflicts, rekordbox wins on both cues and playlists.
    let opts = SyncOptions {
        direction: Direction::RekordboxToDjay,
        playlist_direction: Some(Direction::RekordboxToDjay),
        create_missing_playlists: true,
        ..Default::default()
    };
    let p = w.plan(all_caps(), opts.clone());
    assert!(p.conflicts.is_empty(), "{p:#?}");
    assert_eq!(p.ops.len(), 2, "{p:#?}");
    assert!(p.ops.iter().all(|o| o.target == Side::Djay));
    assert!(
        p.ops
            .iter()
            .any(|o| o.display_summary().contains("Track 0")),
        "human-readable cue op label: {:#?}",
        p.ops
    );
    assert!(
        p.ops.iter().any(|o| o.display_summary().contains("Friday")),
        "human-readable playlist op label: {:#?}",
        p.ops
    );
    w.apply_and_advance(&p);
    assert_eq!(w.dj.cues["d0"][0].start_us, 2_000_000);
    assert_eq!(entries(&w.dj.playlists["Q1"]), ["d0", "d1"]);
    assert!(w.plan(all_caps(), opts).is_noop());
}

#[test]
fn register_track_imports_local_rekordbox_tracks_for_playlists_and_cues() {
    let mut w = World::new(1);
    let mut local = track("r_local");
    local.title = Some("Breakbeat Anthem".into());
    local.artist = Some("DJ Test".into());
    local.album = Some("Club EP".into());
    local.duration_ms = Some(215_000);
    local.local_path = Some("/Users/dj/Music/Breakbeat Anthem.mp3".into());
    w.rb.tracks.insert("r_local".into(), local);
    w.rb.cues.insert("r_local".into(), vec![hot(0, 4200)]);

    let mut stream = track("r_stream");
    stream.title = Some("Streamed Track".into());
    stream.is_streaming = true;
    w.rb.tracks.insert("r_stream".into(), stream);
    w.rb.cues.insert("r_stream".into(), vec![]);

    w.rb.playlists.insert(
        "P1".into(),
        pl("P1", "Breakbeat", &["r0", "r_local", "r_stream"]),
    );
    w.playlists = pair_playlists(&w.rb, &w.dj, &[]).0;

    let opts = SyncOptions {
        direction: Direction::RekordboxToDjay,
        playlist_direction: Some(Direction::RekordboxToDjay),
        create_missing_playlists: true,
        ..Default::default()
    };
    let p = w.plan(all_caps(), opts.clone());
    assert!(p.conflicts.is_empty(), "{p:#?}");
    assert!(p.blocked.is_empty(), "{p:#?}");
    let reg = p
        .ops
        .iter()
        .find_map(|o| match &o.action {
            Action::RegisterTrack {
                target_native_id,
                materialize_only,
                title,
                ..
            } => Some((target_native_id.clone(), *materialize_only, title.clone())),
            _ => None,
        })
        .expect("expected RegisterTrack op for local rekordbox track");
    assert!(!reg.1, "new local track should not be materialize_only");
    assert_eq!(reg.2, "Breakbeat Anthem");
    assert_eq!(reg.0.len(), 32);

    // Playlist creation includes both d0 and the newly registered local track (leaving out streaming).
    let created_entries = p
        .ops
        .iter()
        .find_map(|o| match &o.action {
            Action::CreatePlaylist { name, entries, .. } if name == "Breakbeat" => {
                Some(entries.clone())
            }
            _ => None,
        })
        .expect("expected CreatePlaylist for Breakbeat");
    assert_eq!(created_entries, vec!["d0".to_string(), reg.0.clone()]);

    // Hot cue on the newly registered track is also planned in the same pass.
    assert!(
        p.ops.iter().any(|o| matches!(
            &o.action,
            Action::UpdateCues { track_native_id, .. } if track_native_id == &reg.0
        )),
        "expected UpdateCues for newly imported track: {p:#?}"
    );

    w.apply_and_advance(&p);
    assert_eq!(w.dj.cues[&reg.0].len(), 1);
    assert!(w.plan(all_caps(), opts).is_noop());
}

#[test]
fn register_track_runs_when_cues_are_off_and_playlists_are_rekordbox_to_djay() {
    let mut w = World::new(1);
    let mut local = track("r_local");
    local.title = Some("Warmup".into());
    local.local_path = Some("/Users/dj/Music/Warmup.wav".into());
    w.rb.tracks.insert("r_local".into(), local);
    w.rb.cues.insert("r_local".into(), vec![hot(0, 1000)]);
    w.rb.playlists
        .insert("P1".into(), pl("P1", "Warmup Set", &["r0", "r_local"]));
    w.playlists = pair_playlists(&w.rb, &w.dj, &[]).0;

    let opts = SyncOptions {
        direction: Direction::Off,
        playlist_direction: Some(Direction::RekordboxToDjay),
        create_missing_playlists: true,
        ..Default::default()
    };
    let p = w.plan(all_caps(), opts.clone());
    assert!(p.held.is_empty(), "{p:#?}");
    assert!(p
        .ops
        .iter()
        .any(|o| matches!(o.action, Action::RegisterTrack { .. })));
    assert!(!p
        .ops
        .iter()
        .any(|o| matches!(o.action, Action::UpdateCues { .. })));
    w.apply_and_advance(&p);
    assert!(w.plan(all_caps(), opts).is_noop());
}

#[test]
fn missing_media_items_and_incomplete_playlists_are_healed() {
    let mut w = World::new(1);
    w.rb.tracks.get_mut("r0").unwrap().local_path = Some("/Users/dj/Music/Tone 1.wav".into());
    w.dj.tracks.get_mut("d0").unwrap().local_path = Some("/Users/dj/Music/Tone 1.wav".into());
    w.dj.tracks.get_mut("d0").unwrap().title = Some("Tone 1".into());
    w.rb.playlists
        .insert("P1".into(), pl("P1", "Breakbeat", &["r0"]));
    w.dj.playlists
        .insert("Q1".into(), pl("Q1", "Breakbeat", &["d0"]));
    w.dj.playlist_index = Some(PlaylistIndex {
        missing_media_items: ["d0".to_string()].into(),
        incomplete_playlists: ["Q1".to_string()].into(),
        ..Default::default()
    });
    w.playlists = pair_playlists(&w.rb, &w.dj, &[]).0;

    let opts = SyncOptions {
        direction: Direction::Off,
        playlist_direction: Some(Direction::RekordboxToDjay),
        create_missing_playlists: true,
        ..Default::default()
    };
    let p = w.plan(all_caps(), opts.clone());
    assert!(p.conflicts.is_empty(), "{p:#?}");
    assert!(p.ops.iter().any(|o| matches!(
        &o.action,
        Action::RegisterTrack {
            target_native_id,
            materialize_only: true,
            ..
        } if target_native_id == "d0"
    )));
    assert!(p.ops.iter().any(|o| matches!(
        &o.action,
        Action::RepairPlaylist {
            playlist_native_id,
            ..
        } if playlist_native_id == "Q1"
    )));
    w.apply_and_advance(&p);
    assert!(w.plan(all_caps(), opts).is_noop());
}

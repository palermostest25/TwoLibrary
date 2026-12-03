//! Track reconciliation between the two libraries.
//!
//! Resolution order (first hit wins, each step needs a *unique* candidate):
//! 1. an existing verified mapping whose native records still exist;
//! 2. the same normalised local path, corroborated by metadata;
//! 3. an identical content hash (renamed or copied files), sizes compared
//!    first so that files are only hashed when they could match;
//! 4. metadata (title/artist/duration) — **suggestion only**, never merged
//!    automatically, because remixes, edits and alternate masters share it.

use crate::model::{LibrarySnapshot, Track};
use crate::paths::{compare_key, default_case_rule};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackMapping {
    pub canonical_id: Uuid,
    pub rekordbox: Option<String>,
    pub djay: Option<String>,
    /// Set once the user or a verified sync confirmed the pair.
    pub verified: bool,
    pub method: MatchMethod,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchMethod {
    ExistingMapping,
    ExactPath,
    ContentHash,
    /// Same title, artist and length, and the only such track on both sides.
    Metadata,
    UserConfirmed,
}

/// Matching options.
#[derive(Debug, Clone, Copy, Default)]
pub struct MatchOptions {
    /// Pair tracks automatically when title, artist and length agree and the
    /// pairing is unique on both sides (otherwise such pairs are suggestions).
    pub auto_metadata: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ambiguity {
    pub reason: String,
    pub rekordbox: Vec<String>,
    pub djay: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestion {
    pub rekordbox: String,
    pub djay: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MatchReport {
    pub pairs: Vec<TrackMapping>,
    pub ambiguous: Vec<Ambiguity>,
    pub suggestions: Vec<Suggestion>,
    pub unmatched_rekordbox: Vec<String>,
    pub unmatched_djay: Vec<String>,
    /// Mappings whose native record vanished. Kept, not deleted: the record may
    /// be on a disconnected drive.
    pub dormant: Vec<TrackMapping>,
}

impl MatchReport {
    pub fn by_rekordbox(&self) -> HashMap<&str, &TrackMapping> {
        self.pairs
            .iter()
            .filter_map(|m| m.rekordbox.as_deref().map(|r| (r, m)))
            .collect()
    }
    pub fn by_djay(&self) -> HashMap<&str, &TrackMapping> {
        self.pairs
            .iter()
            .filter_map(|m| m.djay.as_deref().map(|r| (r, m)))
            .collect()
    }
}

/// Lazily computes a content hash for a local path. Returning `None` means the
/// file is unavailable; such tracks are left unmatched, never guessed.
pub trait ContentHasher {
    fn hash(&mut self, local_path: &str) -> Option<String>;
}

pub struct NoHasher;
impl ContentHasher for NoHasher {
    fn hash(&mut self, _: &str) -> Option<String> {
        None
    }
}

const DURATION_TOLERANCE_MS: u64 = 2_000;

fn corroborates(a: &Track, b: &Track) -> bool {
    if let (Some(x), Some(y)) = (a.duration_ms, b.duration_ms) {
        if x.abs_diff(y) > DURATION_TOLERANCE_MS {
            return false;
        }
    }
    if let (Some(x), Some(y)) = (a.file_size, b.file_size) {
        if x != 0 && y != 0 && x != y {
            return false;
        }
    }
    true
}

/// Lower-cased, punctuation-insensitive text for metadata comparison.
pub fn norm_text(s: &Option<String>) -> Option<String> {
    let s = s.as_deref()?;
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars().flat_map(|c| c.to_lowercase()) {
        if c.is_alphanumeric() {
            if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            out.push(c);
        } else {
            space = true;
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn eligible(t: &Track) -> bool {
    !t.deleted && !t.is_streaming
}

pub fn reconcile(
    rb: &LibrarySnapshot,
    dj: &LibrarySnapshot,
    existing: &[TrackMapping],
    hasher: &mut dyn ContentHasher,
) -> MatchReport {
    reconcile_with(rb, dj, existing, hasher, MatchOptions::default())
}

pub fn reconcile_with(
    rb: &LibrarySnapshot,
    dj: &LibrarySnapshot,
    existing: &[TrackMapping],
    hasher: &mut dyn ContentHasher,
    opts: MatchOptions,
) -> MatchReport {
    let mut report = MatchReport::default();
    let mut used_rb: BTreeSet<String> = BTreeSet::new();
    let mut used_dj: BTreeSet<String> = BTreeSet::new();

    // 1. Existing mappings.
    for m in existing {
        let rb_ok = m
            .rekordbox
            .as_ref()
            .is_some_and(|id| rb.tracks.get(id).is_some_and(|t| !t.deleted));
        let dj_ok = m
            .djay
            .as_ref()
            .is_some_and(|id| dj.tracks.get(id).is_some_and(|t| !t.deleted));
        if rb_ok && dj_ok {
            used_rb.insert(m.rekordbox.clone().unwrap());
            used_dj.insert(m.djay.clone().unwrap());
            report.pairs.push(TrackMapping {
                method: MatchMethod::ExistingMapping,
                ..m.clone()
            });
        } else if m.rekordbox.is_some() && m.djay.is_some() {
            report.dormant.push(m.clone());
            // Keep the surviving half reserved so it is not re-paired with a
            // different file while the other half is merely unavailable.
            if rb_ok {
                used_rb.insert(m.rekordbox.clone().unwrap());
            }
            if dj_ok {
                used_dj.insert(m.djay.clone().unwrap());
            }
        }
    }

    // 2. Exact path.
    let mut rb_by_path: BTreeMap<String, Vec<&Track>> = BTreeMap::new();
    for t in rb
        .tracks
        .values()
        .filter(|t| eligible(t) && !used_rb.contains(&t.native_id))
    {
        if let Some(p) = &t.local_path {
            rb_by_path
                .entry(compare_key(p, default_case_rule(p)))
                .or_default()
                .push(t);
        }
    }
    let mut dj_by_path: BTreeMap<String, Vec<&Track>> = BTreeMap::new();
    for t in dj
        .tracks
        .values()
        .filter(|t| eligible(t) && !used_dj.contains(&t.native_id))
    {
        if let Some(p) = &t.local_path {
            dj_by_path
                .entry(compare_key(p, default_case_rule(p)))
                .or_default()
                .push(t);
        }
    }
    for (key, rbs) in &rb_by_path {
        let Some(djs) = dj_by_path.get(key) else {
            continue;
        };
        if rbs.len() == 1 && djs.len() == 1 {
            let (a, b) = (rbs[0], djs[0]);
            if corroborates(a, b) {
                used_rb.insert(a.native_id.clone());
                used_dj.insert(b.native_id.clone());
                report.pairs.push(TrackMapping {
                    canonical_id: Uuid::new_v4(),
                    rekordbox: Some(a.native_id.clone()),
                    djay: Some(b.native_id.clone()),
                    verified: false,
                    method: MatchMethod::ExactPath,
                });
            } else {
                report.ambiguous.push(Ambiguity {
                    reason: format!("same path but duration or size differ: {key}"),
                    rekordbox: vec![a.native_id.clone()],
                    djay: vec![b.native_id.clone()],
                });
                used_rb.insert(a.native_id.clone());
                used_dj.insert(b.native_id.clone());
            }
        } else {
            report.ambiguous.push(Ambiguity {
                reason: format!("several library entries share one path: {key}"),
                rekordbox: rbs.iter().map(|t| t.native_id.clone()).collect(),
                djay: djs.iter().map(|t| t.native_id.clone()).collect(),
            });
            used_rb.extend(rbs.iter().map(|t| t.native_id.clone()));
            used_dj.extend(djs.iter().map(|t| t.native_id.clone()));
        }
    }

    // 3. Content hash, only among equal sizes.
    let mut dj_by_size: BTreeMap<u64, Vec<&Track>> = BTreeMap::new();
    for t in dj
        .tracks
        .values()
        .filter(|t| eligible(t) && !used_dj.contains(&t.native_id))
    {
        if let (Some(sz), Some(_)) = (t.file_size, &t.local_path) {
            if sz > 0 {
                dj_by_size.entry(sz).or_default().push(t);
            }
        }
    }
    let rb_rest: Vec<&Track> = rb
        .tracks
        .values()
        .filter(|t| eligible(t) && !used_rb.contains(&t.native_id))
        .collect();
    let mut hash_cache: HashMap<String, Option<String>> = HashMap::new();
    let mut get_hash = |p: &str, hasher: &mut dyn ContentHasher| -> Option<String> {
        hash_cache
            .entry(p.to_string())
            .or_insert_with(|| hasher.hash(p))
            .clone()
    };
    for a in &rb_rest {
        let (Some(sz), Some(pa)) = (a.file_size, &a.local_path) else {
            continue;
        };
        let Some(cands) = dj_by_size.get(&sz) else {
            continue;
        };
        let cands: Vec<&&Track> = cands
            .iter()
            .filter(|t| !used_dj.contains(&t.native_id))
            .collect();
        if cands.is_empty() {
            continue;
        }
        let Some(ha) = get_hash(pa, hasher) else {
            continue;
        };
        let hits: Vec<&&Track> = cands
            .into_iter()
            .filter(|b| {
                b.local_path
                    .as_deref()
                    .and_then(|p| get_hash(p, hasher))
                    .as_deref()
                    == Some(ha.as_str())
            })
            .collect();
        match hits.len() {
            0 => {}
            1 => {
                used_rb.insert(a.native_id.clone());
                used_dj.insert(hits[0].native_id.clone());
                report.pairs.push(TrackMapping {
                    canonical_id: Uuid::new_v4(),
                    rekordbox: Some(a.native_id.clone()),
                    djay: Some(hits[0].native_id.clone()),
                    verified: false,
                    method: MatchMethod::ContentHash,
                });
            }
            _ => {
                report.ambiguous.push(Ambiguity {
                    reason: "identical file content in several djay entries".into(),
                    rekordbox: vec![a.native_id.clone()],
                    djay: hits.iter().map(|t| t.native_id.clone()).collect(),
                });
                used_rb.insert(a.native_id.clone());
            }
        }
    }

    // 4. Metadata: title + artist + length. Unique pairs are matched when the
    // option is on; everything else is a suggestion for the user to confirm.
    let close = |a: &Track, b: &Track| match (a.duration_ms, b.duration_ms) {
        (Some(x), Some(y)) => x.abs_diff(y) <= DURATION_TOLERANCE_MS,
        _ => false,
    };
    let mut dj_by_meta: BTreeMap<(String, String), Vec<&Track>> = BTreeMap::new();
    for t in dj
        .tracks
        .values()
        .filter(|t| !t.deleted && !used_dj.contains(&t.native_id))
    {
        if let (Some(ti), Some(ar)) = (norm_text(&t.title), norm_text(&t.artist)) {
            dj_by_meta.entry((ti, ar)).or_default().push(t);
        }
    }
    let mut candidates: Vec<(&Track, Vec<&Track>)> = Vec::new();
    let mut dj_claims: HashMap<&str, usize> = HashMap::new();
    for a in rb
        .tracks
        .values()
        .filter(|t| !t.deleted && !used_rb.contains(&t.native_id))
    {
        if let (Some(ti), Some(ar)) = (norm_text(&a.title), norm_text(&a.artist)) {
            let hits: Vec<&Track> = dj_by_meta
                .get(&(ti, ar))
                .into_iter()
                .flatten()
                .copied()
                .filter(|b| close(a, b))
                .collect();
            for b in &hits {
                *dj_claims.entry(b.native_id.as_str()).or_default() += 1;
            }
            if !hits.is_empty() {
                candidates.push((a, hits));
            }
        }
    }
    for (a, hits) in candidates {
        let unique = hits.len() == 1 && dj_claims.get(hits[0].native_id.as_str()) == Some(&1);
        if unique && opts.auto_metadata && !used_dj.contains(&hits[0].native_id) {
            used_rb.insert(a.native_id.clone());
            used_dj.insert(hits[0].native_id.clone());
            report.pairs.push(TrackMapping {
                canonical_id: Uuid::new_v4(),
                rekordbox: Some(a.native_id.clone()),
                djay: Some(hits[0].native_id.clone()),
                verified: false,
                method: MatchMethod::Metadata,
            });
            continue;
        }
        for b in hits {
            report.suggestions.push(Suggestion {
                rekordbox: a.native_id.clone(),
                djay: b.native_id.clone(),
                reason: if unique {
                    "same title, artist and length".into()
                } else {
                    "same title, artist and length, but more than one candidate".into()
                },
            });
        }
    }

    report.unmatched_rekordbox = rb
        .tracks
        .values()
        .filter(|t| !t.deleted && !used_rb.contains(&t.native_id))
        .map(|t| t.native_id.clone())
        .collect();
    report.unmatched_djay = dj
        .tracks
        .values()
        .filter(|t| !t.deleted && !used_dj.contains(&t.native_id))
        .map(|t| t.native_id.clone())
        .collect();
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Side, SourceInfo};

    fn track(id: &str, path: Option<&str>, dur: u64, size: u64) -> Track {
        Track {
            native_id: id.into(),
            title: Some(format!("T{id}")),
            artist: Some("A".into()),
            duration_ms: Some(dur),
            file_size: Some(size),
            local_path: path.map(String::from),
            location_raw: path.map(String::from),
            ..Default::default()
        }
    }

    fn snap(side: Side, tracks: Vec<Track>) -> LibrarySnapshot {
        let mut s = LibrarySnapshot::empty(side, SourceInfo::default());
        for t in tracks {
            s.tracks.insert(t.native_id.clone(), t);
        }
        s
    }

    struct MapHasher(HashMap<String, String>, usize);
    impl ContentHasher for MapHasher {
        fn hash(&mut self, p: &str) -> Option<String> {
            self.1 += 1;
            self.0.get(p).cloned()
        }
    }

    #[test]
    fn path_hash_and_ambiguity() {
        let rb = snap(
            Side::Rekordbox,
            vec![
                track("1", Some("/m/a.mp3"), 1000, 10),
                track("2", Some("/m/b.mp3"), 1000, 20),
                track("3", Some("/m/dup.mp3"), 1000, 30),
                track("4", Some("/m/len.mp3"), 1000, 40),
            ],
        );
        let dj = snap(
            Side::Djay,
            vec![
                track("x", Some("/M/A.mp3"), 1500, 10),
                track("y", Some("/other/b-renamed.mp3"), 1000, 20),
                track("d1", Some("/m/dup.mp3"), 1000, 30),
                track("d2", Some("/m/dup.mp3"), 1000, 30),
                track("l", Some("/m/len.mp3"), 9000, 40),
            ],
        );
        let mut h = MapHasher(
            [
                ("/m/b.mp3".to_string(), "h".to_string()),
                ("/other/b-renamed.mp3".to_string(), "h".to_string()),
            ]
            .into(),
            0,
        );
        let r = reconcile(&rb, &dj, &[], &mut h);
        let pairs: Vec<_> = r
            .pairs
            .iter()
            .map(|p| {
                (
                    p.rekordbox.clone().unwrap(),
                    p.djay.clone().unwrap(),
                    p.method,
                )
            })
            .collect();
        // "/m/a.mp3" vs "/M/A.mp3" is case-sensitive on a generic POSIX path: no match.
        assert!(pairs.contains(&("2".into(), "y".into(), MatchMethod::ContentHash)));
        assert_eq!(r.ambiguous.len(), 2, "{:?}", r.ambiguous);
        assert!(r.unmatched_rekordbox.contains(&"1".to_string()));
    }

    #[test]
    fn existing_mapping_survives_and_dormant() {
        let rb = snap(
            Side::Rekordbox,
            vec![track("1", Some("/Users/a/x.mp3"), 1000, 1)],
        );
        let dj = snap(
            Side::Djay,
            vec![track("q", Some("/Users/a/X.mp3"), 1000, 1)],
        );
        let m = TrackMapping {
            canonical_id: Uuid::new_v4(),
            rekordbox: Some("1".into()),
            djay: Some("gone".into()),
            verified: true,
            method: MatchMethod::ExactPath,
        };
        let r = reconcile(&rb, &dj, std::slice::from_ref(&m), &mut NoHasher);
        assert_eq!(r.dormant, vec![m]);
        // rekordbox "1" stays reserved for its dormant partner.
        assert!(r.pairs.is_empty());
    }

    #[test]
    fn mac_paths_case_insensitive() {
        let rb = snap(
            Side::Rekordbox,
            vec![track("1", Some("/Users/a/x.mp3"), 1000, 1)],
        );
        let dj = snap(
            Side::Djay,
            vec![track("q", Some("/Users/a/X.mp3"), 1000, 1)],
        );
        let r = reconcile(&rb, &dj, &[], &mut NoHasher);
        assert_eq!(r.pairs.len(), 1);
        assert_eq!(r.pairs[0].method, MatchMethod::ExactPath);
    }

    #[test]
    fn metadata_only_suggests() {
        let rb = snap(Side::Rekordbox, vec![track("1", Some("/m/a.mp3"), 1000, 1)]);
        let mut t = track("q", Some("/n/z.mp3"), 1000, 2);
        t.title = Some("t1".into());
        let dj = snap(Side::Djay, vec![t]);
        let r = reconcile(&rb, &dj, &[], &mut NoHasher);
        assert!(r.pairs.is_empty());
        assert_eq!(r.suggestions.len(), 1);
    }

    #[test]
    fn metadata_pairs_only_unique_matches_when_enabled() {
        let mk = |id: &str, title: &str, dur: u64| {
            let mut t = track(id, None, dur, 0);
            t.title = Some(title.into());
            t
        };
        let rb = snap(
            Side::Rekordbox,
            vec![
                mk("1", "Song (Extended Mix)", 300_000),
                mk("2", "Dup", 100_000),
                mk("3", "Dup", 100_500),
            ],
        );
        let dj = snap(
            Side::Djay,
            vec![
                mk("a", "song  extended mix", 301_000),
                mk("b", "Dup", 100_000),
            ],
        );
        let r = reconcile_with(
            &rb,
            &dj,
            &[],
            &mut NoHasher,
            MatchOptions {
                auto_metadata: true,
            },
        );
        assert_eq!(r.pairs.len(), 1);
        assert_eq!(r.pairs[0].rekordbox.as_deref(), Some("1"));
        assert_eq!(r.pairs[0].method, MatchMethod::Metadata);
        // "Dup" has two rekordbox candidates: suggestions, not pairs.
        assert_eq!(r.suggestions.len(), 2);
    }
}

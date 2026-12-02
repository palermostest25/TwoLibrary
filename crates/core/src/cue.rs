//! Cue model.
//!
//! Positions are integer microseconds. Each cue keeps the native
//! representation it was read from ([`NativeCue`]) so that values TwoLibrary
//! does not understand survive untouched, and so that a side's change can be
//! detected exactly (by comparing native against native) rather than through a
//! lossy conversion.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CueKind {
    /// Hot cue point on a pad.
    HotCue,
    /// Hot cue that stores a loop (pad triggers the loop).
    HotLoop,
    /// Memory cue (no pad).
    MemoryCue,
    /// Saved loop without a pad.
    MemoryLoop,
}

impl CueKind {
    pub fn is_hot(self) -> bool {
        matches!(self, CueKind::HotCue | CueKind::HotLoop)
    }
    pub fn is_loop(self) -> bool {
        matches!(self, CueKind::HotLoop | CueKind::MemoryLoop)
    }
}

/// A colour as the source app stores it, plus an RGB value when the palette is
/// known. Mapping between palettes is only done through validated tables.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CueColor {
    /// Palette identifier, e.g. `rekordbox.hotcue` or `djay.index`.
    pub palette: String,
    pub value: i64,
    pub rgb: Option<[u8; 3]>,
}

/// Opaque native fields, preserved verbatim.
pub type NativeFields = BTreeMap<String, String>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cue {
    pub kind: CueKind,
    /// 0-based pad index for hot cues (A=0 ... H=7). `None` for memory cues.
    pub slot: Option<u8>,
    pub start_us: i64,
    pub end_us: Option<i64>,
    pub label: Option<String>,
    pub color: Option<CueColor>,
    /// Stable native identifier of the cue record where one exists.
    pub source_key: Option<String>,
    /// Native fields not represented above, kept for round trips.
    #[serde(default)]
    pub native: NativeFields,
}

/// Identity of a cue for three-way comparison. Hot cues are identified by
/// their pad; memory cues (which have no pad) by their position, rounded to the
/// millisecond.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum CueSlotKey {
    Hot(u8),
    Memory { start_ms: i64, is_loop: bool },
}

impl std::fmt::Display for CueSlotKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CueSlotKey::Hot(s) => write!(f, "hot cue {}", slot_letter(*s)),
            CueSlotKey::Memory { start_ms, is_loop } => {
                write!(
                    f,
                    "memory {} at {}",
                    if *is_loop { "loop" } else { "cue" },
                    format_ms(*start_ms)
                )
            }
        }
    }
}

pub fn slot_letter(slot: u8) -> char {
    if slot < 26 {
        (b'A' + slot) as char
    } else {
        '?'
    }
}

pub fn format_ms(ms: i64) -> String {
    let neg = ms < 0;
    let ms = ms.abs();
    format!(
        "{}{}:{:02}.{:03}",
        if neg { "-" } else { "" },
        ms / 60_000,
        (ms / 1000) % 60,
        ms % 1000
    )
}

impl Cue {
    pub fn key(&self) -> CueSlotKey {
        match (self.kind.is_hot(), self.slot) {
            (true, Some(s)) => CueSlotKey::Hot(s),
            _ => CueSlotKey::Memory {
                start_ms: div_round(self.start_us, 1000),
                is_loop: self.kind.is_loop(),
            },
        }
    }

    /// Semantic equality across apps: same kind/slot, positions within
    /// `tolerance_us`, same label. Colours are compared only when both carry an
    /// RGB value, because palettes differ between apps.
    pub fn equivalent(&self, other: &Cue, tolerance_us: i64) -> bool {
        self.kind == other.kind
            && self.slot == other.slot
            && (self.start_us - other.start_us).abs() <= tolerance_us
            && match (self.end_us, other.end_us) {
                (Some(a), Some(b)) => (a - b).abs() <= tolerance_us,
                (None, None) => true,
                _ => false,
            }
            && norm_label(&self.label) == norm_label(&other.label)
            && match (
                self.color.as_ref().and_then(|c| c.rgb),
                other.color.as_ref().and_then(|c| c.rgb),
            ) {
                (Some(a), Some(b)) => a == b,
                _ => true,
            }
    }
}

fn norm_label(l: &Option<String>) -> Option<&str> {
    l.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// Integer division rounding half away from zero.
pub fn div_round(n: i64, d: i64) -> i64 {
    if (n >= 0) == (d >= 0) {
        (n + d / 2) / d
    } else {
        (n - d / 2) / d
    }
}

/// Cross-app position tolerance. djay stores positions as 32-bit floats in
/// seconds (about 60 µs resolution at 10 minutes); rekordbox in milliseconds.
pub const CROSS_APP_TOLERANCE_US: i64 = 1_000;

/// Cues of one track keyed by slot. Two cues claiming the same key on one side
/// are reported as a duplicate and the track is not merged.
pub fn index_cues(cues: &[Cue]) -> Result<BTreeMap<CueSlotKey, Cue>, CueSlotKey> {
    let mut out = BTreeMap::new();
    for c in cues {
        if out.insert(c.key(), c.clone()).is_some() {
            return Err(c.key());
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn keys_and_equivalence() {
        let a = hot(2, 1000);
        let mut b = hot(2, 1000);
        b.start_us += 400;
        assert_eq!(a.key(), CueSlotKey::Hot(2));
        assert!(a.equivalent(&b, CROSS_APP_TOLERANCE_US));
        b.start_us += 2000;
        assert!(!a.equivalent(&b, CROSS_APP_TOLERANCE_US));
        assert_eq!(a.key().to_string(), "hot cue C");
    }

    #[test]
    fn duplicate_slot_detected() {
        assert!(index_cues(&[hot(0, 1), hot(0, 2)]).is_err());
        assert_eq!(index_cues(&[hot(0, 1), hot(1, 2)]).unwrap().len(), 2);
    }

    #[test]
    fn rounding() {
        assert_eq!(div_round(1499, 1000), 1);
        assert_eq!(div_round(1500, 1000), 2);
        assert_eq!(div_round(-1500, 1000), -2);
        assert_eq!(format_ms(61_005), "1:01.005");
    }
}

//! Three-way merge primitives.
//!
//! A change is detected by comparing a side's current value against the same
//! side's last reconciled value, never by timestamps. When both sides changed
//! the same thing differently the result is a conflict; there is no silent
//! last-writer-wins.

use std::fmt::Debug;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Merge3<T> {
    /// Neither side changed.
    Unchanged,
    /// Only side A changed; B should take A's value.
    TakeA(T),
    /// Only side B changed; A should take B's value.
    TakeB(T),
    /// Both changed to equal values; nothing to write.
    Converged(T),
    /// Both changed differently.
    Conflict { a: T, b: T },
}

pub fn merge3<T: PartialEq + Clone>(base: &T, a: &T, b: &T) -> Merge3<T> {
    let ca = a != base;
    let cb = b != base;
    match (ca, cb) {
        (false, false) => Merge3::Unchanged,
        (true, false) => Merge3::TakeA(a.clone()),
        (false, true) => Merge3::TakeB(b.clone()),
        (true, true) if a == b => Merge3::Converged(a.clone()),
        (true, true) => Merge3::Conflict {
            a: a.clone(),
            b: b.clone(),
        },
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SequenceConflict {
    /// Index in the base where the conflicting region starts.
    pub base_start: usize,
    pub base_len: usize,
    pub a_len: usize,
    pub b_len: usize,
}

/// Largest middle section (after trimming common prefix and suffix) that is
/// merged with a quadratic LCS. Larger simultaneous rewrites become conflicts.
pub const MAX_LCS_CELLS: usize = 4_000_000;

/// Three-way merge of ordered sequences that may contain repeats (playlist
/// entries). Non-overlapping insertions, removals and moves made on different
/// sides combine; overlapping edits are a conflict.
pub fn diff3<T: PartialEq + Clone + Debug>(
    base: &[T],
    a: &[T],
    b: &[T],
) -> Result<Vec<T>, SequenceConflict> {
    if a == base {
        return Ok(b.to_vec());
    }
    if b == base || a == b {
        return Ok(a.to_vec());
    }
    let ma = lcs_map(base, a).ok_or(SequenceConflict {
        base_start: 0,
        base_len: base.len(),
        a_len: a.len(),
        b_len: b.len(),
    })?;
    let mb = lcs_map(base, b).ok_or(SequenceConflict {
        base_start: 0,
        base_len: base.len(),
        a_len: a.len(),
        b_len: b.len(),
    })?;
    let mut out = Vec::with_capacity(a.len().max(b.len()));
    let (mut o, mut ia, mut ib) = (0usize, 0usize, 0usize);
    loop {
        // Next base index that is stable in both.
        let mut sync = None;
        for k in o..base.len() {
            if let (Some(x), Some(y)) = (ma[k], mb[k]) {
                if x >= ia && y >= ib {
                    sync = Some((k, x, y));
                    break;
                }
            }
        }
        let (ko, ka, kb) = sync.unwrap_or((base.len(), a.len(), b.len()));
        let cb_ = &base[o..ko];
        let ca = &a[ia..ka];
        let cbb = &b[ib..kb];
        if ca == cb_ {
            out.extend_from_slice(cbb);
        } else if cbb == cb_ || ca == cbb {
            out.extend_from_slice(ca);
        } else {
            return Err(SequenceConflict {
                base_start: o,
                base_len: cb_.len(),
                a_len: ca.len(),
                b_len: cbb.len(),
            });
        }
        match sync {
            Some((k, x, y)) => {
                out.push(base[k].clone());
                o = k + 1;
                ia = x + 1;
                ib = y + 1;
            }
            None => break,
        }
    }
    Ok(out)
}

/// For each base index, the index in `other` it is matched to by an LCS.
fn lcs_map<T: PartialEq>(base: &[T], other: &[T]) -> Option<Vec<Option<usize>>> {
    let mut map = vec![None; base.len()];
    let mut pre = 0;
    while pre < base.len() && pre < other.len() && base[pre] == other[pre] {
        map[pre] = Some(pre);
        pre += 1;
    }
    let mut suf = 0;
    while suf < base.len() - pre
        && suf < other.len() - pre
        && base[base.len() - 1 - suf] == other[other.len() - 1 - suf]
    {
        map[base.len() - 1 - suf] = Some(other.len() - 1 - suf);
        suf += 1;
    }
    let bm = &base[pre..base.len() - suf];
    let om = &other[pre..other.len() - suf];
    let (n, m) = (bm.len(), om.len());
    if n == 0 || m == 0 {
        return Some(map);
    }
    if n.saturating_mul(m) > MAX_LCS_CELLS {
        return None;
    }
    // dp[i][j] = LCS length of bm[i..], om[j..]
    let w = m + 1;
    let mut dp = vec![0u32; (n + 1) * w];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i * w + j] = if bm[i] == om[j] {
                dp[(i + 1) * w + j + 1] + 1
            } else {
                dp[(i + 1) * w + j].max(dp[i * w + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if bm[i] == om[j] {
            map[pre + i] = Some(pre + j);
            i += 1;
            j += 1;
        } else if dp[(i + 1) * w + j] >= dp[i * w + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    Some(map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn scalar() {
        assert_eq!(merge3(&1, &1, &1), Merge3::Unchanged);
        assert_eq!(merge3(&1, &2, &1), Merge3::TakeA(2));
        assert_eq!(merge3(&1, &1, &3), Merge3::TakeB(3));
        assert_eq!(merge3(&1, &2, &2), Merge3::Converged(2));
        assert_eq!(merge3(&1, &2, &3), Merge3::Conflict { a: 2, b: 3 });
    }

    #[test]
    fn independent_edits_merge() {
        let base = vec![1, 2, 3, 4, 5];
        let a = vec![0, 1, 2, 3, 4, 5]; // insert at front
        let b = vec![1, 2, 3, 5, 6]; // remove 4, append 6
        assert_eq!(diff3(&base, &a, &b).unwrap(), vec![0, 1, 2, 3, 5, 6]);
    }

    #[test]
    fn duplicates_survive() {
        let base = vec![1, 2, 1];
        let a = vec![1, 2, 1, 1];
        let b = vec![3, 1, 2, 1];
        assert_eq!(diff3(&base, &a, &b).unwrap(), vec![3, 1, 2, 1, 1]);
    }

    #[test]
    fn overlapping_edit_conflicts() {
        let base = vec![1, 2, 3];
        let a = vec![1, 9, 3];
        let b = vec![1, 8, 3];
        assert!(diff3(&base, &a, &b).is_err());
        // Overlapping reorders also conflict.
        let a = vec![2, 1, 3];
        let b = vec![1, 3, 2];
        assert!(diff3(&base, &a, &b).is_err());
    }

    proptest! {
        #[test]
        fn one_sided_change_is_taken(base in proptest::collection::vec(0u8..6, 0..30), a in proptest::collection::vec(0u8..6, 0..30)) {
            prop_assert_eq!(diff3(&base, &a, &base).unwrap(), a.clone());
            prop_assert_eq!(diff3(&base, &base, &a).unwrap(), a);
        }

        #[test]
        fn merge_contains_no_foreign_elements(base in proptest::collection::vec(0u8..5, 0..20),
                                              a in proptest::collection::vec(0u8..5, 0..20),
                                              b in proptest::collection::vec(0u8..5, 0..20)) {
            if let Ok(m) = diff3(&base, &a, &b) {
                for x in &m {
                    prop_assert!(base.contains(x) || a.contains(x) || b.contains(x));
                }
            }
        }
    }
}

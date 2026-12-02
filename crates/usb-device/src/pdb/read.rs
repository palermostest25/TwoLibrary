// Vendored from baken-export (https://github.com/M-Igashi/baken), commit
// 7efa66085d209f9f44bd231ce63d05a2a88a8e18, crates/baken-export/src/pdb/.
// Copyright (c) 2025 Jesse Pinkman (JPHFA). MIT License; see
// THIRD_PARTY_NOTICES.md. Local changes: removed dependencies on the rest of
// baken-export (layout root, My Tag defaults, fixture-based tests).

//! Reading the `export.pdb` already on a stick: what a new export carries
//! over from it (issues #286, #289, #290), and nothing else. Rows a player
//! or rekordbox deleted stay on their pages with their presence bit cleared;
//! only live rows count.

use std::collections::HashMap;

use super::fixed::{self, Preferences};
use super::page::{HEAP_START, PAGE_LEN};
use super::string::decode;
use super::Export;

const TRACKS: u32 = 0;
const COLORS: u32 = 6;
const HISTORY_LISTS: u32 = 11;
const HISTORY_ENTRIES: u32 = 12;
const COLUMNS: u32 = 16;
const CATEGORIES: u32 = 17;
const SORTS: u32 = 18;
const PROPERTY: u32 = 19;

/// Play history a player recorded on the stick (tables 11 and 12). rekordbox
/// imports it from there. The export carries it into the new `export.pdb`
/// for the tracks that stay on the stick (issue #286).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerHistory {
    /// Names of the live history lists, e.g. `HISTORY 001`.
    pub lists: Vec<String>,
    /// Live entries (one per play) over all lists.
    pub entries: usize,
    /// Plays of tracks the plan does not put on the stick, which cannot be
    /// carried over; set by the planner.
    pub dropped: usize,
    /// `(id, name)` of each live list.
    list_rows: Vec<(u32, String)>,
    /// `(stick path of the track, list id, entry index)`; the path is `None`
    /// when no live track row has the entry's id.
    entry_rows: Vec<(Option<String>, u32, u32)>,
}

impl PlayerHistory {
    /// `None` when `pdb` holds no live history or does not parse.
    pub fn read(pdb: &[u8]) -> Option<Self> {
        let list_rows: Vec<(u32, String)> = live_rows(pdb, HISTORY_LISTS)?
            .into_iter()
            .filter_map(|row| Some((u32_at(row, 0)?, decode(row, 4)?.0)))
            .collect();
        let entries = live_rows(pdb, HISTORY_ENTRIES)?;
        if list_rows.is_empty() && entries.is_empty() {
            return None;
        }
        let paths: HashMap<u32, String> = track_rows(pdb)
            .into_iter()
            .map(|t| (t.id, t.path))
            .collect();
        let entry_rows: Vec<_> = entries
            .into_iter()
            .filter_map(|row| {
                let track = u32_at(row, 0)?;
                Some((paths.get(&track).cloned(), u32_at(row, 4)?, u32_at(row, 8)?))
            })
            .collect();
        Some(PlayerHistory {
            lists: list_rows.iter().map(|(_, name)| name.clone()).collect(),
            entries: entry_rows.len(),
            dropped: 0,
            list_rows,
            entry_rows,
        })
    }

    /// Put the history into `model`, each play moved to the id its track has
    /// there (matched by stick path). Plays of tracks `model` lacks are left
    /// out, the rest of a list is numbered again from 1 in its order, and a
    /// list left without plays goes too. Returns the plays left out.
    pub fn carry_into(&self, model: &mut Export) -> usize {
        let ids: HashMap<&str, u32> = model
            .tracks
            .iter()
            .map(|t| (t.file_path.as_str(), t.id))
            .collect();
        model.history_lists.clear();
        model.history_entries.clear();
        for (list, name) in &self.list_rows {
            let mut plays: Vec<(u32, u32)> = self
                .entry_rows
                .iter()
                .filter(|(_, l, _)| l == list)
                .filter_map(|(path, _, index)| Some((*index, *ids.get(path.as_deref()?)?)))
                .collect();
            if plays.is_empty() {
                continue;
            }
            plays.sort_by_key(|&(index, _)| index);
            model.history_lists.push((*list, name.clone()));
            model.history_entries.extend(
                plays
                    .into_iter()
                    .zip(1..)
                    .map(|((_, track), index)| (track, *list, index)),
            );
        }
        // Saturating: two lists sharing an id carry an entry once each.
        self.entries.saturating_sub(model.history_entries.len())
    }
}

/// [`Preferences`] as the stick's `export.pdb` holds them, with the parts it
/// holds in a form baken does not know (or not at all) left at rekordbox's
/// defaults and named in the second value. `None` when `pdb` does not parse.
pub fn preferences(pdb: &[u8]) -> Option<(Preferences, Vec<&'static str>)> {
    u32_at(pdb, 0x08).filter(|&n| n > PROPERTY)?;
    let mut prefs = Preferences::default();
    let mut unreadable = Vec::new();

    let colors = live_rows(pdb, COLORS).and_then(|rows| {
        let mut c: Vec<(u8, String)> = rows
            .into_iter()
            .map(|r| {
                let id = *r.get(4)?;
                (r.get(..4)? == [0; 4] && r.get(5..8)? == [id, 0, 0])
                    .then(|| Some((id, decode(r, 8)?.0)))?
            })
            .collect::<Option<_>>()?;
        c.sort_by_key(|&(id, _)| id);
        c.iter().map(|&(id, _)| id).eq(1..=8).then_some(c)
    });
    match colors {
        Some(c) => prefs.colors = c,
        None => unreadable.push("colour names"),
    }

    let columns = live_rows(pdb, COLUMNS).and_then(|rows| {
        rows.into_iter()
            .map(|r| Some((u16_at(r, 0)? as u16, u16_at(r, 2)? as u16, decode(r, 4)?.0)))
            .collect::<Option<Vec<_>>>()
            .filter(|c| !c.is_empty() && distinct(c.iter().map(|c| c.0)))
    });
    match columns {
        Some(c) => prefs.columns = c,
        None => unreadable.push("browse columns"),
    }

    // Bytes 1, 3 and 7 are the high bytes of small numbers in every row seen.
    let small = |r: &[u8]| -> Option<[u8; 8]> {
        let r: [u8; 8] = r.get(..8)?.try_into().ok()?;
        (r[1] == 0 && r[3] == 0 && r[7] == 0).then_some(r)
    };
    for (table, what, slot) in [
        (CATEGORIES, fixed::CATEGORY_LIST, &mut prefs.categories),
        (SORTS, fixed::SORT_LIST, &mut prefs.sorts),
    ] {
        let rows = live_rows(pdb, table).and_then(|rows| {
            rows.into_iter()
                .map(small)
                .collect::<Option<Vec<_>>>()
                // Byte 2 is the row's id, OneLibrary's primary key.
                .filter(|rows| !rows.is_empty() && distinct(rows.iter().map(|r| r[2])))
        });
        match rows {
            Some(rows) => *slot = rows,
            None => unreadable.push(what),
        }
    }

    let colour = live_rows(pdb, PROPERTY).and_then(|rows| match rows.as_slice() {
        [r] if u16_at(r, 0) == Some(0x0280) => match r.get(8..12)? {
            &[0, colour, 0, 0] => Some(colour),
            _ => None,
        },
        _ => None,
    });
    match colour {
        Some(c) => prefs.display = [0, c, 0, 0],
        None => unreadable.push("background colour"),
    }
    Some((prefs, unreadable))
}

/// The artwork id of every track on the stick that has one, by stick path,
/// so that a track keeps its id and its files stay as they are (issue #290).
pub fn artwork_ids(pdb: &[u8]) -> HashMap<String, u32> {
    track_rows(pdb)
        .into_iter()
        .filter(|t| t.artwork_id != 0)
        .map(|t| (t.path, t.artwork_id))
        .collect()
}

struct TrackRow {
    id: u32,
    artwork_id: u32,
    path: String,
}

/// The live track rows' id, artwork id and stick path (string 20). Rows of
/// another layout are passed over.
fn track_rows(pdb: &[u8]) -> Vec<TrackRow> {
    live_rows(pdb, TRACKS)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|r| {
            (u16_at(r, 0)? == 0x24).then_some(())?;
            Some(TrackRow {
                id: u32_at(r, 0x48)?,
                artwork_id: u32_at(r, 0x1c)?,
                path: decode(r, u16_at(r, 0x5e + 2 * 20)?)?.0,
            })
        })
        .collect()
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u16_at(b: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?) as usize)
}

/// The live rows of `table`, following its page chain from the file header.
/// `None` when the table is not listed or a page lies outside the file.
fn live_rows(pdb: &[u8], table: u32) -> Option<Vec<&[u8]>> {
    let tables = u32_at(pdb, 0x08)? as usize;
    let (first, last) = (0..tables.min(64)).find_map(|i| {
        let o = 0x1c + 16 * i;
        (u32_at(pdb, o)? == table).then(|| Some((u32_at(pdb, o + 8)?, u32_at(pdb, o + 12)?)))?
    })?;
    let mut rows = Vec::new();
    let mut index = first as usize;
    for _ in 0..pdb.len() / PAGE_LEN {
        let page = pdb.get(index * PAGE_LEN..(index + 1) * PAGE_LEN)?;
        if page[0x1b] & 0x40 == 0 && u32_at(page, 0x08)? == table {
            let n = (page[0x18] as usize | (page[0x19] as usize) << 8) & 0x1fff;
            for r in 0..n {
                let base = PAGE_LEN.checked_sub((r / 16) * 36)?;
                if u16_at(page, base.checked_sub(4)?)? >> (r % 16) & 1 == 0 {
                    continue;
                }
                let off = u16_at(page, base.checked_sub(6 + 2 * (r % 16))?)?;
                rows.push(page.get(HEAP_START + off..)?);
            }
        }
        if index == last as usize {
            return Some(rows);
        }
        index = u32_at(page, 0x0c)? as usize;
    }
    None
}

/// Whether no id comes twice. A table with a repeated id is damaged, and
/// its rows would collide on OneLibrary's primary keys.
fn distinct<T: Eq + std::hash::Hash>(ids: impl Iterator<Item = T>) -> bool {
    let mut seen = std::collections::HashSet::new();
    ids.into_iter().all(|id| seen.insert(id))
}

//! Persistent YapDatabase views, secondary index and relationship edges for
//! djay Pro's playlist browser.
//!
//! A row in `database2` alone does not appear in djay Pro's playlist browser:
//! djay renders its sidebar from `view_mediaItemPlaylistsView`, playlist tracks
//! from `view_mediaItemPlaylistView`, names from
//! `secondaryIndex_mediaItemPlaylistIndex`, and parent/child/item links from
//! `relationship_relationship`.
//!
//! This module audits those tables independently of TSAF blobs, classifies
//! unlisted or inconsistent playlist records so they can be repaired safely
//! without duplicating data, and updates all four structures atomically inside
//! `guarded_write`'s SQLite transaction.

use crate::library::{Collections, RecordFacts};
use rusqlite::{params, types::Value, Connection, OptionalExtension};
use std::collections::{BTreeMap, BTreeSet};
use twolibrary_core::model::{LibrarySnapshot, PlaylistIndex, PlaylistKind};
use twolibrary_core::plan::{Action, Op};
use twolibrary_platform::sqlite::{has_table, table_columns};
use twolibrary_platform::txn::TxnError;

pub const ROOT: &str = "mediaItemPlaylist-root";
pub const LOC_INDEX: &str = "secondaryIndex_mediaItemLocationIndex";
const LISTS: &str = "view_mediaItemPlaylistsView";
const ITEMS: &str = "view_mediaItemPlaylistView";
const NAMES: &str = "secondaryIndex_mediaItemPlaylistIndex";
const EDGES: &str = "relationship_relationship";

/// Derived YapDatabase extensions in djay Pro whose `versionTag` in `yap2`
/// is reset to `'0'` after modifying tracks or playlists so djay rebuilds
/// All Music, FTS search, secondary indexes, and views natively on next launch.
/// Never includes `cloudKit`, `databaseInfo`, `contentPacks`, or `queues`.
pub const DERIVED_EXTENSIONS: &[&str] = &[
    "mediaView",
    "mediaItemsView",
    "mediaItemOriginalSourceView",
    "mediaItemIndex",
    "mediaItemLocationIndex",
    "mediaItemUserDataIndex",
    "mediaItemTitleIDSearchIndex",
    "mediaItemAnalyzedDataIndex",
    "mediaItemKeySignatureIndexView",
    "searchIndex",
    "relationship",
    "mediaItemPlaylistsView",
    "mediaItemPlaylistView",
    "mediaItemPlaylistIndex",
    "recentlyAddedMediaItemsView",
];

const MAX_PAGE_SIZE: usize = 50;

type Result<T> = std::result::Result<T, TxnError>;

fn invalid(reason: &str) -> TxnError {
    TxnError::Precondition(format!(
        "Cannot verify the djay playlist index ({reason}). Playlist sync is paused so nothing is corrupted."
    ))
}

#[derive(Debug, Clone)]
struct Page {
    group: String,
    prev: Option<String>,
    ids: Vec<i64>,
}

#[derive(Default)]
struct View {
    pages: BTreeMap<String, Page>,
    groups: BTreeMap<String, Vec<i64>>,
    tail: BTreeMap<String, String>,
    membership: BTreeMap<i64, String>,
    rowid_page: BTreeMap<i64, String>,
}

type GroupPages = BTreeMap<Option<String>, (String, Vec<i64>)>;

impl View {
    fn read(db: &Connection, table: &str) -> Result<Self> {
        let page_tbl = format!("{table}_page");
        let map_tbl = format!("{table}_map");
        if table_columns(db, &page_tbl)? != ["pageKey", "group", "prevPageKey", "count", "data"]
            || table_columns(db, &map_tbl)? != ["rowid", "pageKey"]
        {
            return Err(invalid("missing or unsupported view tables"));
        }
        let mut out = Self::default();
        let mut links: BTreeMap<String, GroupPages> = BTreeMap::new();
        let mut inverse: BTreeMap<i64, String> = BTreeMap::new();
        let mut st = db.prepare(&format!(
            r#"SELECT pageKey, "group", prevPageKey, count, data FROM "{page_tbl}""#
        ))?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let key: String = r.get(0)?;
            let group: String = r.get(1)?;
            // YapDatabase treats both SQL NULL and zero-length text as the head page.
            let prev: Option<String> = r.get::<_, Option<String>>(2)?.filter(|s| !s.is_empty());
            let n: i64 = r.get(3)?;
            let bytes: Vec<u8> = r.get::<_, Option<Vec<u8>>>(4)?.unwrap_or_default();
            if bytes.len() % 8 != 0 || n < 0 || n != (bytes.len() / 8) as i64 {
                return Err(invalid("invalid page length"));
            }
            let mut ids = Vec::with_capacity(bytes.len() / 8);
            for b in bytes.chunks_exact(8) {
                let id = i64::from_le_bytes(b.try_into().unwrap());
                if inverse.insert(id, key.clone()).is_some() {
                    return Err(invalid("duplicate page member"));
                }
                out.membership.insert(id, group.clone());
                out.rowid_page.insert(id, key.clone());
                ids.push(id);
            }
            out.pages.insert(
                key.clone(),
                Page {
                    group: group.clone(),
                    prev: prev.clone(),
                    ids: ids.clone(),
                },
            );
            if links
                .entry(group)
                .or_default()
                .insert(prev, (key, ids))
                .is_some()
            {
                return Err(invalid("branched page chain"));
            }
        }
        for (group, mut pages) in links {
            let mut prev = None;
            let members = out.groups.entry(group.clone()).or_default();
            while let Some((key, ids)) = pages.remove(&prev) {
                members.extend(ids);
                prev = Some(key);
            }
            if !pages.is_empty() {
                return Err(invalid("broken page chain"));
            }
            if let Some(key) = prev {
                out.tail.insert(group, key);
            }
        }
        let mut st = db.prepare(&format!(r#"SELECT rowid, pageKey FROM "{map_tbl}""#))?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let rid: i64 = r.get(0)?;
            let pk: String = r.get(1)?;
            if inverse.remove(&rid) != Some(pk) {
                return Err(invalid("map disagrees with pages"));
            }
        }
        if !inverse.is_empty() {
            return Err(invalid("missing page mapping"));
        }
        Ok(out)
    }

    fn next_page(&self, page_key: &str) -> Option<String> {
        self.pages
            .iter()
            .find(|(_, p)| p.prev.as_deref() == Some(page_key))
            .map(|(k, _)| k.clone())
    }

    /// Append new pages only. Existing sibling pages and their ordering are
    /// left untouched. Empty slices insert nothing.
    fn append(
        &mut self,
        db: &Connection,
        table: &str,
        group: &str,
        ids: &[i64],
    ) -> Result<Vec<String>> {
        let mut added = Vec::new();
        for chunk in ids.chunks(MAX_PAGE_SIZE) {
            if chunk.is_empty() {
                continue;
            }
            let key = uuid::Uuid::new_v4().to_string().to_uppercase();
            let prev = self.tail.get(group).cloned();
            let data: Vec<u8> = chunk.iter().flat_map(|id| id.to_le_bytes()).collect();
            db.execute(
                &format!(
                    r#"INSERT INTO "{table}_page"(pageKey, "group", prevPageKey, count, data) VALUES(?, ?, ?, ?, ?)"#
                ),
                params![key, group, prev, chunk.len() as i64, data],
            )?;
            for &id in chunk {
                db.execute(
                    &format!(r#"INSERT INTO "{table}_map"(rowid, pageKey) VALUES(?, ?)"#),
                    params![id, key],
                )?;
                self.membership.insert(id, group.into());
                self.rowid_page.insert(id, key.clone());
            }
            self.pages.insert(
                key.clone(),
                Page {
                    group: group.into(),
                    prev,
                    ids: chunk.to_vec(),
                },
            );
            self.groups
                .entry(group.into())
                .or_default()
                .extend_from_slice(chunk);
            self.tail.insert(group.into(), key.clone());
            added.push(key);
        }
        Ok(added)
    }

    /// Remove one rowid from its page, deleting the page and relinking its
    /// successor if the page becomes empty. Returns every modified pageKey.
    fn remove_rowid(&mut self, db: &Connection, table: &str, rowid: i64) -> Result<Vec<String>> {
        let Some(page_key) = self.rowid_page.remove(&rowid) else {
            return Ok(vec![]);
        };
        let group = self.membership.remove(&rowid);
        db.execute(
            &format!(r#"DELETE FROM "{table}_map" WHERE rowid = ?"#),
            [rowid],
        )?;
        let mut touched = vec![page_key.clone()];
        let mut page = self
            .pages
            .remove(&page_key)
            .ok_or_else(|| invalid("missing page during removal"))?;
        page.ids.retain(|&id| id != rowid);
        if let Some(g) = &group {
            if let Some(v) = self.groups.get_mut(g) {
                v.retain(|&id| id != rowid);
            }
        }
        if page.ids.is_empty() {
            if let Some(next_key) = self.next_page(&page_key) {
                db.execute(
                    &format!(r#"UPDATE "{table}_page" SET prevPageKey = ?1 WHERE pageKey = ?2"#),
                    params![page.prev, next_key],
                )?;
                if let Some(next_page) = self.pages.get_mut(&next_key) {
                    next_page.prev = page.prev.clone();
                }
                touched.push(next_key);
            } else if let Some(g) = &group {
                if self.tail.get(g).map(String::as_str) == Some(page_key.as_str()) {
                    match &page.prev {
                        Some(p) => {
                            self.tail.insert(g.clone(), p.clone());
                        }
                        None => {
                            self.tail.remove(g);
                        }
                    }
                }
            }
            db.execute(
                &format!(r#"DELETE FROM "{table}_page" WHERE pageKey = ?"#),
                [&page_key],
            )?;
        } else {
            let data: Vec<u8> = page.ids.iter().flat_map(|id| id.to_le_bytes()).collect();
            db.execute(
                &format!(r#"UPDATE "{table}_page" SET count = ?1, data = ?2 WHERE pageKey = ?3"#),
                params![page.ids.len() as i64, data, page_key],
            )?;
            self.pages.insert(page_key, page);
        }
        Ok(touched)
    }

    /// Delete every page and map entry belonging to `group`.
    fn clear_group(&mut self, db: &Connection, table: &str, group: &str) -> Result<Vec<i64>> {
        let removed = self.groups.remove(group).unwrap_or_default();
        for &id in &removed {
            self.membership.remove(&id);
            self.rowid_page.remove(&id);
            db.execute(
                &format!(r#"DELETE FROM "{table}_map" WHERE rowid = ?"#),
                [id],
            )?;
        }
        db.execute(
            &format!(r#"DELETE FROM "{table}_page" WHERE "group" = ?"#),
            [group],
        )?;
        self.pages.retain(|_, p| p.group != group);
        self.tail.remove(group);
        Ok(removed)
    }
}

struct SchemaInfo {
    has_name_index: bool,
}

fn check_name_index(db: &Connection) -> Result<bool> {
    if !has_table(db, NAMES)? {
        return Ok(false);
    }
    let mut st = db.prepare(&format!(r#"PRAGMA table_info("{NAMES}")"#))?;
    let cols: Vec<(String, i64, Option<String>)> = st
        .query_map([], |r| Ok((r.get(1)?, r.get(3)?, r.get(4)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let has_rowid = cols.iter().any(|(n, _, _)| n == "rowid");
    let has_name = cols.iter().any(|(n, _, _)| n == "name");
    if !has_rowid || !has_name {
        return Err(invalid(
            "secondaryIndex_mediaItemPlaylistIndex lacks rowid/name",
        ));
    }
    // Any extra column added by a newer djay version must allow NULL or have a default.
    if cols
        .iter()
        .any(|(n, notnull, dflt)| n != "rowid" && n != "name" && *notnull != 0 && dflt.is_none())
    {
        return Err(invalid(
            "secondaryIndex_mediaItemPlaylistIndex has an unsupported required column",
        ));
    }
    Ok(true)
}

fn detect_schema(db: &Connection) -> Result<Option<SchemaInfo>> {
    if !has_table(db, "view_mediaItemPlaylistsView_page")?
        && !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name LIKE '%mediaItemPlaylist%')",
            [],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Ok(None); // bare record store (unit-test fixture without browser tables)
    }
    if table_columns(db, EDGES)? != ["rowid", "name", "src", "dst", "rules", "manual"] {
        return Err(invalid(
            "missing or unsupported relationship_relationship table",
        ));
    }
    let has_name_index = check_name_index(db)?;
    Ok(Some(SchemaInfo { has_name_index }))
}

fn row_opt(db: &Connection, collection: &str, key: &str) -> Result<Option<i64>> {
    Ok(db
        .query_row(
            "SELECT rowid FROM database2 WHERE collection = ?1 AND key = ?2",
            [collection, key],
            |r| r.get(0),
        )
        .optional()?)
}

fn row(db: &Connection, collection: &str, key: &str) -> Result<i64> {
    row_opt(db, collection, key)?.ok_or_else(|| invalid("missing referenced record"))
}

pub(crate) fn root_key_opt(db: &Connection, cols: &Collections) -> Result<Option<String>> {
    if row_opt(db, &cols.playlists, ROOT)?.is_some() {
        return Ok(Some(ROOT.to_owned()));
    }
    let Some(_) = detect_schema(db)? else {
        return Ok(None);
    };
    let lists = View::read(db, LISTS)?;
    Ok(root_key_for(db, cols, &lists).ok().map(|(k, _)| k))
}

fn root_key_for(db: &Connection, cols: &Collections, lists: &View) -> Result<(String, i64)> {
    if let Some(r) = row_opt(db, &cols.playlists, ROOT)? {
        return Ok((ROOT.to_owned(), r));
    }
    // Fallback: if a djay version names the root container differently, check
    // whether view_mediaItemPlaylistsView has a single group that exists in the
    // playlist collection and is not itself listed as a child.
    let mut candidates = Vec::new();
    for g in lists.groups.keys() {
        if let Some(r) = row_opt(db, &cols.playlists, g)? {
            if !lists.membership.contains_key(&r) {
                candidates.push((g.clone(), r));
            }
        }
    }
    if candidates.len() == 1 {
        return Ok(candidates.remove(0));
    }
    Err(invalid("root playlist container not found"))
}

pub fn inspect(
    db: &Connection,
    snap: &LibrarySnapshot,
    facts: &RecordFacts,
) -> Option<PlaylistIndex> {
    match audit(db, snap, facts) {
        Ok(i) => i,
        Err(e) => Some(PlaylistIndex {
            problem: Some(e.to_string()),
            ..Default::default()
        }),
    }
}

fn playlist_has_edges(db: &Connection, pl_rowid: i64) -> Result<bool> {
    let n: i64 = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM relationship_relationship WHERE \
         (name IN ('mediaItemPlaylistParent', 'mediaItemPlaylistItem') AND src = ?1) OR \
         (name IN ('mediaItemPlaylistChild', 'mediaItemPlaylistItemPlaylist') AND dst = ?1))",
        [pl_rowid],
        |r| r.get(0),
    )?;
    Ok(n != 0)
}

fn audit(
    db: &Connection,
    snap: &LibrarySnapshot,
    facts: &RecordFacts,
) -> Result<Option<PlaylistIndex>> {
    let Some(schema) = detect_schema(db)? else {
        return Ok(None);
    };
    let lists = View::read(db, LISTS)?;
    let items = View::read(db, ITEMS)?;
    let cols = &facts.collections;
    let (root_key, _root_rowid) = root_key_for(db, cols, &lists)?;
    if snap.playlists.contains_key(&root_key) {
        return Err(invalid("root container was read as a playlist"));
    }
    let mut index = PlaylistIndex::default();
    for key in snap.tracks.keys() {
        if !facts.media_items.contains(key) {
            index.missing_media_items.insert(key.clone());
        }
    }
    index.repairable_media_items = facts.repairable_media_items.clone();
    index.unlinked_local_tracks = facts.unlinked_local_tracks.clone();
    let mut item_rows: BTreeMap<String, i64> = BTreeMap::new();
    {
        let mut st = db.prepare("SELECT key, rowid FROM database2 WHERE collection = ?1")?;
        for pair in st.query_map([&cols.playlist_items], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })? {
            let (k, v) = pair?;
            item_rows.insert(k, v);
        }
    }
    let mut media_item_rows: BTreeMap<String, i64> = BTreeMap::new();
    {
        let mut st = db.prepare("SELECT key, rowid FROM database2 WHERE collection = ?1")?;
        for pair in st.query_map([&cols.media_items], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })? {
            let (k, v) = pair?;
            media_item_rows.insert(k, v);
        }
    }
    let mut item_media_edges: BTreeMap<i64, BTreeSet<i64>> = BTreeMap::new();
    {
        let mut st = db.prepare(
            "SELECT src, CAST(dst AS INTEGER) FROM relationship_relationship WHERE name = 'mediaItemPlaylistItemMediaItem'",
        )?;
        for pair in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))? {
            let (src, dst) = pair?;
            item_media_edges.entry(src).or_default().insert(dst);
        }
    }
    let root_children: Option<BTreeSet<String>> = db
        .query_row(
            "SELECT data FROM database2 WHERE collection = ?1 AND key = ?2",
            params![&cols.playlists, &root_key],
            |r| r.get::<_, Option<Vec<u8>>>(0),
        )
        .optional()?
        .flatten()
        .and_then(|b| crate::tsaf::decode(&b).ok())
        .and_then(|d| {
            d.root
                .as_object()?
                .get("childUUIDs")?
                .as_items()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect::<BTreeSet<String>>()
                })
        });

    for (id, p) in &snap.playlists {
        let pl = row(db, &cols.playlists, id)?;
        let parent = facts.raw_parent.get(id).map(String::as_str);
        let listed_group = lists.membership.get(&pl);
        let members = items.groups.get(id).map(Vec::as_slice).unwrap_or_default();
        let expected: Vec<i64> = p
            .entries
            .iter()
            .filter_map(|e| item_rows.get(&e.occurrence_id).copied())
            .collect();
        let label: Option<String> = if schema.has_name_index {
            db.query_row(
                &format!(r#"SELECT name FROM "{NAMES}" WHERE rowid = ?1"#),
                [pl],
                |r| r.get(0),
            )
            .optional()?
        } else {
            None
        };

        if let Some(group) = listed_group {
            // Listed in djay's browser.
            let group_ok = (group == &root_key && (parent.is_none() || parent == Some(&root_key)))
                || Some(group.as_str()) == parent;
            if !group_ok {
                index.inconsistent.insert(id.clone());
                continue;
            }
            if p.kind == PlaylistKind::Static {
                let mut m_sorted = members.to_vec();
                m_sorted.sort_unstable();
                let mut e_sorted = expected.clone();
                e_sorted.sort_unstable();
                let items_ok = expected.len() == p.entries.len() && m_sorted == e_sorted;
                let name_ok = !schema.has_name_index
                    || label.as_deref().is_none_or(|l| l.trim() == p.name.trim());
                if !items_ok || !name_ok {
                    index.inconsistent.insert(id.clone());
                } else {
                    let entries_linked = p.entries.iter().all(|e| {
                        let Some(&item_rid) = item_rows.get(&e.occurrence_id) else {
                            return false;
                        };
                        let Some(&media_rid) = media_item_rows.get(&e.track_native_id) else {
                            return false;
                        };
                        item_media_edges
                            .get(&item_rid)
                            .is_some_and(|dsts| dsts.contains(&media_rid))
                    });
                    let is_top = parent.is_none() || parent == Some(&root_key);
                    let in_root_children =
                        !is_top || root_children.as_ref().is_none_or(|ch| ch.contains(id));
                    if !entries_linked || !in_root_children {
                        index.incomplete_playlists.insert(id.clone());
                    }
                }
            }
        } else {
            // Unlisted: present in database2, absent from view_mediaItemPlaylistsView.
            index.unlisted.insert(id.clone());
            let parent_ok = match parent {
                None => true,
                Some(par) if par == root_key => true,
                Some(par) => row_opt(db, &cols.playlists, par)?
                    .is_some_and(|r| lists.membership.contains_key(&r)),
            };
            let clean_unlisted = p.kind == PlaylistKind::Static
                && !p.name.trim().is_empty()
                && parent_ok
                && expected.len() == p.entries.len()
                && label.is_none()
                && members.is_empty()
                && expected.iter().all(|i| !items.membership.contains_key(i))
                && !playlist_has_edges(db, pl)?;
            if !clean_unlisted {
                index.inconsistent.insert(id.clone());
            }
        }
    }
    Ok(Some(index))
}

/// Read the ordered item keys of a playlist from `view_mediaItemPlaylistView`
/// (used as fallback if a djay record omits `itemUUIDs`).
pub fn view_item_keys(db: &Connection, playlist_id: &str) -> Vec<String> {
    let Ok(items) = View::read(db, ITEMS) else {
        return vec![];
    };
    let Some(rowids) = items.groups.get(playlist_id) else {
        return vec![];
    };
    let mut out = Vec::with_capacity(rowids.len());
    for &rid in rowids {
        if let Ok(k) = db.query_row("SELECT key FROM database2 WHERE rowid = ?1", [rid], |r| {
            r.get::<_, String>(0)
        }) {
            out.push(k);
        }
    }
    out
}

/// Anonymous browser-index summary for diagnostics (counts and schemas only,
/// never playlist names or track titles).
pub fn diagnostics_summary(db: &Connection, cols: &Collections) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    match detect_schema(db) {
        Ok(None) => {
            let _ = writeln!(
                out,
                "browser index: none (no mediaItemPlaylist view tables)"
            );
            return out;
        }
        Err(e) => {
            let _ = writeln!(out, "browser index: schema check failed — {e}");
            return out;
        }
        Ok(Some(info)) => {
            let _ = writeln!(
                out,
                "browser index: present (secondaryIndex_mediaItemPlaylistIndex: {})",
                info.has_name_index
            );
        }
    }
    for (label, tbl) in [("playlists view", LISTS), ("playlist items view", ITEMS)] {
        match View::read(db, tbl) {
            Ok(v) => {
                let total: usize = v.groups.values().map(Vec::len).sum();
                let root_count = v.groups.get(ROOT).map(Vec::len).unwrap_or(0);
                let _ = writeln!(
                    out,
                    "  {label}: {} groups, {} pages, {} entries (root group: {})",
                    v.groups.len(),
                    v.pages.len(),
                    total,
                    root_count
                );
            }
            Err(e) => {
                let _ = writeln!(out, "  {label}: error — {e}");
            }
        }
    }
    if let Ok(Some(root_r)) = row_opt(db, &cols.playlists, ROOT) {
        let _ = writeln!(out, "  {ROOT}: present (rowid {root_r})");
    } else {
        let _ = writeln!(out, "  {ROOT}: absent");
    }
    let count_coll = |c: &str| -> i64 {
        db.query_row(
            "SELECT count(*) FROM database2 WHERE collection = ?1",
            [c],
            |r| r.get(0),
        )
        .unwrap_or(-1)
    };
    let _ = writeln!(
        out,
        "  collection rows: mediaItems={}, mediaArtists={}, mediaAlbums={}",
        count_coll(&cols.media_items),
        count_coll(&cols.artists),
        count_coll(&cols.albums),
    );
    if let Ok(mut st) = db.prepare(
        "SELECT name, count(*) FROM relationship_relationship WHERE name LIKE 'mediaItemPlaylist%' GROUP BY name ORDER BY name",
    ) {
        if let Ok(rows) = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))) {
            let pairs: Vec<String> = rows
                .flatten()
                .map(|(n, c)| format!("{n}={c}"))
                .collect();
            let _ = writeln!(out, "  playlist edges: {}", pairs.join(", "));
        }
    }
    if has_table(db, NAMES).unwrap_or(false) {
        let cols_str = table_columns(db, NAMES).unwrap_or_default().join(", ");
        let n: i64 = db
            .query_row(&format!(r#"SELECT count(*) FROM "{NAMES}""#), [], |r| {
                r.get(0)
            })
            .unwrap_or(-1);
        let _ = writeln!(out, "  name index ({cols_str}): {n} rows");
    }
    out
}

/// Tracks every YapDatabase extension row a batch of ops is permitted to touch,
/// so `guarded_write`'s unrelated-data digest stays exact.
#[derive(Default)]
pub struct Changes {
    active: bool,
    has_name_index: bool,
    invalidate_yap2: bool,
    playlists: BTreeSet<i64>,
    groups: BTreeSet<String>,
    items: BTreeSet<i64>,
    locations: BTreeSet<i64>,
    edited_list_pages: BTreeSet<String>,
    added_list_pages: BTreeSet<String>,
}

impl Changes {
    pub fn record_location(&mut self, rowid: i64) {
        self.locations.insert(rowid);
    }

    pub fn prepare(db: &Connection, cols: &Collections, ops: &[&Op]) -> Result<Self> {
        let mut out = Self::default();
        if ops
            .iter()
            .all(|o| matches!(o.action, Action::UpdateCues { .. }))
        {
            return Ok(out);
        }
        let Some(schema) = detect_schema(db)? else {
            return Ok(out);
        };
        out.active = true;
        out.has_name_index = schema.has_name_index;
        out.invalidate_yap2 = true;
        let lists = View::read(db, LISTS)?;
        let items = View::read(db, ITEMS)?;
        let collect_playlist_items = |out: &mut Self, id: &str| {
            out.groups.insert(id.to_owned());
            out.items
                .extend(items.groups.get(id).into_iter().flatten().copied());
            if let Ok(doc) = super::writer::playlist_doc(db, id) {
                for (u, _) in super::writer::current_entries(db, id, &doc).unwrap_or_default() {
                    if let Ok(Some(r)) = row_opt(db, &cols.playlist_items, &u) {
                        out.items.insert(r);
                    }
                }
            }
        };
        for op in ops {
            match &op.action {
                Action::UpdateCues { .. }
                | Action::CreatePlaylist { .. }
                | Action::RegisterTrack { .. } => {}
                Action::RenamePlaylist {
                    playlist_native_id, ..
                } => {
                    out.playlists
                        .insert(row(db, &cols.playlists, playlist_native_id)?);
                }
                Action::RepairPlaylist {
                    playlist_native_id, ..
                }
                | Action::SetPlaylistEntries {
                    playlist_native_id, ..
                } => {
                    out.playlists
                        .insert(row(db, &cols.playlists, playlist_native_id)?);
                    collect_playlist_items(&mut out, playlist_native_id);
                }
                Action::DeletePlaylist {
                    playlist_native_id, ..
                } => {
                    let pl = row(db, &cols.playlists, playlist_native_id)?;
                    out.playlists.insert(pl);
                    collect_playlist_items(&mut out, playlist_native_id);
                    if let Some(pk) = lists.rowid_page.get(&pl) {
                        out.edited_list_pages.insert(pk.clone());
                        if let Some(next) = lists.next_page(pk) {
                            out.edited_list_pages.insert(next);
                        }
                    }
                }
                Action::MovePlaylist {
                    playlist_native_id, ..
                } => {
                    let pl = row(db, &cols.playlists, playlist_native_id)?;
                    out.playlists.insert(pl);
                    if let Some(pk) = lists.rowid_page.get(&pl) {
                        out.edited_list_pages.insert(pk.clone());
                        if let Some(next) = lists.next_page(pk) {
                            out.edited_list_pages.insert(next);
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    pub fn allows(&self, table: &str, v: &[Value]) -> bool {
        if !self.active {
            return false;
        }
        match (table, v) {
            (NAMES | "view_mediaItemPlaylistsView_map", [Value::Integer(id), ..]) => {
                self.playlists.contains(id)
            }
            (LOC_INDEX, [Value::Integer(id), ..]) => self.locations.contains(id),
            ("yap2", [Value::Text(ext), Value::Text(key), ..]) => {
                self.invalidate_yap2
                    && key == "versionTag"
                    && DERIVED_EXTENSIONS.contains(&ext.as_str())
            }
            ("view_mediaItemPlaylistsView_page", [Value::Text(k), ..]) => {
                self.added_list_pages.contains(k) || self.edited_list_pages.contains(k)
            }
            ("view_mediaItemPlaylistView_page", [_, Value::Text(g), ..]) => self.groups.contains(g),
            ("view_mediaItemPlaylistView_map", [Value::Integer(id), ..]) => self.items.contains(id),
            (EDGES, [_, Value::Text(name), Value::Integer(src), dst, ..]) => match name.as_str() {
                "mediaItemPlaylistParent" | "mediaItemPlaylistItem" => self.playlists.contains(src),
                "mediaItemPlaylistChild" | "mediaItemPlaylistItemPlaylist" => {
                    matches!(dst, Value::Integer(d) if self.playlists.contains(d))
                }
                "mediaItemPlaylistItemMediaItem" => self.items.contains(src),
                _ => false,
            },
            _ => false,
        }
    }

    pub fn publish(
        &mut self,
        db: &Connection,
        cols: &Collections,
        ops: &[&Op],
        created: &BTreeMap<uuid::Uuid, String>,
        deleted_rowids: &BTreeMap<String, i64>,
        touched: &mut BTreeSet<(String, String)>,
    ) -> Result<()> {
        if !self.active {
            return Ok(());
        }
        let mut lists = View::read(db, LISTS)?;
        let mut items = View::read(db, ITEMS)?;
        let (root_key, _) = root_key_for(db, cols, &lists)?;
        let mut additions: BTreeMap<String, Vec<i64>> = BTreeMap::new();
        let mut playlist_tree_changed = false;

        for op in ops {
            match &op.action {
                Action::UpdateCues { .. } | Action::RegisterTrack { .. } => continue,
                Action::RenamePlaylist {
                    playlist_native_id,
                    desired,
                    ..
                } => {
                    if self.has_name_index {
                        let pl = row(db, &cols.playlists, playlist_native_id)?;
                        db.execute(
                            &format!(
                                r#"INSERT INTO "{NAMES}"(rowid, name) VALUES(?1, ?2) ON CONFLICT(rowid) DO UPDATE SET name = excluded.name"#
                            ),
                            params![pl, desired],
                        )?;
                    }
                    continue;
                }
                Action::DeletePlaylist {
                    playlist_native_id, ..
                } => {
                    playlist_tree_changed = true;
                    let pl = *deleted_rowids
                        .get(playlist_native_id)
                        .ok_or_else(|| invalid("missing deleted playlist rowid"))?;
                    self.playlists.insert(pl);
                    self.groups.insert(playlist_native_id.clone());
                    let touched_pages = lists.remove_rowid(db, LISTS, pl)?;
                    self.edited_list_pages.extend(touched_pages);
                    let removed_items = items.clear_group(db, ITEMS, playlist_native_id)?;
                    for old in &removed_items {
                        self.items.insert(*old);
                        db.execute(
                            "DELETE FROM relationship_relationship WHERE name = 'mediaItemPlaylistItemMediaItem' AND src = ?1",
                            [old],
                        )?;
                    }
                    if self.has_name_index {
                        db.execute(&format!(r#"DELETE FROM "{NAMES}" WHERE rowid = ?1"#), [pl])?;
                    }
                    db.execute(
                        "DELETE FROM relationship_relationship WHERE \
                         (name IN ('mediaItemPlaylistParent', 'mediaItemPlaylistItem') AND src = ?1) OR \
                         (name IN ('mediaItemPlaylistChild', 'mediaItemPlaylistItemPlaylist') AND dst = ?1)",
                        [pl],
                    )?;
                    continue;
                }
                Action::MovePlaylist {
                    playlist_native_id, ..
                } => {
                    playlist_tree_changed = true;
                    let pl = row(db, &cols.playlists, playlist_native_id)?;
                    let doc = super::writer::playlist_doc(db, playlist_native_id)?;
                    let obj = doc.root.as_object().unwrap();
                    let new_parent = obj.str("parentUUID").unwrap_or(&root_key);
                    let new_parent_row = row(db, &cols.playlists, new_parent)?;
                    self.playlists.insert(pl);
                    let touched_pages = lists.remove_rowid(db, LISTS, pl)?;
                    self.edited_list_pages.extend(touched_pages);
                    db.execute(
                        "DELETE FROM relationship_relationship WHERE \
                         (name = 'mediaItemPlaylistParent' AND src = ?1) OR \
                         (name = 'mediaItemPlaylistChild' AND dst = ?1)",
                        [pl],
                    )?;
                    edge(db, "mediaItemPlaylistParent", pl, new_parent_row, 4)?;
                    edge(db, "mediaItemPlaylistChild", new_parent_row, pl, 2)?;
                    additions.entry(new_parent.to_owned()).or_default().push(pl);
                    continue;
                }
                Action::CreatePlaylist { canonical, .. }
                | Action::RepairPlaylist { canonical, .. }
                | Action::SetPlaylistEntries { canonical, .. } => {
                    playlist_tree_changed = true;
                    let id = match &op.action {
                        Action::CreatePlaylist { .. } => &created[canonical],
                        Action::RepairPlaylist {
                            playlist_native_id, ..
                        }
                        | Action::SetPlaylistEntries {
                            playlist_native_id, ..
                        } => playlist_native_id,
                        _ => unreachable!(),
                    };
                    let pl = row(db, &cols.playlists, id)?;
                    let add = match &op.action {
                        Action::CreatePlaylist { .. } => true,
                        Action::RepairPlaylist { .. } => !lists.membership.contains_key(&pl),
                        Action::SetPlaylistEntries { .. } => false,
                        _ => unreachable!(),
                    };
                    let doc = super::writer::playlist_doc(db, id)?;
                    let obj = doc.root.as_object().unwrap();
                    if obj.str("uuid") != Some(id.as_str())
                        || obj.get("type").and_then(|v| v.as_int()) != Some(1)
                    {
                        return Err(invalid("unexpected playlist record"));
                    }
                    let parent = obj.str("parentUUID").unwrap_or(&root_key);
                    let parent_row = row(db, &cols.playlists, parent)?;
                    if add {
                        if lists.membership.contains_key(&pl)
                            || items.groups.contains_key(id)
                            || (parent != root_key && !lists.membership.contains_key(&parent_row))
                        {
                            return Err(invalid("ambiguous playlist links"));
                        }
                        self.playlists.insert(pl);
                        if self.has_name_index {
                            let name = obj
                                .str("name")
                                .ok_or_else(|| invalid("missing playlist name"))?;
                            db.execute(
                                &format!(
                                    r#"INSERT INTO "{NAMES}"(rowid, name) VALUES(?1, ?2) ON CONFLICT(rowid) DO UPDATE SET name = excluded.name"#
                                ),
                                params![pl, name],
                            )?;
                        }
                        edge(db, "mediaItemPlaylistParent", pl, parent_row, 4)?;
                        edge(db, "mediaItemPlaylistChild", parent_row, pl, 2)?;
                        additions.entry(parent.to_owned()).or_default().push(pl);
                    } else {
                        let listed_group = lists
                            .membership
                            .get(&pl)
                            .ok_or_else(|| invalid("playlist missing from browser view"))?;
                        let group_ok = (listed_group == &root_key && parent == root_key)
                            || listed_group == parent;
                        if !group_ok {
                            return Err(invalid("wrong playlist group"));
                        }
                        let old_items = items.clear_group(db, ITEMS, id)?;
                        for old in old_items {
                            self.items.insert(old);
                            db.execute(
                                "DELETE FROM relationship_relationship WHERE \
                                 (name = 'mediaItemPlaylistItem' AND src = ?1 AND dst = ?2) OR \
                                 (name = 'mediaItemPlaylistItemPlaylist' AND src = ?2 AND dst = ?1) OR \
                                 (name = 'mediaItemPlaylistItemMediaItem' AND src = ?2)",
                                params![pl, old],
                            )?;
                        }
                    }
                    self.groups.insert(id.clone());
                    let mut members = Vec::new();
                    for (key, track_key) in super::writer::current_entries(db, id, &doc)? {
                        let item = row(db, &cols.playlist_items, &key)?;
                        edge(db, "mediaItemPlaylistItem", pl, item, 2)?;
                        edge(db, "mediaItemPlaylistItemPlaylist", item, pl, 4)?;
                        if let Some(media_row) = row_opt(db, &cols.media_items, &track_key)? {
                            edge(db, "mediaItemPlaylistItemMediaItem", item, media_row, 4)?;
                        }
                        members.push(item);
                        self.items.insert(item);
                    }
                    items.append(db, ITEMS, id, &members)?;
                }
            }
        }

        for (group, ids) in additions {
            let added = lists.append(db, LISTS, &group, &ids)?;
            self.added_list_pages.extend(added);
        }
        if playlist_tree_changed {
            sync_root_children(db, cols, &root_key, &lists, deleted_rowids, touched)?;
        }
        if self.invalidate_yap2 && has_table(db, "yap2")? {
            for ext in DERIVED_EXTENSIONS {
                db.execute(
                    "UPDATE yap2 SET data = '0' WHERE extension = ?1 AND key = 'versionTag'",
                    [ext],
                )?;
            }
        }
        Ok(())
    }
}

/// Keep `mediaItemPlaylist-root.childUUIDs` in sync with all top-level playlists
/// so djay Pro preserves every playlist when YapDatabase rebuilds views on launch.
fn sync_root_children(
    db: &Connection,
    cols: &Collections,
    root_key: &str,
    lists: &View,
    deleted_rowids: &BTreeMap<String, i64>,
    touched: &mut BTreeSet<(String, String)>,
) -> Result<()> {
    let Some(mut doc) = super::writer::load_doc_opt(db, &cols.playlists, root_key)? else {
        return Ok(());
    };
    let Some(obj) = doc.root.as_object_mut() else {
        return Ok(());
    };
    if obj.class != "ADCMediaItemPlaylist" {
        return Ok(());
    }
    let mut listed_keys: Vec<String> = Vec::new();
    let mut listed_set: BTreeSet<String> = BTreeSet::new();
    if let Some(rids) = lists.groups.get(root_key) {
        for &rid in rids {
            if let Some(k) = db
                .query_row(
                    "SELECT key FROM database2 WHERE rowid = ?1 AND collection = ?2",
                    params![rid, &cols.playlists],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            {
                if listed_set.insert(k.clone()) {
                    listed_keys.push(k);
                }
            }
        }
    }
    let existing_tag = match obj.get("childUUIDs") {
        Some(crate::tsaf::Value::Array { tag, .. }) => *tag,
        _ => 0x0c,
    };
    let mut merged: Vec<String> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    if let Some(existing) = obj.get("childUUIDs").and_then(|v| v.as_items()) {
        for v in existing {
            if let Some(u) = v.as_str() {
                if !deleted_rowids.contains_key(u)
                    && (listed_set.contains(u) || row_opt(db, &cols.playlists, u)?.is_some())
                    && seen.insert(u.to_string())
                {
                    merged.push(u.to_string());
                }
            }
        }
    }
    for k in listed_keys {
        if seen.insert(k.clone()) {
            merged.push(k);
        }
    }
    obj.set(
        "childUUIDs",
        crate::tsaf::Value::Array {
            tag: existing_tag,
            items: merged.into_iter().map(crate::tsaf::Value::Str).collect(),
        },
    );
    super::writer::store_doc(db, &cols.playlists, root_key, &doc)?;
    touched.insert((cols.playlists.clone(), root_key.to_string()));
    Ok(())
}

fn edge(db: &Connection, name: &str, src: i64, dst: i64, rules: i64) -> Result<()> {
    db.execute(
        "INSERT INTO relationship_relationship(name, src, dst, rules, manual) VALUES(?1, ?2, ?3, ?4, 0)",
        params![name, src, dst, rules],
    )?;
    Ok(())
}

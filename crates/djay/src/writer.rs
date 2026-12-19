//! Capability-gated writes to a djay library.
//!
//! Every operation edits decoded records in place (unknown fields, order and
//! encodings preserved) and only records that re-encode byte-exactly are
//! touched. Writes go through [`twolibrary_platform::txn::guarded_write`]:
//! djay closed, lock, byte-exact backup, journal, `BEGIN IMMEDIATE`,
//! preconditions re-checked inside the transaction, unrelated-data digest,
//! verification before and after commit.
//!
//! **No capability is enabled in the shipped registry**, so in production
//! every djay write is blocked until a real-app validation is recorded.

use crate::library::{self, cues_of, Collections, CUE_FIELDS};
use crate::tsaf::{self, Document, Object, Value};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use twolibrary_core::compat::CapabilitySet;
use twolibrary_core::cue::{Cue, CueKind, CueSlotKey};
use twolibrary_core::model::{PlaylistKind, Side, SourceInfo};
use twolibrary_core::plan::{Action, CueChange, Op};
use twolibrary_platform::process::{DjApp, ProcessProbe};
use twolibrary_platform::txn::{guarded_write, TxnError, WriteContext, WriteJournal};
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    #[error("operation {0} targets rekordbox, not djay")]
    WrongTarget(String),
    #[error(
        "operation {op} needs capabilities that are not validated for this djay build: {missing}"
    )]
    NotValidated { op: String, missing: String },
    #[error(transparent)]
    Txn(#[from] TxnError),
}

pub struct DjayWriteSetup<'a> {
    pub db_path: &'a Path,
    pub probe: &'a dyn ProcessProbe,
    pub backup_root: &'a Path,
    pub journal_dir: &'a Path,
    pub plan_id: &'a str,
    pub capabilities: &'a CapabilitySet,
}

#[derive(Debug, Clone)]
pub struct DjayApplied {
    /// `None` when every operation was skipped.
    pub journal: Option<WriteJournal>,
    /// Operations left out, with the reason (op id, reason).
    pub skipped: Vec<(String, String)>,
    /// Native ids of playlists created, by canonical id.
    pub created: BTreeMap<Uuid, String>,
    /// Native ids of tracks registered/materialized, by canonical id.
    pub registered: BTreeMap<Uuid, String>,
}

thread_local! {
    /// Collections of the library being written (detected per apply).
    static COLS: std::cell::RefCell<Collections> = std::cell::RefCell::new(Collections::default());
}

fn cols() -> Collections {
    COLS.with(|c| c.borrow().clone())
}

fn pre(msg: impl Into<String>) -> TxnError {
    TxnError::Precondition(msg.into())
}

fn load(conn: &Connection, coll: &str, key: &str) -> Result<Option<Vec<u8>>, TxnError> {
    Ok(conn
        .query_row(
            "SELECT data FROM database2 WHERE collection=?1 AND key=?2",
            params![coll, key],
            |r| r.get::<_, Option<Vec<u8>>>(0),
        )
        .optional()?
        .flatten())
}

fn load_doc(conn: &Connection, coll: &str, key: &str) -> Result<Option<Document>, TxnError> {
    match load(conn, coll, key)? {
        None => Ok(None),
        Some(b) => {
            if !tsaf::is_canonical(&b) {
                return Err(pre(format!(
                    "{coll}/{key} does not re-encode byte-exactly; refusing to edit it"
                )));
            }
            Ok(Some(tsaf::decode(&b).map_err(|e| pre(e.to_string()))?))
        }
    }
}

pub(crate) fn load_doc_opt(
    conn: &Connection,
    coll: &str,
    key: &str,
) -> Result<Option<Document>, TxnError> {
    match load(conn, coll, key)? {
        None => Ok(None),
        Some(b) => {
            if !tsaf::is_canonical(&b) {
                return Ok(None);
            }
            Ok(tsaf::decode(&b).ok())
        }
    }
}

pub(crate) fn store_doc(
    conn: &Connection,
    coll: &str,
    key: &str,
    doc: &Document,
) -> Result<(), TxnError> {
    store(conn, coll, key, doc)
}

fn store(conn: &Connection, coll: &str, key: &str, doc: &Document) -> Result<(), TxnError> {
    let b = tsaf::encode(doc).map_err(|e| pre(format!("cannot encode {coll}/{key}: {e}")))?;
    if !tsaf::is_canonical(&b) {
        return Err(pre("encoded record is not canonical"));
    }
    let n = conn.execute(
        "UPDATE database2 SET data=?3 WHERE collection=?1 AND key=?2",
        params![coll, key, b],
    )?;
    if n == 0 {
        conn.execute(
            "INSERT INTO database2(collection, key, data, metadata) VALUES (?1, ?2, ?3, NULL)",
            params![coll, key, b],
        )?;
    }
    Ok(())
}

fn delete(conn: &Connection, coll: &str, key: &str) -> Result<(), TxnError> {
    conn.execute(
        "DELETE FROM database2 WHERE collection=?1 AND key=?2",
        params![coll, key],
    )?;
    Ok(())
}

fn cue_object_matches(o: &Object, slot: u8) -> bool {
    o.class == "ADCCuePoint" && o.get("number").and_then(|v| v.as_int()) == Some(slot as i64)
}

fn write_cue_fields(o: &mut Object, c: &Cue) -> Result<(), TxnError> {
    let start = c.start_us as f64 / 1e6;
    let end = match (c.kind, c.end_us) {
        (CueKind::HotCue, _) => -1.0,
        (CueKind::HotLoop, Some(e)) if e > c.start_us => e as f64 / 1e6,
        _ => return Err(pre("cue kind not representable in djay")),
    };
    o.set("time", Value::f32(start as f32));
    if o.get("endTime").is_some() || end >= 0.0 || o.fields.is_empty() {
        o.set("endTime", Value::f32(end as f32));
    }
    match c.label.as_deref().filter(|s| !s.is_empty()) {
        Some(l) => o.set("comment", Value::Str(l.into())),
        None => {
            o.remove("comment");
        }
    }
    if let Some(col) = &c.color {
        if col.palette == "djay.colorIndex" {
            o.set(
                "colorIndex",
                Value::int(col.value.clamp(0, u32::MAX as i64) as u32),
            );
        }
        // Colours from another palette are left to djay's default: no
        // validated mapping exists.
    }
    Ok(())
}

fn new_cue_object(c: &Cue) -> Result<Object, TxnError> {
    let slot = c.slot.ok_or_else(|| pre("hot cue without a pad"))?;
    let mut o = Object::new("ADCCuePoint");
    // Field order as djay writes minimal records: time, endTime, comment, number.
    o.set("time", Value::f32(0.0));
    o.set("endTime", Value::f32(-1.0));
    write_cue_fields(&mut o, c)?;
    let comment = o.remove("comment");
    if let Some(cm) = comment {
        o.fields.push((Some("comment".into()), cm));
    }
    o.fields
        .push((Some("number".into()), Value::int(slot as u32)));
    if let Some(ci) = o.remove("colorIndex") {
        o.fields.push((Some("colorIndex".into()), ci));
    }
    Ok(o)
}

fn apply_cue_changes(conn: &Connection, key: &str, changes: &[CueChange]) -> Result<(), TxnError> {
    for c in changes {
        if let Some(a) = &c.after {
            if !a.kind.is_hot() {
                return Err(pre(format!(
                    "{} cannot be stored in djay (no memory cues)",
                    c.key
                )));
            }
        }
    }
    let mut doc = match load_doc(conn, &cols().user_data, key)? {
        Some(d) => d,
        None => {
            if changes.iter().any(|c| c.before.is_some()) {
                return Err(pre(format!("cue record for {key} disappeared")));
            }
            // Build a record from this track's own title id (as djay does).
            let c = cols();
            let mut tid = None;
            for coll in &c.title_ids {
                if let Some(d) = load_doc(conn, coll, key)? {
                    tid = Some(d);
                    break;
                }
            }
            if tid.is_none() {
                for coll in &c.locations {
                    let embedded = load_doc(conn, coll, key)?.and_then(|d| {
                        d.root
                            .as_object()?
                            .get("titleIDs")?
                            .as_items()?
                            .first()
                            .cloned()
                    });
                    if let Some(root) = embedded {
                        tid = Some(Document {
                            version: (3, 3),
                            root,
                        });
                        break;
                    }
                }
            }
            let tid = tid.ok_or_else(|| {
                pre(format!(
                    "djay has no title record for track {key}; play or analyse it in djay once, then sync again"
                ))
            })?;
            Document {
                version: (3, 3),
                root: Value::Object(Object {
                    class: "ADCMediaItemUserData".into(),
                    fields: vec![
                        (Some("uuid".into()), Value::Str(key.into())),
                        (
                            Some("titleIDs".into()),
                            Value::Array {
                                tag: tsaf::TAG_SET,
                                items: vec![tid.root],
                            },
                        ),
                        (
                            Some("cuePoints".into()),
                            Value::Array {
                                tag: tsaf::TAG_ARRAY,
                                items: vec![],
                            },
                        ),
                    ],
                }),
            }
        }
    };
    // Preconditions against the current record.
    let current: BTreeMap<CueSlotKey, Cue> = cues_of(&doc)
        .ok_or_else(|| pre("cue record shape changed"))?
        .into_iter()
        .map(|c| (c.key(), c))
        .collect();
    for c in changes {
        if current.get(&c.key) != c.before.as_ref() {
            return Err(pre(format!(
                "{} on track {key} changed since planning",
                c.key
            )));
        }
    }
    let root = doc
        .root
        .as_object_mut()
        .ok_or_else(|| pre("root is not an object"))?;
    if root.get("cuePoints").is_none() {
        root.set(
            "cuePoints",
            Value::Array {
                tag: tsaf::TAG_ARRAY,
                items: vec![],
            },
        );
    }
    let Some(Value::Array { items, .. }) = root.get_mut("cuePoints") else {
        return Err(pre("cuePoints is not an array"));
    };
    for c in changes {
        let CueSlotKey::Hot(slot) = c.key else {
            return Err(pre("memory cues are not supported in djay"));
        };
        let idx = items
            .iter()
            .position(|v| v.as_object().is_some_and(|o| cue_object_matches(o, slot)));
        match (&c.after, idx) {
            (None, Some(i)) => {
                items.remove(i);
            }
            (None, None) => {}
            (Some(a), Some(i)) => write_cue_fields(items[i].as_object_mut().unwrap(), a)?,
            (Some(a), None) => {
                let pos = items
                    .iter()
                    .position(|v| {
                        v.as_object()
                            .and_then(|o| o.get("number"))
                            .and_then(|n| n.as_int())
                            .is_some_and(|n| n > slot as i64)
                    })
                    .unwrap_or(items.len());
                items.insert(pos, Value::Object(new_cue_object(a)?));
            }
        }
    }
    if let Some(Value::Array { items, .. }) = root.get_mut("userChangedCloudKeys") {
        if !items.iter().any(|v| v.as_str() == Some("cuePoints")) {
            items.push(Value::Str("cuePoints".into()));
        }
    }
    store(conn, &cols().user_data, key, &doc)
}

pub(crate) fn playlist_doc(conn: &Connection, id: &str) -> Result<Document, TxnError> {
    let d = load_doc(conn, &cols().playlists, id)?
        .ok_or_else(|| pre(format!("playlist {id} disappeared")))?;
    let o = d
        .root
        .as_object()
        .ok_or_else(|| pre("playlist root is not an object"))?;
    if o.class != "ADCMediaItemPlaylist"
        || o.fields
            .iter()
            .filter_map(|(k, _)| k.as_deref())
            .any(library::is_smart_field)
    {
        return Err(pre(format!("playlist {id} has an unsupported shape")));
    }
    Ok(d)
}

pub(crate) fn current_entries(
    conn: &Connection,
    id: &str,
    d: &Document,
) -> Result<Vec<(String, String)>, TxnError> {
    let o = d.root.as_object().unwrap();
    let keys: Vec<String> = match o.get("itemUUIDs").and_then(|v| v.as_items()) {
        Some(list) => list
            .iter()
            .map(|it| {
                it.as_str()
                    .map(String::from)
                    .ok_or_else(|| pre("non-string item uuid"))
            })
            .collect::<Result<_, _>>()?,
        None => crate::index::view_item_keys(conn, id),
    };
    let mut out = Vec::with_capacity(keys.len());
    for u in keys {
        let item = load_doc(conn, &cols().playlist_items, &u)?
            .ok_or_else(|| pre(format!("item {u} missing")))?;
        let io = item.root.as_object().ok_or_else(|| pre("item root"))?;
        if io.str("playlistUUID") != Some(id) {
            return Err(pre(format!("item {u} belongs to another playlist")));
        }
        out.push((u, io.str("mediaItemUUID").unwrap_or_default().to_string()));
    }
    Ok(out)
}

fn new_uuid() -> String {
    Uuid::new_v4().to_string().to_uppercase()
}

fn item_doc(uuid: &str, playlist: &str, track: &str) -> Document {
    Document {
        version: (3, 3),
        root: Value::Object(Object {
            class: "ADCMediaItemPlaylistItem".into(),
            fields: vec![
                (Some("uuid".into()), Value::Str(uuid.into())),
                (Some("playlistUUID".into()), Value::Str(playlist.into())),
                (Some("mediaItemUUID".into()), Value::Str(track.into())),
            ],
        }),
    }
}

fn content_type_for(path: Option<&str>) -> &'static str {
    let ext = path
        .and_then(|p| p.rsplit('.').next())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("mp3") => "public.mp3",
        Some("wav") => "com.microsoft.waveform-audio",
        Some("aif" | "aiff") => "public.aiff-audio",
        Some("flac") => "org.xiph.flac",
        Some("m4a" | "alac" | "mp4") => "public.mpeg-4-audio",
        Some("aac") => "public.aac-audio",
        Some("ogg" | "opus") => "org.xiph.ogg",
        Some("wma") => "com.microsoft.windows-media-wma",
        _ => "public.audio",
    }
}

fn cf_now_bits() -> u64 {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64() - 978_307_200.0)
        .unwrap_or(0.0);
    secs.to_bits()
}

fn load_named_entities(
    conn: &Connection,
    coll: &str,
) -> Result<BTreeMap<String, String>, TxnError> {
    let mut map = BTreeMap::new();
    let mut st = conn.prepare("SELECT key, data FROM database2 WHERE collection = ?1")?;
    let rows = st.query_map([coll], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<Vec<u8>>>(1)?.unwrap_or_default(),
        ))
    })?;
    for row in rows {
        let (key, data) = row?;
        if let Ok(doc) = tsaf::decode(&data) {
            if let Some(name) = doc
                .root
                .as_object()
                .and_then(|o| o.str("name"))
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                map.entry(name.to_string()).or_insert(key);
            }
        }
    }
    Ok(map)
}

fn ensure_entity(
    conn: &Connection,
    coll: &str,
    class: &str,
    name: &str,
    cache: &mut BTreeMap<String, String>,
    touched: &mut BTreeSet<(String, String)>,
) -> Result<String, TxnError> {
    let trimmed = name.trim();
    if let Some(existing) = cache.get(trimmed) {
        return Ok(existing.clone());
    }
    let id = new_uuid();
    let doc = Document {
        version: (3, 3),
        root: Value::Object(Object {
            class: class.into(),
            fields: vec![
                (Some("uuid".into()), Value::Str(id.clone())),
                (Some("name".into()), Value::Str(trimmed.to_string())),
            ],
        }),
    };
    store(conn, coll, &id, &doc)?;
    touched.insert((coll.to_string(), id.clone()));
    cache.insert(trimmed.to_string(), id.clone());
    Ok(id)
}

fn build_title_id_value(
    key: &str,
    title: &str,
    artist: Option<&str>,
    duration_ms: Option<u64>,
) -> Value {
    let mut fields = vec![
        (Some("uuid".into()), Value::Str(key.into())),
        (Some("title".into()), Value::Str(title.into())),
    ];
    if let Some(a) = artist.map(str::trim).filter(|s| !s.is_empty()) {
        fields.push((Some("artist".into()), Value::Str(a.into())));
    }
    if let Some(ms) = duration_ms.filter(|&m| m > 0) {
        fields.push((
            Some("duration".into()),
            Value::f32((ms as f64 / 1000.0) as f32),
        ));
    }
    Value::Object(Object {
        class: "ADCMediaItemTitleID".into(),
        fields,
    })
}

#[allow(clippy::too_many_arguments)]
fn register_track(
    conn: &Connection,
    key: &str,
    source_native_id: Option<&str>,
    title: &str,
    artist: Option<&str>,
    album: Option<&str>,
    duration_ms: Option<u64>,
    local_path: Option<&str>,
    touched: &mut BTreeSet<(String, String)>,
    index: &mut crate::index::Changes,
    artist_cache: &mut BTreeMap<String, String>,
    album_cache: &mut BTreeMap<String, String>,
) -> Result<(), TxnError> {
    let c = cols();
    let rb_uri = source_native_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|id| format!("third-party:rekordbox:track:{id}"));

    // 1. Preserve an existing `ADCMediaItemTitleID` when present, or create one.
    let mut existing_title_id = None;
    let mut has_title_record = false;
    for coll in &c.title_ids {
        if let Some(b) = load(conn, coll, key)? {
            has_title_record = true;
            if let Ok(doc) = tsaf::decode(&b) {
                if doc
                    .root
                    .as_object()
                    .is_some_and(|o| o.class == "ADCMediaItemTitleID")
                    && tsaf::encode(&doc).is_ok()
                {
                    existing_title_id = Some(doc.root);
                }
            }
            break;
        }
    }
    let title_id_val =
        existing_title_id.unwrap_or_else(|| build_title_id_value(key, title, artist, duration_ms));
    if !has_title_record {
        let primary = c.title_primary().to_string();
        let doc = Document {
            version: (3, 3),
            root: title_id_val.clone(),
        };
        store(conn, &primary, key, &doc)?;
        touched.insert((primary, key.to_string()));
    }

    // 2. Create `ADCMediaItem` in `mediaItems` if absent, or repair any
    //    `NSOrderedSet` fields (`artistUUIDs`, etc.) that were stored with a
    //    wrong TSAF tag (such as v0.6.0's `NSSet` `0x0b`).
    match load(conn, &c.media_items, key)? {
        None => {
            let mut fields = vec![
                (Some("uuid".into()), Value::Str(key.into())),
                (Some("titleID".into()), title_id_val.clone()),
                (Some("title".into()), Value::Str(title.into())),
            ];
            if let Some(a) = artist.map(str::trim).filter(|s| !s.is_empty()) {
                let aid =
                    ensure_entity(conn, &c.artists, "ADCMediaArtist", a, artist_cache, touched)?;
                fields.push((
                    Some("artistUUIDs".into()),
                    Value::Array {
                        tag: tsaf::TAG_ORDERED_SET,
                        items: vec![Value::Str(aid)],
                    },
                ));
            }
            if let Some(al) = album.map(str::trim).filter(|s| !s.is_empty()) {
                let alid =
                    ensure_entity(conn, &c.albums, "ADCMediaAlbum", al, album_cache, touched)?;
                fields.push((Some("albumUUID".into()), Value::Str(alid)));
            }
            fields.push((Some("originSourceID".into()), Value::Str("file".into())));
            fields.push((
                Some("contentType".into()),
                Value::Str(content_type_for(local_path).into()),
            ));
            if let Some(ms) = duration_ms.filter(|&m| m > 0) {
                fields.push((
                    Some("duration".into()),
                    Value::f32((ms as f64 / 1000.0) as f32),
                ));
            }
            fields.push((Some("addedDate".into()), Value::Date(cf_now_bits())));
            let doc = Document {
                version: (3, 3),
                root: Value::Object(Object {
                    class: "ADCMediaItem".into(),
                    fields,
                }),
            };
            store(conn, &c.media_items, key, &doc)?;
            touched.insert((c.media_items.clone(), key.to_string()));
        }
        Some(existing_bytes) => {
            if tsaf::is_canonical(&existing_bytes) {
                if let Ok(mut doc) = tsaf::decode(&existing_bytes) {
                    let mut repaired = false;
                    if let Some(o) = doc.root.as_object_mut() {
                        if o.class == "ADCMediaItem" {
                            for field in library::MEDIA_ITEM_ORDERED_SET_FIELDS {
                                if let Some(Value::Array { tag, .. }) = o.get_mut(field) {
                                    if *tag != tsaf::TAG_ORDERED_SET {
                                        *tag = tsaf::TAG_ORDERED_SET;
                                        repaired = true;
                                    }
                                }
                            }
                        }
                    }
                    if repaired {
                        store(conn, &c.media_items, key, &doc)?;
                        touched.insert((c.media_items.clone(), key.to_string()));
                    }
                }
            }
        }
    }

    // 3. Create `localMediaItemLocations` (and location filename index) when no
    //    location record exists yet, or add `third-party:rekordbox:track:<ID>`
    //    to an unbookmarked local location so sandboxed djay Pro can resolve
    //    and play it via its rekordbox source. Existing `urlBookmarkData`
    //    records are never modified.
    let mut existing_loc: Option<(String, Vec<u8>)> = None;
    for coll in &c.locations {
        if let Some(bytes) = load(conn, coll, key)? {
            existing_loc = Some((coll.clone(), bytes));
            break;
        }
    }
    match existing_loc {
        None => {
            let mut source_uris: Vec<Value> = Vec::new();
            if let Some(uri) = &rb_uri {
                source_uris.push(Value::Url(uri.clone()));
            }
            if let Some(path) = local_path {
                source_uris.push(Value::Url(twolibrary_core::paths::to_djay_file_url(path)));
            }
            if !source_uris.is_empty() {
                let loc_coll = c.local_locations_primary().to_string();
                let loc_doc = Document {
                    version: (3, 3),
                    root: Value::Object(Object {
                        class: "ADCMediaItemLocation".into(),
                        fields: vec![
                            (Some("uuid".into()), Value::Str(key.into())),
                            (
                                Some("titleIDs".into()),
                                Value::Array {
                                    tag: tsaf::TAG_SET,
                                    items: vec![title_id_val],
                                },
                            ),
                            (
                                Some("sourceURIs".into()),
                                Value::Array {
                                    tag: tsaf::TAG_SET,
                                    items: source_uris,
                                },
                            ),
                        ],
                    }),
                };
                store(conn, &loc_coll, key, &loc_doc)?;
                touched.insert((loc_coll.clone(), key.to_string()));
                if let Some(path) = local_path {
                    if twolibrary_platform::sqlite::has_table(conn, crate::index::LOC_INDEX)? {
                        let idx_cols = twolibrary_platform::sqlite::table_columns(
                            conn,
                            crate::index::LOC_INDEX,
                        )?;
                        if idx_cols.iter().any(|x| x == "rowid")
                            && idx_cols.iter().any(|x| x == "fileName")
                        {
                            let loc_rowid: i64 = conn.query_row(
                                "SELECT rowid FROM database2 WHERE collection = ?1 AND key = ?2",
                                params![loc_coll, key],
                                |r| r.get(0),
                            )?;
                            let file_name = path.rsplit(['/', '\\']).next().unwrap_or(path);
                            conn.execute(
                                &format!(
                                    r#"INSERT INTO "{}"(rowid, fileName) VALUES(?1, ?2) ON CONFLICT(rowid) DO UPDATE SET fileName = excluded.fileName"#,
                                    crate::index::LOC_INDEX
                                ),
                                params![loc_rowid, file_name],
                            )?;
                            index.record_location(loc_rowid);
                        }
                    }
                }
            }
        }
        Some((loc_coll, bytes)) => {
            if let Some(uri) = &rb_uri {
                if loc_coll.to_ascii_lowercase().contains("local") && tsaf::is_canonical(&bytes) {
                    if let Ok(mut doc) = tsaf::decode(&bytes) {
                        let mut updated = false;
                        if let Some(o) = doc.root.as_object_mut() {
                            if o.class == "ADCMediaItemLocation"
                                && o.get("urlBookmarkData").is_none()
                            {
                                let has_rb = o
                                    .get("sourceURIs")
                                    .and_then(|v| v.as_items())
                                    .is_some_and(|items| {
                                        items.iter().any(|v| {
                                            v.as_str().is_some_and(|s| {
                                                s.starts_with("third-party:rekordbox:")
                                            })
                                        })
                                    });
                                if !has_rb {
                                    match o.get_mut("sourceURIs") {
                                        Some(Value::Array { items, .. }) => {
                                            items.insert(0, Value::Url(uri.clone()));
                                            updated = true;
                                        }
                                        None => {
                                            o.set(
                                                "sourceURIs",
                                                Value::Array {
                                                    tag: tsaf::TAG_SET,
                                                    items: vec![Value::Url(uri.clone())],
                                                },
                                            );
                                            updated = true;
                                        }
                                        _ => {}
                                    }
                                }
                            }
                        }
                        if updated {
                            store(conn, &loc_coll, key, &doc)?;
                            touched.insert((loc_coll, key.to_string()));
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

fn set_entries(
    conn: &Connection,
    id: &str,
    expected: &[String],
    desired: &[String],
    touched: &mut BTreeSet<(String, String)>,
) -> Result<(), TxnError> {
    let mut d = playlist_doc(conn, id)?;
    let cur = current_entries(conn, id, &d)?;
    let cur_tracks: Vec<String> = cur.iter().map(|(_, t)| t.clone()).collect();
    if cur_tracks != expected {
        return Err(pre(format!(
            "entries of playlist {id} changed since planning"
        )));
    }
    for t in desired {
        let c = cols();
        let mut known =
            load(conn, &c.media_items, t)?.is_some() || load(conn, &c.user_data, t)?.is_some();
        for coll in c.title_ids.iter().chain(c.locations.iter()) {
            known = known || load(conn, coll, t)?.is_some();
        }
        if !known {
            return Err(pre(format!("track {t} is not in the djay library")));
        }
    }
    // Reuse existing occurrences so that unchanged entries keep their ids.
    let mut pool: Vec<Option<(String, String)>> = cur.into_iter().map(Some).collect();
    let mut new_ids = Vec::with_capacity(desired.len());
    for t in desired {
        match pool
            .iter_mut()
            .find(|p| p.as_ref().is_some_and(|(_, tt)| tt == t))
        {
            Some(slot) => new_ids.push(slot.take().unwrap().0),
            None => {
                let u = new_uuid();
                store(conn, &cols().playlist_items, &u, &item_doc(&u, id, t))?;
                touched.insert((cols().playlist_items, u.clone()));
                new_ids.push(u);
            }
        }
    }
    for (u, _) in pool.into_iter().flatten() {
        delete(conn, &cols().playlist_items, &u)?;
        touched.insert((cols().playlist_items, u));
    }
    let o = d.root.as_object_mut().unwrap();
    let tag = match o.get("itemUUIDs") {
        Some(Value::Array { tag, .. }) => *tag,
        _ => 0x0c,
    };
    o.set(
        "itemUUIDs",
        Value::Array {
            tag,
            items: new_ids.into_iter().map(Value::Str).collect(),
        },
    );
    store(conn, &cols().playlists, id, &d)
}

/// Native ids the plan touches, for the unrelated-data digest.
fn touched_keys(conn: &Connection, ops: &[&Op]) -> Result<BTreeSet<(String, String)>, TxnError> {
    let mut t = BTreeSet::new();
    let c = cols();
    let mut touches_playlist_tree = false;
    for op in ops {
        match &op.action {
            Action::RegisterTrack {
                target_native_id, ..
            } => {
                t.insert((c.media_items.clone(), target_native_id.clone()));
                t.insert((c.title_primary().to_string(), target_native_id.clone()));
                t.insert((
                    c.local_locations_primary().to_string(),
                    target_native_id.clone(),
                ));
            }
            Action::UpdateCues {
                track_native_id, ..
            } => {
                t.insert((c.user_data.clone(), track_native_id.clone()));
            }
            Action::SetPlaylistEntries {
                playlist_native_id: id,
                ..
            }
            | Action::DeletePlaylist {
                playlist_native_id: id,
                ..
            } => {
                touches_playlist_tree = true;
                t.insert((c.playlists.clone(), id.clone()));
                if let Some(d) = load_doc(conn, &c.playlists, id)? {
                    for (u, _) in current_entries(conn, id, &d).unwrap_or_default() {
                        t.insert((c.playlist_items.clone(), u));
                    }
                }
            }
            Action::RenamePlaylist {
                playlist_native_id: id,
                ..
            } => {
                t.insert((c.playlists.clone(), id.clone()));
            }
            Action::MovePlaylist {
                playlist_native_id: id,
                ..
            }
            | Action::RepairPlaylist {
                playlist_native_id: id,
                ..
            } => {
                touches_playlist_tree = true;
                t.insert((c.playlists.clone(), id.clone()));
            }
            Action::CreatePlaylist { .. } => {
                touches_playlist_tree = true;
            }
        }
    }
    if touches_playlist_tree {
        if let Some(root_key) = crate::index::root_key_opt(conn, &c)? {
            t.insert((c.playlists.clone(), root_key));
        }
    }
    Ok(t)
}

pub fn apply_ops(setup: &DjayWriteSetup, ops: &[Op]) -> Result<DjayApplied, WriteError> {
    let mut mine: Vec<&Op> = ops.iter().filter(|o| o.target == Side::Djay).collect();
    for op in &mine {
        let missing: Vec<String> = op
            .requires
            .iter()
            .filter(|c| !setup.capabilities.contains(c))
            .map(|c| format!("{c:?}"))
            .collect();
        if !missing.is_empty() {
            return Err(WriteError::NotValidated {
                op: op.op_id.clone(),
                missing: missing.join(", "),
            });
        }
    }
    let ctx = WriteContext {
        app: DjApp::Djay,
        db_path: setup.db_path,
        key: None,
        probe: setup.probe,
        backup_root: setup.backup_root,
        journal_dir: setup.journal_dir,
        plan_id: setup.plan_id,
        ops: mine
            .iter()
            .map(|o| format!("{} {}", o.op_id, o.action.summary()))
            .collect(),
    };
    // Rows the plan may change: determined up front from the live database
    // (the app is closed), extended with rows created during the write.
    let pre_conn =
        twolibrary_platform::sqlite::open_read_only(setup.db_path, None).map_err(TxnError::from)?;
    let detected = library::detect_collections(&pre_conn).map_err(|e| pre(e.to_string()))?;
    COLS.with(|c| *c.borrow_mut() = detected);
    // Leave out what cannot be done in this library rather than failing the
    // whole write: top-level playlists need the root container, which can
    // only be learned from an existing playlist.
    let top = top_level_of(&pre_conn)?;
    let mut left_out: BTreeMap<String, String> = BTreeMap::new();
    for op in &mine {
        match &op.action {
            Action::CreatePlaylist { kind, .. } if *kind != PlaylistKind::Static => {
                left_out.insert(
                    op.op_id.clone(),
                    "creating folders in djay is not supported yet".into(),
                );
            }
            Action::CreatePlaylist {
                parent_native_id: None,
                ..
            }
            | Action::MovePlaylist {
                desired_parent: None,
                ..
            } if matches!(top, library::TopLevel::Unknown(_)) => {
                if let library::TopLevel::Unknown(why) = &top {
                    left_out.insert(op.op_id.clone(), why.clone());
                }
            }
            _ => {}
        }
    }
    loop {
        let before = left_out.len();
        for op in &mine {
            if !left_out.contains_key(&op.op_id) {
                if let Some(d) = op.depends_on.iter().find(|d| left_out.contains_key(*d)) {
                    let why = format!("depends on {d}, which was left out");
                    left_out.insert(op.op_id.clone(), why);
                }
            }
        }
        if left_out.len() == before {
            break;
        }
    }
    mine.retain(|o| !left_out.contains_key(&o.op_id));
    // Register tracks before cue updates and playlist writes that reference them.
    mine.sort_by_key(|o| {
        if matches!(o.action, Action::RegisterTrack { .. }) {
            0u8
        } else {
            1u8
        }
    });
    let skipped: Vec<(String, String)> = left_out.into_iter().collect();
    if mine.is_empty() {
        return Ok(DjayApplied {
            journal: None,
            created: BTreeMap::new(),
            registered: BTreeMap::new(),
            skipped,
        });
    }
    let touched = std::cell::RefCell::new(touched_keys(&pre_conn, &mine)?);
    let index = std::cell::RefCell::new(crate::index::Changes::prepare(&pre_conn, &cols(), &mine)?);
    drop(pre_conn);
    let created: std::cell::RefCell<BTreeMap<Uuid, String>> = Default::default();
    let registered: std::cell::RefCell<BTreeMap<Uuid, String>> = Default::default();
    let skip = |table: &str, v: &[rusqlite::types::Value]| -> bool {
        use rusqlite::types::Value as V;
        match table {
            "database2" => match (&v.get(1), &v.get(2)) {
                (Some(V::Text(c)), Some(V::Text(k))) => {
                    touched.borrow().contains(&(c.clone(), k.clone()))
                }
                _ => false,
            },
            "yap2" => {
                matches!((&v.first(), &v.get(1)), (Some(V::Text(e)), Some(V::Text(k))) if e.is_empty() && k == "snapshot")
                    || index.borrow().allows(table, v)
            }
            _ => index.borrow().allows(table, v),
        }
    };
    let journal = guarded_write(
        &ctx,
        &skip,
        |conn| {
            if mine.iter().any(|op| {
                !matches!(
                    op.action,
                    Action::UpdateCues { .. } | Action::RegisterTrack { .. }
                )
            }) {
                let prior = library::read_current(conn, SourceInfo::default())
                    .map_err(|e| pre(e.to_string()))?
                    .snapshot;
                if let Some(idx) = &prior.playlist_index {
                    if let Some(problem) = &idx.problem {
                        return Err(pre(problem));
                    }
                    for op in &mine {
                        let (id, repair) = match &op.action {
                            Action::RepairPlaylist {
                                playlist_native_id, ..
                            } => (playlist_native_id, true),
                            Action::RenamePlaylist {
                                playlist_native_id, ..
                            }
                            | Action::SetPlaylistEntries {
                                playlist_native_id, ..
                            }
                            | Action::DeletePlaylist {
                                playlist_native_id, ..
                            }
                            | Action::MovePlaylist {
                                playlist_native_id, ..
                            } => (playlist_native_id, false),
                            _ => continue,
                        };
                        let ok = if repair {
                            !idx.inconsistent.contains(id)
                                && (idx.unlisted.contains(id)
                                    || idx.incomplete_playlists.contains(id))
                        } else {
                            !idx.inconsistent.contains(id) && !idx.unlisted.contains(id)
                        };
                        if !ok {
                            return Err(pre("playlist index changed since comparison"));
                        }
                    }
                } else if mine
                    .iter()
                    .any(|op| matches!(op.action, Action::RepairPlaylist { .. }))
                {
                    return Err(pre("cannot repair a library without a playlist index"));
                }
            }
            let mut t = touched.borrow_mut();
            let mut idx_changes = index.borrow_mut();
            let mut deleted_rowids: BTreeMap<String, i64> = BTreeMap::new();
            let has_register = mine
                .iter()
                .any(|op| matches!(op.action, Action::RegisterTrack { .. }));
            let mut artist_cache = if has_register {
                load_named_entities(conn, &cols().artists)?
            } else {
                BTreeMap::new()
            };
            let mut album_cache = if has_register {
                load_named_entities(conn, &cols().albums)?
            } else {
                BTreeMap::new()
            };
            for op in &mine {
                match &op.action {
                    Action::RegisterTrack {
                        canonical,
                        source_native_id,
                        target_native_id,
                        title,
                        artist,
                        album,
                        duration_ms,
                        local_path,
                        ..
                    } => {
                        register_track(
                            conn,
                            target_native_id,
                            source_native_id.as_deref(),
                            title,
                            artist.as_deref(),
                            album.as_deref(),
                            *duration_ms,
                            local_path.as_deref(),
                            &mut t,
                            &mut idx_changes,
                            &mut artist_cache,
                            &mut album_cache,
                        )?;
                        registered
                            .borrow_mut()
                            .insert(*canonical, target_native_id.clone());
                    }
                    Action::UpdateCues {
                        track_native_id,
                        changes,
                        ..
                    } => apply_cue_changes(conn, track_native_id, changes)?,
                    Action::SetPlaylistEntries {
                        playlist_native_id,
                        expected,
                        desired,
                        ..
                    } => set_entries(conn, playlist_native_id, expected, desired, &mut t)?,
                    Action::RenamePlaylist {
                        playlist_native_id,
                        expected,
                        desired,
                        ..
                    } => {
                        let mut d = playlist_doc(conn, playlist_native_id)?;
                        let o = d.root.as_object_mut().unwrap();
                        if o.str("name") != Some(expected.as_str()) {
                            return Err(pre("playlist was renamed since planning"));
                        }
                        o.set("name", Value::Str(desired.clone()));
                        store(conn, &cols().playlists, playlist_native_id, &d)?;
                    }
                    Action::MovePlaylist {
                        playlist_native_id,
                        expected_parent,
                        desired_parent,
                        ..
                    } => {
                        let mut d = playlist_doc(conn, playlist_native_id)?;
                        let o = d.root.as_object_mut().unwrap();
                        let cur = o.str("parentUUID").map(String::from);
                        let top = top_level_of(conn)?;
                        let root = match &top {
                            library::TopLevel::Parent { uuid, .. } => Some(uuid.clone()),
                            _ => None,
                        };
                        let cur_norm = cur.clone().filter(|p| Some(p) != root.as_ref());
                        if cur_norm.as_ref() != expected_parent.as_ref() {
                            return Err(pre("playlist was moved since planning"));
                        }
                        match (desired_parent, &top) {
                            (Some(p), _) => o.set("parentUUID", Value::Str(p.clone())),
                            (None, library::TopLevel::Parent { uuid, .. }) => {
                                o.set("parentUUID", Value::Str(uuid.clone()))
                            }
                            (None, library::TopLevel::NoParent) => {
                                o.remove("parentUUID");
                            }
                            (None, library::TopLevel::Unknown(why)) => return Err(pre(why)),
                        }
                        store(conn, &cols().playlists, playlist_native_id, &d)?;
                    }
                    Action::CreatePlaylist {
                        canonical,
                        parent_native_id,
                        name,
                        kind,
                        entries,
                    } => {
                        if *kind != PlaylistKind::Static {
                            return Err(pre("creating djay folders is not supported"));
                        }
                        let parent = match (parent_native_id, top_level_of(conn)?) {
                            (Some(p), _) => Some(p.clone()),
                            (None, library::TopLevel::Parent { uuid, .. }) => Some(uuid),
                            (None, library::TopLevel::NoParent) => None,
                            (None, library::TopLevel::Unknown(why)) => return Err(pre(&why)),
                        };
                        let id = new_uuid();
                        let doc = Document {
                            version: (3, 3),
                            root: Value::Object(Object {
                                class: "ADCMediaItemPlaylist".into(),
                                fields: vec![
                                    (Some("uuid".into()), Value::Str(id.clone())),
                                    (Some("name".into()), Value::Str(name.clone())),
                                    (Some("type".into()), Value::int(1)),
                                    (
                                        Some("itemUUIDs".into()),
                                        Value::Array {
                                            tag: 0x0c,
                                            items: vec![],
                                        },
                                    ),
                                ],
                            }),
                        };
                        let mut doc = doc;
                        if let (Some(p), Some(o)) = (parent, doc.root.as_object_mut()) {
                            // Same field order as djay: uuid, name, parentUUID, …
                            o.fields
                                .insert(2, (Some("parentUUID".into()), Value::Str(p)));
                        }
                        store(conn, &cols().playlists, &id, &doc)?;
                        t.insert((cols().playlists, id.clone()));
                        set_entries(conn, &id, &[], entries, &mut t)?;
                        created.borrow_mut().insert(*canonical, id);
                    }
                    Action::RepairPlaylist {
                        playlist_native_id: id,
                        expected_name,
                        expected_entries,
                        ..
                    } => {
                        let mut doc = playlist_doc(conn, id)?;
                        let tracks: Vec<_> = current_entries(conn, id, &doc)?
                            .into_iter()
                            .map(|(_, tr)| tr)
                            .collect();
                        if doc.root.as_object().unwrap().str("name") != Some(expected_name.as_str())
                            || &tracks != expected_entries
                        {
                            return Err(pre("playlist changed since repair was planned"));
                        }
                        if doc.root.as_object().unwrap().str("parentUUID").is_none() {
                            if let library::TopLevel::Parent { uuid, .. } = top_level_of(conn)? {
                                let o = doc.root.as_object_mut().unwrap();
                                let pos = o.fields.len().min(2);
                                o.fields
                                    .insert(pos, (Some("parentUUID".into()), Value::Str(uuid)));
                                store(conn, &cols().playlists, id, &doc)?;
                            }
                        }
                    }
                    Action::DeletePlaylist {
                        playlist_native_id,
                        expected_name,
                        expected_entries,
                        ..
                    } => {
                        let d = playlist_doc(conn, playlist_native_id)?;
                        let o = d.root.as_object().unwrap();
                        let cur = current_entries(conn, playlist_native_id, &d)?;
                        let tracks: Vec<String> = cur.iter().map(|(_, t)| t.clone()).collect();
                        if o.str("name") != Some(expected_name.as_str())
                            || &tracks != expected_entries
                        {
                            return Err(pre("playlist changed since planning; not deleting"));
                        }
                        let mut has_child = false;
                        {
                            let mut st = conn.prepare(
                                "SELECT data FROM database2 WHERE collection = ?1 AND key != ?2",
                            )?;
                            let rows = st
                                .query_map(params![cols().playlists, playlist_native_id], |r| {
                                    Ok(r.get::<_, Option<Vec<u8>>>(0)?.unwrap_or_default())
                                })?;
                            for row in rows {
                                let data = row?;
                                if let Ok(child_doc) = tsaf::decode(&data) {
                                    if child_doc
                                        .root
                                        .as_object()
                                        .and_then(|co| co.str("parentUUID"))
                                        == Some(playlist_native_id.as_str())
                                    {
                                        has_child = true;
                                        break;
                                    }
                                }
                            }
                        }
                        if has_child {
                            return Err(pre("playlist has children; not deleting"));
                        }
                        let pl_rowid: i64 = conn.query_row(
                            "SELECT rowid FROM database2 WHERE collection=?1 AND key=?2",
                            params![cols().playlists, playlist_native_id],
                            |r| r.get(0),
                        )?;
                        deleted_rowids.insert(playlist_native_id.clone(), pl_rowid);
                        for (u, _) in cur {
                            delete(conn, &cols().playlist_items, &u)?;
                        }
                        delete(conn, &cols().playlists, playlist_native_id)?;
                    }
                }
            }
            idx_changes.publish(
                conn,
                &cols(),
                &mine,
                &created.borrow(),
                &deleted_rowids,
                &mut t,
            )?;
            drop(idx_changes);
            drop(t);
            // YapDatabase change counter, when it is a plain integer.
            if twolibrary_platform::sqlite::has_table(conn, "yap2")? {
                conn.execute("UPDATE yap2 SET data = data + 1 WHERE extension = '' AND key = 'snapshot' AND typeof(data) = 'integer'", [])?;
            }
            verify_after(conn, &mine, &created.borrow())
        },
        |ro| verify_after(ro, &mine, &created.borrow()),
    )?;
    Ok(DjayApplied {
        journal: Some(journal),
        created: created.into_inner(),
        registered: registered.into_inner(),
        skipped,
    })
}

/// Where top-level playlists hang in this library (see [`library::top_level`]).
fn top_level_of(conn: &Connection) -> Result<library::TopLevel, TxnError> {
    let mut st = conn.prepare("SELECT key, data FROM database2 WHERE collection=?1")?;
    let rows: Vec<(String, Vec<u8>)> = st
        .query_map([cols().playlists], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let records: Vec<(String, Option<String>, Option<i64>)> = rows
        .iter()
        .filter_map(|(k, b)| {
            let d = tsaf::decode(b).ok()?;
            let o = d.root.as_object()?;
            Some((
                k.clone(),
                o.str("parentUUID").map(String::from),
                o.get("type").and_then(|v| v.as_int()),
            ))
        })
        .collect();
    Ok(library::top_level(&records))
}

fn verify_after(
    ro: &Connection,
    ops: &[&Op],
    created: &BTreeMap<Uuid, String>,
) -> Result<(), TxnError> {
    let read = library::read_current(ro, SourceInfo::default())
        .map_err(|e| TxnError::Verify(e.to_string()))?;
    let snap = &read.snapshot;
    for op in ops {
        if let Some(index) = &snap.playlist_index {
            if let Some(problem) = &index.problem {
                return Err(TxnError::Verify(problem.clone()));
            }
            let id = match &op.action {
                Action::CreatePlaylist { canonical, .. } => created.get(canonical),
                Action::RepairPlaylist {
                    playlist_native_id, ..
                }
                | Action::RenamePlaylist {
                    playlist_native_id, ..
                }
                | Action::SetPlaylistEntries {
                    playlist_native_id, ..
                }
                | Action::MovePlaylist {
                    playlist_native_id, ..
                } => Some(playlist_native_id),
                _ => None,
            };
            if let Some(id) = id {
                if !snap.listed(id)
                    || index.inconsistent.contains(id)
                    || !snap.playlists.contains_key(id)
                {
                    return Err(TxnError::Verify(
                        "the djay browser does not match the written playlist".into(),
                    ));
                }
                let all_have_media = snap.playlists[id]
                    .entries
                    .iter()
                    .all(|e| read.facts.media_items.contains(&e.track_native_id));
                if all_have_media && index.incomplete_playlists.contains(id) {
                    return Err(TxnError::Verify(
                        "the djay playlist track links or root children are incomplete after write"
                            .into(),
                    ));
                }
                // Check exact order in view_mediaItemPlaylistView as well.
                let view_keys = crate::index::view_item_keys(ro, id);
                let rec_keys: Vec<String> = snap.playlists[id]
                    .entries
                    .iter()
                    .map(|e| e.occurrence_id.clone())
                    .collect();
                if view_keys != rec_keys {
                    return Err(TxnError::Verify(
                        "the djay playlist track order does not match the browser view".into(),
                    ));
                }
            }
        }
        match &op.action {
            Action::RegisterTrack {
                source_native_id,
                target_native_id,
                local_path,
                ..
            } => {
                if !read.facts.media_items.contains(target_native_id)
                    || !snap.tracks.contains_key(target_native_id)
                {
                    return Err(TxnError::Verify(format!(
                        "registered track {target_native_id} did not read back in mediaItems"
                    )));
                }
                if read.facts.repairable_media_items.contains(target_native_id) {
                    return Err(TxnError::Verify(format!(
                        "registered track {target_native_id} still has an invalid NSOrderedSet TSAF tag"
                    )));
                }
                if source_native_id.is_some()
                    && local_path.is_some()
                    && read.facts.unlinked_local_tracks.contains(target_native_id)
                {
                    return Err(TxnError::Verify(format!(
                        "registered track {target_native_id} is still missing its rekordbox location URI"
                    )));
                }
            }
            Action::UpdateCues {
                track_native_id,
                changes,
                ..
            } => {
                let cues = snap.cues.get(track_native_id).ok_or_else(|| {
                    TxnError::Verify(format!("cues of {track_native_id} unreadable after write"))
                })?;
                let idx: BTreeMap<CueSlotKey, &Cue> = cues.iter().map(|c| (c.key(), c)).collect();
                for c in changes {
                    let got = idx.get(&c.key);
                    let ok = match (&c.after, got) {
                        (None, None) => true,
                        (Some(a), Some(g)) => {
                            g.start_us.abs_diff(a.start_us) <= 1_000
                                && g.kind == a.kind
                                && match (g.end_us, a.end_us) {
                                    (None, None) => true,
                                    (Some(x), Some(y)) => x.abs_diff(y) <= 1_000,
                                    _ => false,
                                }
                                && g.slot == a.slot
                                && g.label.as_deref().unwrap_or("")
                                    == a.label.as_deref().unwrap_or("")
                        }
                        _ => false,
                    };
                    if !ok {
                        return Err(TxnError::Verify(format!(
                            "{} on {track_native_id} did not read back as written",
                            c.key
                        )));
                    }
                }
            }
            Action::RepairPlaylist {
                playlist_native_id,
                expected_entries: desired,
                ..
            }
            | Action::SetPlaylistEntries {
                playlist_native_id,
                desired,
                ..
            } => {
                let p = snap
                    .playlists
                    .get(playlist_native_id)
                    .ok_or_else(|| TxnError::Verify("playlist vanished".into()))?;
                let got: Vec<&String> = p.entries.iter().map(|e| &e.track_native_id).collect();
                if got != desired.iter().collect::<Vec<_>>() || p.read_only_reason.is_some() {
                    return Err(TxnError::Verify(format!(
                        "entries of {playlist_native_id} did not read back as written"
                    )));
                }
            }
            Action::RenamePlaylist {
                playlist_native_id,
                desired,
                ..
            } => {
                if snap.playlists.get(playlist_native_id).map(|p| &p.name) != Some(desired) {
                    return Err(TxnError::Verify("rename did not read back".into()));
                }
            }
            Action::MovePlaylist {
                playlist_native_id,
                desired_parent,
                ..
            } => {
                if snap
                    .playlists
                    .get(playlist_native_id)
                    .map(|p| &p.parent_native_id)
                    != Some(desired_parent)
                {
                    return Err(TxnError::Verify("move did not read back".into()));
                }
            }
            Action::CreatePlaylist {
                canonical,
                name,
                entries,
                ..
            } => {
                let id = created
                    .get(canonical)
                    .ok_or_else(|| TxnError::Verify("created playlist not recorded".into()))?;
                let p = snap
                    .playlists
                    .get(id)
                    .ok_or_else(|| TxnError::Verify("created playlist missing".into()))?;
                let got: Vec<&String> = p.entries.iter().map(|e| &e.track_native_id).collect();
                if &p.name != name || got != entries.iter().collect::<Vec<_>>() {
                    return Err(TxnError::Verify(
                        "created playlist did not read back".into(),
                    ));
                }
            }
            Action::DeletePlaylist {
                playlist_native_id, ..
            } => {
                if snap.playlists.contains_key(playlist_native_id) {
                    return Err(TxnError::Verify("deleted playlist still present".into()));
                }
            }
        }
    }
    let _ = CUE_FIELDS;
    Ok(())
}

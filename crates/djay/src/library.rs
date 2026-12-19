//! Reading a djay `MediaLibrary.db` (YapDatabase on SQLite, TSAF values) into
//! the vendor-neutral model.
//!
//! Collections and classes used (observed in djay Pro 5 records published by
//! djay-connect and setlist-sync; **hypotheses for djay Pro 6** until the
//! real-app validation in `docs/COMPATIBILITY.md` is recorded):
//!
//! | collection | class | fields used |
//! |---|---|---|
//! | `mediaItemTitleIDs` | `ADCMediaItemTitleID` | `title`, `artist`, `duration` |
//! | `localMediaItemLocations`, `mediaItemLocations`, `globalMediaItemLocations` | `ADCMediaItemLocation` | `sourceURIs` |
//! | `mediaItemPlaylists` | `ADCMediaItemPlaylist` | `uuid`, `name`, `parentUUID`, `type`, `itemUUIDs` |
//! | `mediaItemPlaylistItems` | `ADCMediaItemPlaylistItem` | `uuid`, `playlistUUID`, `mediaItemUUID` |
//! | `mediaItemUserData` | `ADCMediaItemUserData` | `cuePoints` (`ADCCuePoint`: `time`, `endTime`, `comment`, `number`, `colorIndex`) |

use crate::tsaf::{self, Object, Value};
use rusqlite::Connection;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use twolibrary_core::cue::{Cue, CueColor, CueKind};
use twolibrary_core::model::{
    Availability, LibrarySnapshot, Playlist, PlaylistEntry, PlaylistKind, Side, SourceInfo, Track,
};
use twolibrary_core::paths::normalize_location;
use twolibrary_platform::sqlite::{has_table, schema_fingerprint, table_columns, DbError};

pub const MEDIA_ITEMS: &str = "mediaItems";
pub const ARTISTS: &str = "mediaArtists";
pub const ALBUMS: &str = "mediaAlbums";
pub const GENRES: &str = "mediaGenres";
pub const TITLE_IDS: &str = "mediaItemTitleIDs";
pub const LOCATIONS: [&str; 3] = [
    "localMediaItemLocations",
    "mediaItemLocations",
    "globalMediaItemLocations",
];
pub const ANALYZED: &str = "mediaItemAnalyzedData";
pub const PLAYLISTS: &str = "mediaItemPlaylists";
pub const PLAYLIST_ITEMS: &str = "mediaItemPlaylistItems";
pub const USER_DATA: &str = "mediaItemUserData";

pub const PLAYLIST_FIELDS: [&str; 5] = ["uuid", "name", "parentUUID", "type", "itemUUIDs"];
pub const ITEM_FIELDS: [&str; 3] = ["uuid", "playlistUUID", "mediaItemUUID"];
pub const CUE_FIELDS: [&str; 5] = ["time", "endTime", "comment", "number", "colorIndex"];

pub(crate) fn is_smart_field(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    l.contains("smart")
        || l.contains("predicate")
        || l.contains("filter")
        || l.contains("criteria")
        || l.contains("query")
}

/// `ADCMediaItem` fields whose ObjC property type in djay Pro is `NSOrderedSet`
/// (TSAF tag `0x0c`), never `NSSet` (`0x0b`).
pub(crate) const MEDIA_ITEM_ORDERED_SET_FIELDS: [&str; 3] =
    ["artistUUIDs", "genreUUIDs", "albumArtistUUIDs"];

pub(crate) fn has_bad_ordered_set_tag(o: &Object) -> bool {
    if o.class != "ADCMediaItem" {
        return false;
    }
    MEDIA_ITEM_ORDERED_SET_FIELDS.iter().any(|field| {
        matches!(
            o.get(field),
            Some(Value::Array { tag, .. }) if *tag != tsaf::TAG_ORDERED_SET
        )
    })
}

#[derive(Debug, thiserror::Error)]
pub enum DjayError {
    #[error("not a djay library: {0}")]
    NotALibrary(String),
    #[error(transparent)]
    Db(#[from] DbError),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
}

/// Per-record facts the writer needs.
#[derive(Debug, Clone, Default, Serialize)]
pub struct RecordFacts {
    /// Track keys whose user-data record exists and re-encodes byte-exactly.
    pub editable_user_data: BTreeSet<String>,
    pub user_data_present: BTreeSet<String>,
    /// Track keys that have a collection record in `mediaItems` (`ADCMediaItem`).
    pub media_items: BTreeSet<String>,
    /// `mediaItems` keys whose `NSOrderedSet` fields (`artistUUIDs`,
    /// `genreUUIDs`, `albumArtistUUIDs`) have a wrong TSAF tag (e.g. `0x0b`).
    pub repairable_media_items: BTreeSet<String>,
    /// `mediaItems` keys in a bookmark-using library whose local location has
    /// `file://` without `urlBookmarkData` or `third-party:rekordbox:`.
    pub unlinked_local_tracks: BTreeSet<String>,
    /// Playlist uuid -> raw parentUUID (may reference a root container).
    pub raw_parent: BTreeMap<String, String>,
    /// YapDatabase extensions registered in `yap2` (views, indexes, ...).
    pub extensions: Vec<String>,
    pub yap_snapshot: Option<i64>,
    pub records_undecodable: usize,
    /// Where each kind of record was found.
    pub collections: Collections,
}

pub struct DjayRead {
    pub snapshot: LibrarySnapshot,
    pub facts: RecordFacts,
}

fn rows(conn: &Connection, collection: &str) -> rusqlite::Result<Vec<(String, Vec<u8>)>> {
    conn.prepare("SELECT key, data FROM database2 WHERE collection = ?1")?
        .query_map([collection], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<Vec<u8>>>(1)?.unwrap_or_default(),
            ))
        })?
        .collect()
}

pub fn validate_schema(conn: &Connection) -> Result<(), DjayError> {
    if !has_table(conn, "database2")? {
        return Err(DjayError::NotALibrary(
            "no database2 table (not a YapDatabase store)".into(),
        ));
    }
    let cols = table_columns(conn, "database2")?;
    for c in ["rowid", "collection", "key", "data", "metadata"] {
        if !cols.iter().any(|x| x == c) {
            return Err(DjayError::NotALibrary(format!(
                "database2 lacks column {c}"
            )));
        }
    }
    Ok(())
}

/// Convert an `ADCCuePoint` into the neutral model. `None` for shapes this
/// adapter does not understand.
pub fn cue_from_object(o: &Object) -> Option<Cue> {
    if o.class != "ADCCuePoint" {
        return None;
    }
    let time = o.get("time")?.as_f64()?;
    let end = o.get("endTime").and_then(|v| v.as_f64()).unwrap_or(-1.0);
    let number = o.get("number")?.as_int()?;
    if !(0..=255).contains(&number) || !time.is_finite() {
        return None;
    }
    let mut native = BTreeMap::new();
    for (k, v) in &o.fields {
        let known = k.as_deref().is_some_and(|k| CUE_FIELDS.contains(&k));
        if !known {
            native.insert(
                format!("djay.{}", k.as_deref().unwrap_or("_")),
                format!("{v:?}"),
            );
        }
    }
    let is_loop = end >= 0.0 && end > time;
    Some(Cue {
        kind: if is_loop {
            CueKind::HotLoop
        } else {
            CueKind::HotCue
        },
        slot: Some(number as u8),
        start_us: (time * 1e6).round() as i64,
        end_us: is_loop.then(|| (end * 1e6).round() as i64),
        label: o.str("comment").map(String::from).filter(|s| !s.is_empty()),
        color: o
            .get("colorIndex")
            .and_then(|v| v.as_int())
            .map(|i| CueColor {
                palette: "djay.colorIndex".into(),
                value: i,
                rgb: None,
            }),
        source_key: None,
        native,
    })
}

pub fn cues_of(doc: &tsaf::Document) -> Option<Vec<Cue>> {
    let root = doc.root.as_object()?;
    if root.class != "ADCMediaItemUserData" {
        return None;
    }
    match root.get("cuePoints") {
        None => Some(vec![]),
        Some(v) => v
            .as_items()?
            .iter()
            .map(|c| c.as_object().and_then(cue_from_object))
            .collect(),
    }
}

/// Where each kind of record lives in this library. djay 5 used the
/// collection names in the constants above; other versions may move records,
/// so collections are recognised by the class of the records they hold.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Collections {
    pub media_items: String,
    pub artists: String,
    pub albums: String,
    pub genres: String,
    pub title_ids: Vec<String>,
    pub locations: Vec<String>,
    pub analyzed: Vec<String>,
    pub playlists: String,
    pub playlist_items: String,
    pub user_data: String,
    /// Collections with other record classes: (collection, class, rows).
    pub other: Vec<(String, String, i64)>,
}

impl Default for Collections {
    fn default() -> Self {
        Collections {
            media_items: MEDIA_ITEMS.into(),
            artists: ARTISTS.into(),
            albums: ALBUMS.into(),
            genres: GENRES.into(),
            title_ids: vec![TITLE_IDS.into()],
            locations: LOCATIONS.iter().map(|s| s.to_string()).collect(),
            analyzed: vec![ANALYZED.into()],
            playlists: PLAYLISTS.into(),
            playlist_items: PLAYLIST_ITEMS.into(),
            user_data: USER_DATA.into(),
            other: vec![],
        }
    }
}

impl Collections {
    /// The collection title records are created in.
    pub fn title_primary(&self) -> &str {
        self.title_ids
            .iter()
            .find(|c| *c == TITLE_IDS)
            .or(self.title_ids.first())
            .map(|s| s.as_str())
            .unwrap_or(TITLE_IDS)
    }

    /// The collection local file locations are created in.
    pub fn local_locations_primary(&self) -> &str {
        self.locations
            .iter()
            .find(|c| *c == "localMediaItemLocations")
            .or_else(|| {
                self.locations
                    .iter()
                    .find(|c| c.to_ascii_lowercase().contains("local"))
            })
            .map(|s| s.as_str())
            .unwrap_or("localMediaItemLocations")
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Role {
    MediaItem,
    Artist,
    Album,
    Genre,
    TitleId,
    Location,
    Analyzed,
    Playlist,
    PlaylistItem,
    UserData,
}

fn role_of(class: &str) -> Option<Role> {
    let c = class;
    if c.ends_with("PlaylistItem") || c.ends_with("PlaylistEntry") {
        Some(Role::PlaylistItem)
    } else if c.ends_with("Playlist") {
        Some(Role::Playlist)
    } else if c.ends_with("TitleID") || c.ends_with("TitleId") {
        Some(Role::TitleId)
    } else if c.contains("Location") {
        Some(Role::Location)
    } else if c.contains("UserData") {
        Some(Role::UserData)
    } else if c.contains("Analyzed") || c.contains("Analysis") {
        Some(Role::Analyzed)
    } else if c == "ADCMediaItem" || (c.ends_with("MediaItem") && !c.contains("ContentPack")) {
        Some(Role::MediaItem)
    } else if c.ends_with("MediaArtist") {
        Some(Role::Artist)
    } else if c.ends_with("MediaAlbum") {
        Some(Role::Album)
    } else if c.ends_with("MediaGenre") {
        Some(Role::Genre)
    } else {
        None
    }
}

fn role_by_name(coll: &str) -> Option<Role> {
    match coll {
        MEDIA_ITEMS => Some(Role::MediaItem),
        ARTISTS => Some(Role::Artist),
        ALBUMS => Some(Role::Album),
        GENRES => Some(Role::Genre),
        TITLE_IDS => Some(Role::TitleId),
        ANALYZED => Some(Role::Analyzed),
        PLAYLISTS => Some(Role::Playlist),
        PLAYLIST_ITEMS => Some(Role::PlaylistItem),
        USER_DATA => Some(Role::UserData),
        c if LOCATIONS.contains(&c) => Some(Role::Location),
        c if c.contains("Analyzed") => Some(Role::Analyzed),
        _ => None,
    }
}

/// Recognise collections by sampling their records' classes.
pub fn detect_collections(conn: &Connection) -> rusqlite::Result<Collections> {
    let counts: Vec<(String, i64)> = conn
        .prepare("SELECT collection, count(*) FROM database2 GROUP BY collection")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut by_role: BTreeMap<u8, Vec<String>> = BTreeMap::new();
    let mut other = Vec::new();
    for (coll, n) in counts {
        let samples: Vec<Vec<u8>> = conn
            .prepare("SELECT data FROM database2 WHERE collection = ?1 LIMIT 4")?
            .query_map([&coll], |r| {
                r.get::<_, Option<Vec<u8>>>(0)
                    .map(|v| v.unwrap_or_default())
            })?
            .collect::<Result<_, _>>()?;
        let mut class = None;
        for b in &samples {
            if let Ok(d) = tsaf::decode(b) {
                if let Some(o) = d.root.as_object() {
                    class = Some(o.class.clone());
                    break;
                }
            }
        }
        let role = class
            .as_deref()
            .and_then(role_of)
            .or_else(|| role_by_name(&coll));
        match role {
            Some(r) => by_role.entry(r as u8).or_default().push(coll),
            None => other.push((coll, class.unwrap_or_else(|| "?".into()), n)),
        }
    }
    let mut c = Collections {
        title_ids: vec![],
        locations: vec![],
        analyzed: vec![],
        other,
        ..Default::default()
    };
    let pick = |list: Option<&Vec<String>>, preferred: &str| -> String {
        list.and_then(|l| {
            l.iter()
                .find(|x| *x == preferred)
                .or_else(|| l.first())
                .cloned()
        })
        .unwrap_or_else(|| preferred.to_string())
    };
    c.media_items = pick(by_role.get(&(Role::MediaItem as u8)), MEDIA_ITEMS);
    c.artists = pick(by_role.get(&(Role::Artist as u8)), ARTISTS);
    c.albums = pick(by_role.get(&(Role::Album as u8)), ALBUMS);
    c.genres = pick(by_role.get(&(Role::Genre as u8)), GENRES);
    c.playlists = pick(by_role.get(&(Role::Playlist as u8)), PLAYLISTS);
    c.playlist_items = pick(by_role.get(&(Role::PlaylistItem as u8)), PLAYLIST_ITEMS);
    c.user_data = pick(by_role.get(&(Role::UserData as u8)), USER_DATA);
    c.title_ids = by_role
        .remove(&(Role::TitleId as u8))
        .unwrap_or_else(|| vec![TITLE_IDS.into()]);
    let mut locs = by_role.remove(&(Role::Location as u8)).unwrap_or_default();
    // Local locations first: they win over synced/global ones.
    locs.sort_by_key(|l| (!l.to_ascii_lowercase().contains("local"), l.clone()));
    c.locations = locs;
    c.analyzed = by_role.remove(&(Role::Analyzed as u8)).unwrap_or_default();
    Ok(c)
}

/// Extract the POSIX path from macOS bookmark data (`book` format).
pub fn bookmark_path(b: &[u8]) -> Option<String> {
    let u32_at =
        |o: usize| -> Option<u32> { Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?)) };
    if b.get(0..4)? != b"book" {
        return None;
    }
    let data = u32_at(12)? as usize;
    let mut toc = u32_at(data)? as usize;
    let item = |off: usize| -> Option<(u32, &[u8])> {
        let at = data + off;
        let len = u32_at(at)? as usize;
        let ty = u32_at(at + 4)?;
        Some((ty, b.get(at + 8..at + 8 + len)?))
    };
    for _ in 0..16 {
        let base = data + toc;
        if u32_at(base + 4)? != 0xffff_fffe {
            return None;
        }
        let next = u32_at(base + 12)? as usize;
        let count = u32_at(base + 16)? as usize;
        for i in 0..count.min(256) {
            let e = base + 20 + i * 12;
            if u32_at(e)? & 0x7fff_ffff != 0x1004 {
                continue;
            }
            let (ty, arr) = item(u32_at(e + 4)? as usize)?;
            if ty != 0x0601 {
                return None;
            }
            let mut parts = Vec::new();
            for c in arr.chunks_exact(4) {
                let off = u32::from_le_bytes(c.try_into().ok()?) as usize;
                let (sty, sb) = item(off)?;
                if sty != 0x0101 {
                    return None;
                }
                parts.push(String::from_utf8_lossy(sb).into_owned());
            }
            if parts.is_empty() {
                return None;
            }
            return Some(format!("/{}", parts.join("/")));
        }
        if next == 0 {
            break;
        }
        toc = next;
    }
    None
}

const AUDIO_EXT: [&str; 12] = [
    ".mp3", ".m4a", ".aac", ".wav", ".aif", ".aiff", ".flac", ".alac", ".ogg", ".mp4", ".wma",
    ".opus",
];

fn looks_like_file(s: &str) -> bool {
    if s.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("file:")) {
        return true;
    }
    let lower = s.to_ascii_lowercase();
    let abs = s.starts_with('/')
        || s.starts_with("\\\\")
        || (s.len() > 3 && s.as_bytes()[1] == b':' && s.as_bytes()[0].is_ascii_alphabetic());
    abs && AUDIO_EXT.iter().any(|e| lower.ends_with(e))
}

fn looks_like_stream(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    [
        "spotify:",
        "tidal:",
        "soundcloud:",
        "beatport",
        "applemusic:",
        "apple-music",
        "deezer:",
        "itunes:",
        "ipod-library:",
        "http://",
        "https://",
    ]
    .iter()
    .any(|p| l.starts_with(p))
}

/// Metadata and locations gathered for one key from every record.
#[derive(Default)]
struct Gathered {
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    duration: Option<f64>,
    files: Vec<String>,
    streams: Vec<String>,
}

fn duration_secs(v: &Value) -> Option<f64> {
    v.as_f64().filter(|d| d.is_finite() && *d > 0.0)
}

fn gather(v: &Value, g: &mut Gathered, depth: usize) {
    if depth > 6 {
        return;
    }
    match v {
        Value::Str(s) | Value::Url(s) => {
            if looks_like_file(s) {
                g.files.push(s.clone());
            } else if looks_like_stream(s) {
                g.streams.push(s.clone());
            }
        }
        Value::Data(d) => {
            if let Some(p) = bookmark_path(d) {
                g.files.push(p);
            }
        }
        Value::Array { items, .. } => {
            for i in items {
                gather(i, g, depth + 1);
            }
        }
        Value::Object(o) => {
            // Cue points carry comments, not titles.
            if o.class == "ADCCuePoint" {
                return;
            }
            let is_title = o.class.ends_with("TitleID") || o.class.ends_with("TitleId");
            let is_media_item = o.class == "ADCMediaItem"
                || (o.class.ends_with("MediaItem") && !o.class.contains("ContentPack"));
            let s = |k: &str| {
                o.str(k)
                    .map(str::trim)
                    .filter(|x| !x.is_empty())
                    .map(String::from)
            };
            if is_title || is_media_item || (o.get("title").is_some() && o.get("artist").is_some())
            {
                if g.title.is_none() {
                    g.title = s("title");
                }
                if g.artist.is_none() {
                    g.artist = s("artist");
                }
                if g.album.is_none() {
                    g.album = s("album");
                }
                if g.duration.is_none() {
                    g.duration = o.get("duration").and_then(duration_secs);
                }
            }
            for (_, f) in &o.fields {
                gather(f, g, depth + 1);
            }
        }
        _ => {}
    }
}

pub fn read(conn: &Connection, source: SourceInfo) -> Result<DjayRead, DjayError> {
    let tx = conn.unchecked_transaction()?;
    let result = read_current(conn, source)?;
    tx.finish()?;
    Ok(result)
}

/// Called inside the reader's snapshot or the writer's transaction.
pub(crate) fn read_current(
    conn: &Connection,
    mut source: SourceInfo,
) -> Result<DjayRead, DjayError> {
    validate_schema(conn)?;
    source.schema_fingerprint = schema_fingerprint(conn)?;
    let mut snap = LibrarySnapshot::empty(Side::Djay, source);
    let mut facts = RecordFacts::default();
    let cols = detect_collections(conn)?;
    let mut bad = 0usize;
    let mut decode = |coll: &str, key: &str, b: &[u8]| -> Option<tsaf::Document> {
        match tsaf::decode(b) {
            Ok(d) => Some(d),
            Err(e) => {
                bad += 1;
                if bad <= 20 {
                    tracing::warn!("{coll}/{key}: {e}");
                }
                None
            }
        }
    };

    // Entity name maps (`mediaArtists`, `mediaAlbums`) used by `ADCMediaItem`.
    let mut artist_names: HashMap<String, String> = HashMap::new();
    let mut album_names: HashMap<String, String> = HashMap::new();
    for (coll, map) in [
        (&cols.artists, &mut artist_names),
        (&cols.albums, &mut album_names),
    ] {
        for (key, b) in rows(conn, coll)? {
            if let Ok(d) = tsaf::decode(&b) {
                if let Some(name) = d
                    .root
                    .as_object()
                    .and_then(|o| o.str("name"))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    map.insert(key, name.to_string());
                }
            }
        }
    }

    // Track keys that have an actual collection record in `mediaItems`.
    {
        let mut st = conn.prepare("SELECT key FROM database2 WHERE collection = ?1")?;
        for key in st.query_map([&cols.media_items], |r| r.get::<_, String>(0))? {
            facts.media_items.insert(key?);
        }
    }

    // Tracks: every mediaItem, title, location and user-data record contributes
    // what it knows about its key (title, artist, album, length, file location).
    let mut gathered: BTreeMap<String, Gathered> = BTreeMap::new();
    let mut identity: BTreeSet<String> = BTreeSet::new();
    let mut sources: Vec<(String, bool)> = Vec::new();
    sources.push((cols.media_items.clone(), true));
    for c in &cols.title_ids {
        sources.push((c.clone(), true));
    }
    for c in &cols.locations {
        sources.push((c.clone(), true));
    }
    sources.push((cols.user_data.clone(), false));
    let mut user_data_rows: Vec<(String, Vec<u8>)> = Vec::new();
    let mut has_any_bookmark = false;
    let mut linked_locations: BTreeSet<String> = BTreeSet::new();
    let mut local_file_locations: BTreeSet<String> = BTreeSet::new();
    for (coll, is_identity) in &sources {
        let is_location_coll = cols.locations.iter().any(|c| c == coll);
        let is_local_location_coll =
            is_location_coll && coll.to_ascii_lowercase().contains("local");
        let mut st =
            conn.prepare("SELECT key, data, metadata FROM database2 WHERE collection = ?1")?;
        let rows: Vec<(String, Vec<u8>, Option<Vec<u8>>)> = st
            .query_map([coll], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<Vec<u8>>>(1)?.unwrap_or_default(),
                    r.get::<_, Option<Vec<u8>>>(2).ok().flatten(),
                ))
            })?
            .collect::<Result<_, _>>()?;
        for (key, b, meta) in rows {
            let g = gathered.entry(key.clone()).or_default();
            if let Some(d) = decode(coll, &key, &b) {
                if *coll == cols.media_items {
                    if let Some(o) = d.root.as_object() {
                        if has_bad_ordered_set_tag(o) {
                            facts.repairable_media_items.insert(key.clone());
                        }
                        if g.artist.is_none() {
                            if let Some(ids) = o.get("artistUUIDs").and_then(|v| v.as_items()) {
                                let names: Vec<&str> = ids
                                    .iter()
                                    .filter_map(|v| v.as_str())
                                    .filter_map(|u| artist_names.get(u).map(String::as_str))
                                    .collect();
                                if !names.is_empty() {
                                    g.artist = Some(names.join(", "));
                                }
                            }
                        }
                        if g.album.is_none() {
                            if let Some(a) = o.str("albumUUID").and_then(|u| album_names.get(u)) {
                                g.album = Some(a.clone());
                            }
                        }
                    }
                } else if is_location_coll {
                    if let Some(o) = d.root.as_object() {
                        let has_bm = o.get("urlBookmarkData").is_some();
                        let uris = o.get("sourceURIs").and_then(|v| v.as_items());
                        let has_rb = uris.is_some_and(|items| {
                            items.iter().any(|v| {
                                v.as_str()
                                    .is_some_and(|s| s.starts_with("third-party:rekordbox:"))
                            })
                        });
                        if has_bm {
                            has_any_bookmark = true;
                        }
                        if has_bm || has_rb {
                            linked_locations.insert(key.clone());
                        }
                        if is_local_location_coll
                            && uris.is_some_and(|items| {
                                items.iter().any(|v| {
                                    v.as_str().is_some_and(|s| {
                                        s.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("file:"))
                                    })
                                })
                            })
                        {
                            local_file_locations.insert(key.clone());
                        }
                    }
                }
                gather(&d.root, g, 0);
            }
            if let Some(m) = meta.filter(|m| !m.is_empty()) {
                if let Ok(d) = tsaf::decode(&m) {
                    gather(&d.root, g, 0);
                }
            }
            if *is_identity {
                identity.insert(key.clone());
            }
            if *coll == cols.user_data {
                user_data_rows.push((key, b));
            }
        }
    }
    if has_any_bookmark {
        for key in &facts.media_items {
            if local_file_locations.contains(key) && !linked_locations.contains(key) {
                facts.unlinked_local_tracks.insert(key.clone());
            }
        }
    }
    let mut tracks: BTreeMap<String, Track> = BTreeMap::new();
    let mut orphans = 0usize;
    for (key, g) in gathered {
        let known = identity.contains(&key) || g.title.is_some() || !g.files.is_empty();
        if !known {
            orphans += 1;
            continue;
        }
        let mut t = Track {
            native_id: key.clone(),
            title: g.title,
            artist: g.artist,
            album: g.album,
            duration_ms: g.duration.map(|d| (d * 1000.0).round() as u64),
            ..Default::default()
        };
        // Prefer a file that exists on this computer, then any file location.
        let mut files: Vec<(String, String)> = g
            .files
            .iter()
            .filter_map(|u| normalize_location(u).map(|n| (u.clone(), n)))
            .collect();
        files.dedup_by(|a, b| a.1 == b.1);
        let chosen = files
            .iter()
            .find(|(_, n)| Path::new(n).exists())
            .or(files.first())
            .cloned();
        if let Some((raw, norm)) = chosen {
            if let Ok(m) = std::fs::metadata(&norm) {
                t.file_size = Some(m.len());
            }
            t.local_path = Some(norm);
            t.location_raw = Some(raw);
        } else if let Some(sv) = g.streams.first() {
            t.is_streaming = true;
            t.location_raw = Some(sv.clone());
        }
        tracks.insert(key, t);
    }
    if orphans > 0 {
        snap.warnings.push(format!(
            "{orphans} djay cue records belong to tracks djay keeps no title or file for; they are not synced"
        ));
    }
    let mut analyzed: BTreeSet<String> = BTreeSet::new();
    for c in &cols.analyzed {
        let keys: Vec<String> = conn
            .prepare("SELECT key FROM database2 WHERE collection = ?1")?
            .query_map([c], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        for k in keys {
            if let Some(t) = tracks.get_mut(&k) {
                t.analysis_ref = Some(format!("{c}/{k}"));
            }
            analyzed.insert(k);
        }
    }

    // Cues (only for tracks that exist)
    let mut cues: BTreeMap<String, Vec<Cue>> = tracks.keys().map(|k| (k.clone(), vec![])).collect();
    for (key, b) in user_data_rows {
        if !tracks.contains_key(&key) {
            continue;
        }
        facts.user_data_present.insert(key.clone());
        let Some(d) = decode(&cols.user_data, &key, &b) else {
            cues.remove(&key);
            continue;
        };
        match cues_of(&d) {
            Some(list) => {
                if tsaf::is_canonical(&b) {
                    facts.editable_user_data.insert(key.clone());
                }
                cues.insert(key, list);
            }
            None => {
                snap.warnings.push(format!(
                    "cue record {key} has an unknown shape; its cues are not synced"
                ));
                cues.remove(&key);
            }
        }
    }

    // Playlists
    let mut items: HashMap<String, (String, String, bool)> = HashMap::new(); // uuid -> (playlist, track, canonical)
    for (key, b) in rows(conn, &cols.playlist_items)? {
        let Some(d) = decode(&cols.playlist_items, &key, &b) else {
            continue;
        };
        if let Some(o) = d.root.as_object() {
            if let (Some(p), Some(t)) = (o.str("playlistUUID"), o.str("mediaItemUUID")) {
                items.insert(
                    key.clone(),
                    (p.to_string(), t.to_string(), tsaf::is_canonical(&b)),
                );
            }
        }
    }
    let mut raw: Vec<(String, Object, bool)> = Vec::new();
    for (key, b) in rows(conn, &cols.playlists)? {
        let Some(d) = decode(&cols.playlists, &key, &b) else {
            continue;
        };
        if let Value::Object(o) = d.root {
            let canonical = tsaf::is_canonical(&b);
            raw.push((key, o, canonical));
        }
    }
    let ids: BTreeSet<String> = raw.iter().map(|(k, _, _)| k.clone()).collect();
    let parents: BTreeSet<String> = raw
        .iter()
        .filter_map(|(_, o, _)| o.str("parentUUID").map(String::from))
        .collect();
    // A top-level container kept among the playlists is not a playlist.
    let container = match top_level(
        &raw.iter()
            .map(|(k, o, _)| {
                (
                    k.clone(),
                    o.str("parentUUID").map(String::from),
                    o.get("type").and_then(|v| v.as_int()),
                )
            })
            .collect::<Vec<_>>(),
    ) {
        TopLevel::Parent {
            uuid,
            in_collection: true,
        } => Some(uuid),
        _ => None,
    };
    for (i, (key, o, canonical)) in raw.iter().enumerate() {
        if container.as_ref() == Some(key) {
            continue;
        }
        let parent_raw = o.str("parentUUID").map(String::from);
        if let Some(p) = &parent_raw {
            facts.raw_parent.insert(key.clone(), p.clone());
        }
        let ty = o.get("type").and_then(|v| v.as_int());
        let mut reason = None;
        let has_smart_fields = o
            .fields
            .iter()
            .filter_map(|(k, _)| k.as_deref())
            .any(is_smart_field);
        if !canonical {
            reason = Some("record does not re-encode byte-exactly".into());
        }
        let has_children = parents.contains(key);
        let kind = if has_smart_fields {
            reason.get_or_insert_with(|| "smart playlist (read-only)".into());
            PlaylistKind::Smart
        } else {
            match ty {
                Some(1) => PlaylistKind::Static,
                _ if has_children => {
                    reason.get_or_insert_with(|| "folder representation not validated".into());
                    PlaylistKind::Folder
                }
                other => {
                    reason.get_or_insert_with(|| {
                        format!("playlist type {other:?} is not understood")
                    });
                    PlaylistKind::Other
                }
            }
        };
        let mut entries = Vec::new();
        if let Some(list) = o.get("itemUUIDs").and_then(|v| v.as_items()) {
            for it in list {
                let Some(u) = it.as_str() else { continue };
                match items.get(u) {
                    Some((p, t, ok)) if p == key => {
                        if !ok {
                            reason.get_or_insert_with(|| {
                                "an entry record does not re-encode byte-exactly".into()
                            });
                        }
                        entries.push(PlaylistEntry {
                            occurrence_id: u.to_string(),
                            track_native_id: t.clone(),
                        });
                    }
                    _ => {
                        reason.get_or_insert_with(|| {
                            "an entry refers to a missing item record".into()
                        });
                    }
                }
            }
        } else {
            // Fallback if a playlist record omits itemUUIDs: check view_mediaItemPlaylistView
            // order first, then any playlistItem rows linked by playlistUUID.
            let view_keys = crate::index::view_item_keys(conn, key);
            if !view_keys.is_empty() {
                for u in view_keys {
                    if let Some((p, t, ok)) = items.get(&u) {
                        if p == key {
                            if !ok {
                                reason.get_or_insert_with(|| {
                                    "an entry record does not re-encode byte-exactly".into()
                                });
                            }
                            entries.push(PlaylistEntry {
                                occurrence_id: u,
                                track_native_id: t.clone(),
                            });
                        }
                    }
                }
            } else {
                let mut linked: Vec<(&String, &String, bool)> = items
                    .iter()
                    .filter_map(|(u, (p, t, ok))| (p == key).then_some((u, t, *ok)))
                    .collect();
                linked.sort_by(|a, b| a.0.cmp(b.0));
                for (u, t, ok) in linked {
                    if !ok {
                        reason.get_or_insert_with(|| {
                            "an entry record does not re-encode byte-exactly".into()
                        });
                    }
                    entries.push(PlaylistEntry {
                        occurrence_id: u.clone(),
                        track_native_id: t.clone(),
                    });
                }
            }
        }
        snap.playlists.insert(
            key.clone(),
            Playlist {
                native_id: key.clone(),
                parent_native_id: parent_raw
                    .filter(|p| ids.contains(p) && container.as_ref() != Some(p)),
                kind,
                name: o.str("name").unwrap_or_default().to_string(),
                sort_index: i as i64,
                entries,
                read_only_reason: reason,
            },
        );
    }

    // YapDatabase bookkeeping
    if has_table(conn, "yap2")? {
        facts.extensions = conn
            .prepare("SELECT DISTINCT extension FROM yap2 WHERE extension != ''")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        facts.yap_snapshot = conn
            .query_row(
                "SELECT data FROM yap2 WHERE extension = '' AND key = 'snapshot'",
                [],
                |r| r.get::<_, rusqlite::types::Value>(0),
            )
            .ok()
            .and_then(|v| match v {
                rusqlite::types::Value::Integer(i) => Some(i),
                _ => None,
            });
    }
    if !facts.extensions.is_empty() {
        snap.warnings.push(format!(
            "YapDatabase extensions present ({}); only supported playlist indexes are maintained",
            facts.extensions.join(", ")
        ));
    }
    facts.records_undecodable = bad;
    facts.collections = cols;
    if bad > 0 {
        snap.availability = Availability::Partial;
        snap.warnings.push(format!(
            "{bad} records could not be decoded and were skipped (library treated as partial)"
        ));
    }
    snap.tracks = tracks;
    snap.cues = cues;
    snap.playlist_index = crate::index::inspect(conn, &snap, &facts);
    if let Some(index) = &snap.playlist_index {
        if let Some(reason) = &index.problem {
            snap.warnings.push(reason.clone());
        } else if !index.unlisted.is_empty()
            || !index.inconsistent.is_empty()
            || !index.incomplete_playlists.is_empty()
            || !index.repairable_media_items.is_empty()
            || !index.unlinked_local_tracks.is_empty()
        {
            snap.warnings.push(format!(
                "djay playlist browser: {} unlisted, {} needing media links, {} tracks needing repair, {} with inconsistent links",
                index.unlisted.len(),
                index.incomplete_playlists.len(),
                index.repairable_media_items.len() + index.unlinked_local_tracks.len(),
                index.inconsistent.len()
            ));
        }
    }
    snap.seal();
    Ok(DjayRead {
        snapshot: snap,
        facts,
    })
}

/// Read from a path: live library opened read-only.
pub fn read_path(db: &Path, source: SourceInfo) -> Result<DjayRead, DjayError> {
    let conn = twolibrary_platform::sqlite::open_read_only(db, None)?;
    read(&conn, source)
}

/// Where top-level playlists hang in a djay library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TopLevel {
    /// They share this `parentUUID`: a container record that is not a
    /// playlist (stored elsewhere, or `in_collection` among the playlists).
    Parent { uuid: String, in_collection: bool },
    /// They have no `parentUUID` at all.
    NoParent,
    /// Cannot be told from this library, with the reason.
    Unknown(String),
}

/// Work out the top level from the playlist records: (uuid, parentUUID,
/// type). Rules, in order:
/// 1. parents that are not playlist records: the one shared by most
///    records (a clear winner) is the container;
/// 2. otherwise a single record with no parent that is not an ordinary
///    playlist (type 1) is a container kept among the playlists;
/// 3. otherwise top-level playlists simply have no parent.
pub fn top_level(records: &[(String, Option<String>, Option<i64>)]) -> TopLevel {
    if records.is_empty() {
        return TopLevel::Unknown(
            "djay has no playlists yet, so TwoLibrary cannot tell where top-level playlists belong. Create any playlist in djay, then sync again.".into(),
        );
    }
    if records
        .iter()
        .any(|(id, parent, ty)| id == crate::index::ROOT && parent.is_none() && *ty != Some(1))
    {
        return TopLevel::Parent {
            uuid: crate::index::ROOT.into(),
            in_collection: true,
        };
    }
    let ids: BTreeSet<&str> = records.iter().map(|r| r.0.as_str()).collect();
    let mut outside: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, p, _) in records {
        if let Some(p) = p.as_deref().filter(|p| !ids.contains(p)) {
            *outside.entry(p).or_default() += 1;
        }
    }
    if !outside.is_empty() {
        let mut counts: Vec<(&str, usize)> = outside.into_iter().collect();
        counts.sort_by_key(|c| std::cmp::Reverse(c.1));
        if counts.len() == 1 || counts[0].1 > counts[1].1 {
            return TopLevel::Parent {
                uuid: counts[0].0.to_string(),
                in_collection: false,
            };
        }
        return TopLevel::Unknown(format!(
            "djay's playlists hang under {} different containers, so TwoLibrary cannot tell which is the top level. Copy diagnostics from the Sync page and send them in.",
            counts.len()
        ));
    }
    let parentless: Vec<&(String, Option<String>, Option<i64>)> =
        records.iter().filter(|r| r.1.is_none()).collect();
    if parentless.len() == 1 && parentless[0].2 != Some(1) {
        return TopLevel::Parent {
            uuid: parentless[0].0.clone(),
            in_collection: true,
        };
    }
    if !parentless.is_empty() {
        return TopLevel::NoParent;
    }
    TopLevel::Unknown(
        "every djay playlist is inside another one, so TwoLibrary cannot tell where the top level is. Copy diagnostics from the Sync page and send them in.".into(),
    )
}

#[cfg(test)]
mod top_level_tests {
    use super::*;

    fn r(id: &str, p: Option<&str>, t: i64) -> (String, Option<String>, Option<i64>) {
        (id.into(), p.map(String::from), Some(t))
    }

    #[test]
    fn container_outside_the_playlists() {
        let recs = [
            r("a", Some("ROOT"), 1),
            r("b", Some("ROOT"), 1),
            r("c", Some("a"), 1),
        ];
        assert_eq!(
            top_level(&recs),
            TopLevel::Parent {
                uuid: "ROOT".into(),
                in_collection: false
            }
        );
    }

    #[test]
    fn container_among_the_playlists() {
        // The library's only "playlist" is the container itself.
        assert_eq!(
            top_level(&[r("root", None, 0)]),
            TopLevel::Parent {
                uuid: "root".into(),
                in_collection: true
            }
        );
        let recs = [r("root", None, 0), r("a", Some("root"), 1)];
        assert_eq!(
            top_level(&recs),
            TopLevel::Parent {
                uuid: "root".into(),
                in_collection: true
            }
        );
    }

    #[test]
    fn top_level_without_parent() {
        assert_eq!(top_level(&[r("a", None, 1)]), TopLevel::NoParent);
        assert_eq!(
            top_level(&[r("a", None, 1), r("b", None, 3)]),
            TopLevel::NoParent
        );
    }

    #[test]
    fn most_common_outside_parent_wins() {
        let recs = [
            r("a", Some("R"), 1),
            r("b", Some("R"), 1),
            r("c", Some("X"), 1),
        ];
        assert_eq!(
            top_level(&recs),
            TopLevel::Parent {
                uuid: "R".into(),
                in_collection: false
            }
        );
        let tie = [r("a", Some("R"), 1), r("c", Some("X"), 1)];
        assert!(matches!(top_level(&tie), TopLevel::Unknown(_)));
    }

    #[test]
    fn empty_library() {
        assert!(matches!(top_level(&[]), TopLevel::Unknown(_)));
    }
}

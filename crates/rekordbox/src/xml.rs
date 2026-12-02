//! Derived `rekordbox.xml` (DJ_PLAYLISTS) export and a strict reader used to
//! verify it.
//!
//! The XML is an interchange file generated from a snapshot. It is never the
//! source of truth, it is written only to a path the user chose, atomically,
//! and TwoLibrary never imports it into rekordbox.

use quick_xml::events::Event;
use quick_xml::Reader;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use twolibrary_core::model::{LibrarySnapshot, PlaylistKind};
use twolibrary_core::paths::to_file_url;

#[derive(Debug, Clone, Default)]
pub struct XmlOptions {
    /// Export smart playlists as static snapshots of their current entries.
    pub smart_as_static: bool,
    pub product_version: String,
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            '\t' | '\n' | '\r' => {
                let _ = write!(o, "&#{};", c as u32);
            }
            c if (c as u32) < 0x20 || c == '\u{FFFE}' || c == '\u{FFFF}' => {}
            c => o.push(c),
        }
    }
    o
}

/// Stable numeric TrackIDs: native ids that are integers keep their value;
/// anything else gets a deterministic id above the native range.
pub fn track_ids(snap: &LibrarySnapshot) -> BTreeMap<String, u64> {
    let mut out = BTreeMap::new();
    let mut used = std::collections::BTreeSet::new();
    let mut pending = Vec::new();
    for t in snap.live_tracks() {
        match t.native_id.parse::<u64>() {
            Ok(n) if used.insert(n) => {
                out.insert(t.native_id.clone(), n);
            }
            _ => pending.push(t.native_id.clone()),
        }
    }
    for id in pending {
        let h = twolibrary_core::digest::sha256_hex(id.as_bytes());
        let mut n = u64::from_str_radix(&h[..12], 16).unwrap() % 4_000_000_000 + 100_000_000_000;
        while !used.insert(n) {
            n += 1;
        }
        out.insert(id, n);
    }
    out
}

pub fn write_xml(snap: &LibrarySnapshot, opts: &XmlOptions) -> String {
    let ids = track_ids(snap);
    let mut x = String::new();
    x.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<DJ_PLAYLISTS Version=\"1.0.0\">\n");
    let _ = writeln!(
        x,
        "  <PRODUCT Name=\"TwoLibrary\" Version=\"{}\" Company=\"TwoLibrary\"/>",
        esc(&opts.product_version)
    );
    let tracks: Vec<_> = snap
        .live_tracks()
        .filter(|t| t.local_path.is_some())
        .collect();
    let _ = writeln!(x, "  <COLLECTION Entries=\"{}\">", tracks.len());
    for t in &tracks {
        let id = ids[&t.native_id];
        let _ = write!(
            x,
            "    <TRACK TrackID=\"{id}\" Name=\"{}\" Artist=\"{}\" Album=\"{}\" TotalTime=\"{}\" Location=\"{}\"",
            esc(t.title.as_deref().unwrap_or("")),
            esc(t.artist.as_deref().unwrap_or("")),
            esc(t.album.as_deref().unwrap_or("")),
            t.duration_ms.map(|d| d / 1000).unwrap_or(0),
            esc(&to_file_url(t.local_path.as_ref().unwrap()))
        );
        let cues = snap
            .cues
            .get(&t.native_id)
            .map(|v| v.as_slice())
            .unwrap_or(&[]);
        if cues.is_empty() {
            x.push_str("/>\n");
            continue;
        }
        x.push_str(">\n");
        let mut sorted = cues.to_vec();
        sorted.sort_by_key(|c| (c.kind.is_hot(), c.slot, c.start_us));
        for c in sorted {
            let ty = if c.kind.is_loop() { 4 } else { 0 };
            let num: i64 = match (c.kind.is_hot(), c.slot) {
                (true, Some(s)) => s as i64,
                _ => -1,
            };
            let _ = write!(
                x,
                "      <POSITION_MARK Name=\"{}\" Type=\"{ty}\" Start=\"{:.3}\"",
                esc(c.label.as_deref().unwrap_or("")),
                c.start_us as f64 / 1e6
            );
            if let (true, Some(e)) = (c.kind.is_loop(), c.end_us) {
                let _ = write!(x, " End=\"{:.3}\"", e as f64 / 1e6);
            }
            let _ = write!(x, " Num=\"{num}\"");
            if let Some(rgb) = c.color.as_ref().and_then(|c| c.rgb) {
                let _ = write!(
                    x,
                    " Red=\"{}\" Green=\"{}\" Blue=\"{}\"",
                    rgb[0], rgb[1], rgb[2]
                );
            }
            x.push_str("/>\n");
        }
        x.push_str("    </TRACK>\n");
    }
    x.push_str("  </COLLECTION>\n  <PLAYLISTS>\n");
    // Children by parent, ordered by native sort index then name.
    let mut children: BTreeMap<Option<String>, Vec<&twolibrary_core::model::Playlist>> =
        BTreeMap::new();
    for p in snap.playlists.values() {
        let include = match p.kind {
            PlaylistKind::Folder | PlaylistKind::Static => true,
            PlaylistKind::Smart => opts.smart_as_static,
            PlaylistKind::Other => false,
        };
        if include {
            children
                .entry(p.parent_native_id.clone())
                .or_default()
                .push(p);
        }
    }
    for v in children.values_mut() {
        v.sort_by(|a, b| a.sort_index.cmp(&b.sort_index).then(a.name.cmp(&b.name)));
    }
    fn node(
        x: &mut String,
        children: &BTreeMap<Option<String>, Vec<&twolibrary_core::model::Playlist>>,
        ids: &BTreeMap<String, u64>,
        parent: Option<String>,
        depth: usize,
    ) {
        let pad = "  ".repeat(depth + 2);
        for p in children.get(&parent).map(|v| v.as_slice()).unwrap_or(&[]) {
            if p.kind == PlaylistKind::Folder {
                let n = children
                    .get(&Some(p.native_id.clone()))
                    .map(|v| v.len())
                    .unwrap_or(0);
                let _ = writeln!(
                    x,
                    "{pad}<NODE Type=\"0\" Name=\"{}\" Count=\"{n}\">",
                    esc(&p.name)
                );
                node(x, children, ids, Some(p.native_id.clone()), depth + 1);
                let _ = writeln!(x, "{pad}</NODE>");
            } else {
                let keys: Vec<u64> = p
                    .entries
                    .iter()
                    .filter_map(|e| ids.get(&e.track_native_id).copied())
                    .collect();
                let _ = writeln!(
                    x,
                    "{pad}<NODE Type=\"1\" Name=\"{}\" KeyType=\"0\" Entries=\"{}\">",
                    esc(&p.name),
                    keys.len()
                );
                for k in keys {
                    let _ = writeln!(x, "{pad}  <TRACK Key=\"{k}\"/>");
                }
                let _ = writeln!(x, "{pad}</NODE>");
            }
        }
    }
    let top = children.get(&None).map(|v| v.len()).unwrap_or(0);
    let _ = writeln!(x, "    <NODE Type=\"0\" Name=\"ROOT\" Count=\"{top}\">");
    node(&mut x, &children, &ids, None, 1);
    x.push_str("    </NODE>\n  </PLAYLISTS>\n</DJ_PLAYLISTS>\n");
    x
}

#[derive(Debug, Clone, PartialEq)]
pub struct XmlMark {
    pub name: String,
    pub ty: i64,
    pub start: f64,
    pub end: Option<f64>,
    pub num: i64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct XmlTrack {
    pub id: u64,
    pub name: String,
    pub artist: String,
    pub location: String,
    pub marks: Vec<XmlMark>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct XmlNode {
    pub name: String,
    pub is_folder: bool,
    pub children: Vec<XmlNode>,
    pub keys: Vec<u64>,
}

#[derive(Debug, Default)]
pub struct XmlLibrary {
    pub tracks: BTreeMap<u64, XmlTrack>,
    pub root: Option<XmlNode>,
}

#[derive(Debug, thiserror::Error)]
pub enum XmlError {
    #[error("XML: {0}")]
    Parse(String),
    #[error("XML structure: {0}")]
    Structure(String),
}

pub fn read_xml(text: &str) -> Result<XmlLibrary, XmlError> {
    let mut r = Reader::from_str(text);
    r.config_mut().trim_text(true);
    let mut lib = XmlLibrary::default();
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut cur_track: Option<XmlTrack> = None;
    let mut in_collection = false;
    loop {
        let ev = r.read_event().map_err(|e| XmlError::Parse(e.to_string()))?;
        let (e, empty) = match &ev {
            Event::Start(e) => (e.clone(), false),
            Event::Empty(e) => (e.clone(), true),
            Event::End(e) => {
                match e.name().as_ref() {
                    "COLLECTION" => in_collection = false,
                    "TRACK" if in_collection => {
                        if let Some(t) = cur_track.take() {
                            lib.tracks.insert(t.id, t);
                        }
                    }
                    "NODE" => {
                        let n = stack
                            .pop()
                            .ok_or_else(|| XmlError::Structure("unbalanced NODE".into()))?;
                        match stack.last_mut() {
                            Some(p) => p.children.push(n),
                            None => lib.root = Some(n),
                        }
                    }
                    _ => {}
                }
                continue;
            }
            Event::Eof => break,
            _ => continue,
        };
        let mut attrs: BTreeMap<String, String> = BTreeMap::new();
        for a in e.attributes() {
            let a = a.map_err(|e| XmlError::Parse(e.to_string()))?;
            let v = a
                .normalized_value(quick_xml::XmlVersion::Explicit1_0)
                .map_err(|e| XmlError::Parse(e.to_string()))?
                .into_owned();
            attrs.insert(a.key.as_ref().to_string(), v);
        }
        let num = |k: &str| attrs.get(k).and_then(|v| v.parse::<f64>().ok());
        match e.name().as_ref() {
            "COLLECTION" => in_collection = !empty,
            "TRACK" if in_collection => {
                let t = XmlTrack {
                    id: num("TrackID")
                        .ok_or_else(|| XmlError::Structure("TRACK without TrackID".into()))?
                        as u64,
                    name: attrs.get("Name").cloned().unwrap_or_default(),
                    artist: attrs.get("Artist").cloned().unwrap_or_default(),
                    location: attrs.get("Location").cloned().unwrap_or_default(),
                    marks: vec![],
                };
                if empty {
                    lib.tracks.insert(t.id, t);
                } else {
                    cur_track = Some(t);
                }
            }
            "POSITION_MARK" => {
                let t = cur_track
                    .as_mut()
                    .ok_or_else(|| XmlError::Structure("POSITION_MARK outside TRACK".into()))?;
                t.marks.push(XmlMark {
                    name: attrs.get("Name").cloned().unwrap_or_default(),
                    ty: num("Type").unwrap_or(0.0) as i64,
                    start: num("Start").unwrap_or(0.0),
                    end: num("End"),
                    num: num("Num").unwrap_or(-1.0) as i64,
                });
            }
            "TRACK" => {
                let k = num("Key")
                    .ok_or_else(|| XmlError::Structure("playlist TRACK without Key".into()))?
                    as u64;
                stack
                    .last_mut()
                    .ok_or_else(|| XmlError::Structure("TRACK outside NODE".into()))?
                    .keys
                    .push(k);
            }
            "NODE" => {
                let n = XmlNode {
                    name: attrs.get("Name").cloned().unwrap_or_default(),
                    is_folder: attrs.get("Type").map(|v| v == "0").unwrap_or(true),
                    children: vec![],
                    keys: vec![],
                };
                if empty {
                    match stack.last_mut() {
                        Some(p) => p.children.push(n),
                        None => lib.root = Some(n),
                    }
                } else {
                    stack.push(n);
                }
            }
            _ => {}
        }
    }
    // Every playlist key must resolve.
    fn check(n: &XmlNode, t: &BTreeMap<u64, XmlTrack>) -> Result<(), XmlError> {
        for k in &n.keys {
            if !t.contains_key(k) {
                return Err(XmlError::Structure(format!(
                    "playlist {:?} refers to missing TrackID {k}",
                    n.name
                )));
            }
        }
        n.children.iter().try_for_each(|c| check(c, t))
    }
    if let Some(r) = &lib.root {
        check(r, &lib.tracks)?;
    }
    Ok(lib)
}

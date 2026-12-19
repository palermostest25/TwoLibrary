//! A plain-text report of how the user's libraries are laid out, for fixing
//! format differences in app versions TwoLibrary has not seen. It lists table
//! and record structure (names, counts, field names) and a few sample file
//! locations; it contains no cue data and no passphrases.

use crate::sync::{scan, Session};
use rusqlite::Connection;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use twolibrary_djay::tsaf::{self, Value};
use twolibrary_platform::sqlite::open_read_only;

fn value_kind(v: &Value) -> String {
    match v {
        Value::Str(_) => "string".into(),
        Value::Int { .. } | Value::Marker(_) => "int".into(),
        Value::Bool(_) => "bool".into(),
        Value::F32(_) => "f32".into(),
        Value::F64(_) => "f64".into(),
        Value::Date(_) => "date".into(),
        Value::Data(d) => format!("data[{}]", d.len()),
        Value::Url(u) => format!("url({})", u.split(':').next().unwrap_or("")),
        Value::Array { items, .. } => match items.first() {
            Some(Value::Object(o)) => format!("array<{}>[{}]", o.class, items.len()),
            Some(x) => format!("array<{}>[{}]", value_kind(x), items.len()),
            None => "array[0]".into(),
        },
        Value::Object(o) => format!("object<{}>", o.class),
    }
}

fn describe_object(v: &Value, depth: usize, out: &mut String) {
    let Value::Object(o) = v else {
        let _ = writeln!(out, "{}{}", "  ".repeat(depth), value_kind(v));
        return;
    };
    let _ = writeln!(out, "{}{}", "  ".repeat(depth), o.class);
    for (k, f) in &o.fields {
        let _ = writeln!(
            out,
            "{}  .{} : {}",
            "  ".repeat(depth),
            k.as_deref().unwrap_or("_"),
            value_kind(f)
        );
        if depth < 2 {
            match f {
                Value::Object(_) => describe_object(f, depth + 2, out),
                Value::Array { items, .. } => {
                    if let Some(first @ Value::Object(_)) = items.first() {
                        describe_object(first, depth + 2, out);
                    }
                }
                _ => {}
            }
        }
    }
}

fn djay_inventory(conn: &Connection, out: &mut String) -> rusqlite::Result<()> {
    let tables: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let _ = writeln!(out, "tables: {}", tables.join(", "));
    if !tables.iter().any(|t| t == "database2") {
        let _ = writeln!(out, "(no database2 table — not a YapDatabase store)");
        return Ok(());
    }
    let counts: Vec<(String, i64)> = conn
        .prepare(
            "SELECT collection, count(*) FROM database2 GROUP BY collection ORDER BY collection",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let _ = writeln!(out, "\ncollections:");
    for (c, n) in &counts {
        let _ = writeln!(out, "  {c}: {n}");
    }
    for (c, _) in &counts {
        let blobs: Vec<Vec<u8>> = conn
            .prepare("SELECT data FROM database2 WHERE collection = ?1 LIMIT 3")?
            .query_map([c], |r| {
                r.get::<_, Option<Vec<u8>>>(0)
                    .map(|v| v.unwrap_or_default())
            })?
            .collect::<Result<_, _>>()?;
        let mut shapes: BTreeMap<String, usize> = BTreeMap::new();
        let mut errors = Vec::new();
        for b in &blobs {
            match tsaf::decode(b) {
                Ok(d) => {
                    let mut s = String::new();
                    describe_object(&d.root, 2, &mut s);
                    *shapes.entry(s).or_default() += 1;
                }
                Err(e) => {
                    let magic: String = b
                        .iter()
                        .take(4)
                        .map(|c| {
                            if c.is_ascii_graphic() {
                                *c as char
                            } else {
                                '.'
                            }
                        })
                        .collect();
                    errors.push(format!("{e} (starts with {magic:?}, {} bytes)", b.len()));
                }
            }
        }
        let _ = writeln!(out, "\n[{c}]");
        for (s, n) in shapes {
            let _ = write!(out, "  ({n} sample{})\n{s}", if n == 1 { "" } else { "s" });
        }
        for e in errors {
            let _ = writeln!(out, "  decode error: {e}");
        }
    }
    if tables.iter().any(|t| t == "yap2") {
        let ext: Vec<String> = conn
            .prepare("SELECT DISTINCT extension FROM yap2 WHERE extension != ''")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let _ = writeln!(out, "\nYapDatabase extensions: {}", ext.join(", "));
    }
    djay_playlist_layout(conn, out)?;
    Ok(())
}

/// How djay's playlists hang together (no names): where the top level is,
/// which kinds of records exist and what their parents are.
fn djay_playlist_layout(conn: &Connection, out: &mut String) -> rusqlite::Result<()> {
    use twolibrary_djay::library::{detect_collections, top_level, TopLevel};
    let cols = detect_collections(conn)?;
    let rows: Vec<(String, Vec<u8>)> = conn
        .prepare("SELECT key, data FROM database2 WHERE collection = ?1")?
        .query_map([&cols.playlists], |r| {
            Ok((
                r.get(0)?,
                r.get::<_, Option<Vec<u8>>>(1)?.unwrap_or_default(),
            ))
        })?
        .collect::<Result<_, _>>()?;
    let mut records = Vec::new();
    let mut classes: BTreeMap<String, usize> = BTreeMap::new();
    for (k, b) in &rows {
        if let Ok(d) = tsaf::decode(b) {
            if let Some(o) = d.root.as_object() {
                *classes.entry(o.class.clone()).or_default() += 1;
                records.push((
                    k.clone(),
                    o.str("parentUUID").map(String::from),
                    o.get("type").and_then(|v| v.as_int()),
                ));
            }
        }
    }
    let ids: std::collections::BTreeSet<&str> = records.iter().map(|r| r.0.as_str()).collect();
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    let mut outside: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, p, t) in &records {
        let parent = match p.as_deref() {
            None => "no parent".to_string(),
            Some(p) if ids.contains(p) => "parent is a playlist record".to_string(),
            Some(p) => {
                *outside.entry(p).or_default() += 1;
                "parent outside the playlists".to_string()
            }
        };
        *kinds.entry(format!("type {t:?}, {parent}")).or_default() += 1;
    }
    let _ = writeln!(
        out,
        "\nplaylist layout ({}: {} records):",
        cols.playlists,
        records.len()
    );
    for (c, n) in &classes {
        let _ = writeln!(out, "  class {c}: {n}");
    }
    for (k, n) in &kinds {
        let _ = writeln!(out, "  {k}: {n}");
    }
    let counts: Vec<usize> = outside.values().copied().collect();
    let _ = writeln!(
        out,
        "  distinct outside parents: {} (records each: {:?})",
        outside.len(),
        counts
    );
    let top = match top_level(&records) {
        TopLevel::Parent { in_collection, .. } => format!(
            "a shared container {}",
            if in_collection {
                "kept among the playlists"
            } else {
                "outside the playlists"
            }
        ),
        TopLevel::NoParent => "no parent field".into(),
        TopLevel::Unknown(why) => format!("unknown — {why}"),
    };
    let _ = writeln!(out, "  top level: {top}");
    let _ = write!(
        out,
        "{}",
        twolibrary_djay::index::diagnostics_summary(conn, &cols)
    );
    Ok(())
}

fn rekordbox_inventory(conn: &Connection, out: &mut String) -> rusqlite::Result<()> {
    for t in [
        "djmdContent",
        "djmdCue",
        "djmdPlaylist",
        "djmdSongPlaylist",
        "contentCue",
        "agentRegistry",
    ] {
        match conn.query_row(&format!("SELECT count(*) FROM \"{t}\""), [], |r| {
            r.get::<_, i64>(0)
        }) {
            Ok(n) => {
                let _ = writeln!(out, "  {t}: {n} rows");
            }
            Err(e) => {
                let _ = writeln!(out, "  {t}: {e}");
            }
        }
    }
    let kinds: Vec<(i64, i64)> = conn
        .prepare("SELECT Kind, count(*) FROM djmdCue GROUP BY Kind ORDER BY Kind")?
        .query_map([], |r| {
            Ok((r.get::<_, Option<i64>>(0)?.unwrap_or(-1), r.get(1)?))
        })?
        .collect::<Result<_, _>>()?;
    let _ = writeln!(out, "  cue kinds: {kinds:?}");
    let paths: Vec<String> = conn
        .prepare("SELECT FolderPath FROM djmdContent WHERE COALESCE(rb_local_deleted,0)=0 LIMIT 3")?
        .query_map([], |r| {
            r.get::<_, Option<String>>(0).map(|v| v.unwrap_or_default())
        })?
        .collect::<Result<_, _>>()?;
    let _ = writeln!(out, "  sample FolderPath: {paths:?}");
    Ok(())
}

pub fn report(sess: &mut Session) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "TwoLibrary {} diagnostics — {}",
        env!("CARGO_PKG_VERSION"),
        twolibrary_platform::platform_id()
    );
    for i in twolibrary_platform::apps::find_rekordbox() {
        let _ = writeln!(
            out,
            "rekordbox install: {} version {:?} build {:?}",
            i.path.display(),
            i.version,
            i.build
        );
    }
    for i in twolibrary_platform::apps::find_djay() {
        let _ = writeln!(
            out,
            "djay install: {} version {:?} build {:?}",
            i.path.display(),
            i.version,
            i.build
        );
    }

    let _ = writeln!(
        out,
        "\n=== rekordbox library: {:?}",
        sess.config.rekordbox_db
    );
    if let Some(db) = sess.config.rekordbox_db.clone() {
        match sess
            .rb_key(&db)
            .map_err(|e| e.to_string())
            .and_then(|k| open_read_only(&db, k.as_ref()).map_err(|e| e.to_string()))
        {
            Ok(c) => {
                if let Err(e) = rekordbox_inventory(&c, &mut out) {
                    let _ = writeln!(out, "  error: {e}");
                }
            }
            Err(e) => {
                let _ = writeln!(out, "  cannot open: {e}");
            }
        }
    }

    let _ = writeln!(out, "\n=== djay library: {:?}", sess.config.djay_db);
    if let Some(db) = sess.config.djay_db.clone() {
        if let Some(dir) = db.parent() {
            if let Ok(rd) = std::fs::read_dir(dir) {
                let names: Vec<String> = rd
                    .flatten()
                    .map(|e| e.file_name().to_string_lossy().to_string())
                    .collect();
                let _ = writeln!(out, "files next to it: {}", names.join(", "));
            }
        }
        match open_read_only(&db, None) {
            Ok(c) => {
                if let Err(e) = djay_inventory(&c, &mut out) {
                    let _ = writeln!(out, "  error: {e}");
                }
                match twolibrary_djay::library::detect_collections(&c) {
                    Ok(cols) => {
                        let _ = writeln!(out, "\nrecognised collections: {cols:#?}");
                    }
                    Err(e) => {
                        let _ = writeln!(out, "collection detection failed: {e}");
                    }
                }
            }
            Err(e) => {
                let _ = writeln!(out, "  cannot open: {e}");
            }
        }
    }

    let _ = writeln!(out, "\n=== comparison");
    match scan(sess) {
        Ok(s) => {
            let r = &s.report;
            for (name, x) in [("rekordbox", &r.rekordbox), ("djay", &r.djay)] {
                let _ = writeln!(
                    out,
                    "{name}: {} tracks, {} cues, {} playlists, {:?}",
                    x.tracks, x.cues, x.playlists, x.availability
                );
                let _ = writeln!(
                    out,
                    "  playlist records: {}, unlisted: {}, incomplete: {}, missing mediaItems: {}, inconsistent: {}, index issue: {:?}",
                    x.playlist_records, x.unlisted, x.incomplete_playlists, x.missing_media_items, x.inconsistent, x.index_problem
                );
                for w in x.warnings.iter().take(10) {
                    let _ = writeln!(out, "  warning: {w}");
                }
            }
            let _ = writeln!(
                out,
                "matched {} {:?}, ambiguous {}, suggestions {}, unmatched rekordbox {}, unmatched djay {}, playlists paired {}",
                r.matched, r.matched_by, r.ambiguous, r.suggestions, r.unmatched_rekordbox, r.unmatched_djay, r.playlists_paired
            );
            for x in &r.sample_unmatched_rekordbox {
                let _ = writeln!(out, "  rekordbox only: {x}");
            }
            for x in &r.sample_unmatched_djay {
                let _ = writeln!(out, "  djay only: {x}");
            }
            let dj_paths: Vec<String> = s
                .djay
                .tracks
                .values()
                .filter_map(|t| t.location_raw.clone())
                .take(3)
                .collect();
            let _ = writeln!(out, "  sample djay locations: {dj_paths:?}");
        }
        Err(e) => {
            let _ = writeln!(out, "scan failed: {e}");
        }
    }
    out
}

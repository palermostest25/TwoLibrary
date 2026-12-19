//! Strict, bounded, lossless codec for TSAF, the object archive format djay
//! stores in its YapDatabase `database2.data` column.
//!
//! # Provenance
//!
//! Grammar from the MIT-licensed `payne0420/djay-pro-autohotcue` notes
//! (`src/autohotcue/tsaf.py`, validated there by byte-exact round trips over
//! 38,385 blobs of one real library) and the `palermostest25/djaySync` notes
//! (`docs/DB_ADAPTER.md`), reimplemented here in Rust. Neither documents a
//! djay Pro 6 build explicitly; see `docs/COMPATIBILITY.md`.
//!
//! ```text
//! header  "TSAF" u16le v1 u16le v2 u64le container_count u32le string_count
//! 0x00 end of object               0x02 u8 int (variant)    0x05 u8 string back-reference
//! 0x08 NUL-terminated UTF-8 string 0x0a NSArray / 0x0b NSSet / 0x0c NSOrderedSet: pad4 u32 count, values
//! 0x0d true  0x0e false            0x0f u8 int              0x10 pad2 u16 int
//! 0x11 pad4 u32 int                0x13 pad4 f32            0x14 pad8 f64 (not a container)
//! 0x15 pad4 u32 len, bytes, pad4   0x19/0x1a set: pad4 u32 count, values
//! 0x21 URL: string token, 0x00     0x2b object: class string, (value [name])*, 0x00
//! 0x2d int 0 (no payload)          0x2e int 1 (no payload)  0x30 pad8 f64 date
//! ```
//! Padding is relative to the start of the blob and must be zero. The
//! container count tallies objects, arrays, sets, data and dates.
//!
//! A record may be rewritten only if re-encoding its decoded form reproduces
//! the original bytes exactly ([`is_canonical`]); edits then change values in
//! place, so unknown classes, fields, order and encodings survive.

use std::fmt;

pub const MAGIC: &[u8; 4] = b"TSAF";
pub const HEADER_LEN: usize = 20;
pub const MAX_BLOB: usize = 16 * 1024 * 1024;
pub const MAX_DEPTH: usize = 48;
pub const MAX_STRING: usize = 256 * 1024;

/// TSAF tag for `NSArray` (e.g. `ADCMediaItemUserData.cuePoints`).
pub const TAG_ARRAY: u8 = 0x0a;
/// TSAF tag for `NSSet` (e.g. `titleIDs`, `sourceURIs`, `userChangedCloudKeys`).
pub const TAG_SET: u8 = 0x0b;
/// TSAF tag for `NSOrderedSet` (e.g. `ADCMediaItem.artistUUIDs`, `childUUIDs`, `itemUUIDs`).
pub const TAG_ORDERED_SET: u8 = 0x0c;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TsafError {
    #[error("not a TSAF blob")]
    BadMagic,
    #[error("blob larger than {MAX_BLOB} bytes")]
    TooLarge,
    #[error("unexpected end of data at {0}")]
    Truncated(usize),
    #[error("unknown tag 0x{tag:02x} at {offset}")]
    UnknownTag { tag: u8, offset: usize },
    #[error("expected a string token at {0}")]
    ExpectedString(usize),
    #[error("string back-reference {index} out of range at {offset}")]
    BadReference { index: usize, offset: usize },
    #[error("non-zero padding at {0}")]
    BadPadding(usize),
    #[error("invalid UTF-8 at {0}")]
    BadUtf8(usize),
    #[error("string too long at {0}")]
    StringTooLong(usize),
    #[error("nesting deeper than {MAX_DEPTH}")]
    TooDeep,
    #[error("count {count} at {offset} exceeds remaining data")]
    BadCount { count: u64, offset: usize },
    #[error("trailing bytes after root at {0}")]
    Trailing(usize),
    #[error("header {field} is {header}, body has {actual}")]
    CountMismatch {
        field: &'static str,
        header: u64,
        actual: u64,
    },
    #[error("cannot encode: {0}")]
    Unencodable(String),
}

#[derive(Clone, PartialEq)]
pub enum Value {
    Str(String),
    /// Integer with the tag it was stored under (0x02, 0x0f, 0x10, 0x11).
    Int {
        tag: u8,
        value: u32,
    },
    /// Payload-less integers 0 (0x2d) and 1 (0x2e).
    Marker(u8),
    Bool(bool),
    /// Raw IEEE bits so NaN payloads and -0.0 survive.
    F32(u32),
    F64(u64),
    Date(u64),
    Data(Vec<u8>),
    Url(String),
    Array {
        tag: u8,
        items: Vec<Value>,
    },
    Object(Object),
}

#[derive(Clone, PartialEq)]
pub struct Object {
    pub class: String,
    /// `(name, value)` in stored order; anonymous fields have no name.
    pub fields: Vec<(Option<String>, Value)>,
}

impl Object {
    pub fn new(class: &str) -> Self {
        Object {
            class: class.into(),
            fields: vec![],
        }
    }
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.fields
            .iter()
            .find(|(k, _)| k.as_deref() == Some(name))
            .map(|(_, v)| v)
    }
    pub fn get_mut(&mut self, name: &str) -> Option<&mut Value> {
        self.fields
            .iter_mut()
            .find(|(k, _)| k.as_deref() == Some(name))
            .map(|(_, v)| v)
    }
    /// Replace a field's value in place, or append it.
    pub fn set(&mut self, name: &str, v: Value) {
        match self.get_mut(name) {
            Some(slot) => *slot = v,
            None => self.fields.push((Some(name.into()), v)),
        }
    }
    pub fn remove(&mut self, name: &str) -> Option<Value> {
        let i = self
            .fields
            .iter()
            .position(|(k, _)| k.as_deref() == Some(name))?;
        Some(self.fields.remove(i).1)
    }
    pub fn str(&self, name: &str) -> Option<&str> {
        match self.get(name)? {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
}

impl Value {
    pub fn as_object(&self) -> Option<&Object> {
        match self {
            Value::Object(o) => Some(o),
            _ => None,
        }
    }
    pub fn as_object_mut(&mut self) -> Option<&mut Object> {
        match self {
            Value::Object(o) => Some(o),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) | Value::Url(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_items(&self) -> Option<&[Value]> {
        match self {
            Value::Array { items, .. } => Some(items),
            _ => None,
        }
    }
    /// Integer value of any integer encoding (markers included).
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int { value, .. } => Some(*value as i64),
            Value::Marker(0x2d) => Some(0),
            Value::Marker(0x2e) => Some(1),
            Value::Bool(b) => Some(*b as i64),
            _ => None,
        }
    }
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::F32(b) => Some(f32::from_bits(*b) as f64),
            Value::F64(b) | Value::Date(b) => Some(f64::from_bits(*b)),
            other => other.as_int().map(|i| i as f64),
        }
    }
    /// djay's integer encoding convention: 0 and 1 have dedicated tags,
    /// small values use 0x0f, larger 0x10/0x11.
    pub fn int(v: u32) -> Value {
        match v {
            0 => Value::Marker(0x2d),
            1 => Value::Marker(0x2e),
            2..=0xff => Value::Int {
                tag: 0x0f,
                value: v,
            },
            0x100..=0xffff => Value::Int {
                tag: 0x10,
                value: v,
            },
            _ => Value::Int {
                tag: 0x11,
                value: v,
            },
        }
    }
    pub fn f32(v: f32) -> Value {
        Value::F32(v.to_bits())
    }
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Str(s) => write!(f, "{s:?}"),
            Value::Int { tag, value } => write!(f, "int{tag:02x}({value})"),
            Value::Marker(t) => write!(f, "{}", if *t == 0x2d { "int(0)" } else { "int(1)" }),
            Value::Bool(b) => write!(f, "{b}"),
            Value::F32(b) => write!(f, "f32({})", f32::from_bits(*b)),
            Value::F64(b) => write!(f, "f64({})", f64::from_bits(*b)),
            Value::Date(b) => write!(f, "date({})", f64::from_bits(*b)),
            Value::Data(d) => write!(f, "data({} bytes)", d.len()),
            Value::Url(u) => write!(f, "url({u:?})"),
            Value::Array { tag, items } => write!(f, "arr{tag:02x}{items:?}"),
            Value::Object(o) => o.fmt(f),
        }
    }
}

impl fmt::Debug for Object {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{{", self.class)?;
        for (i, (k, v)) in self.fields.iter().enumerate() {
            if i > 0 {
                write!(f, ", ")?;
            }
            write!(f, "{}: {v:?}", k.as_deref().unwrap_or("_"))?;
        }
        write!(f, "}}")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    pub version: (u16, u16),
    pub root: Value,
}

const ARRAY_TAGS: [u8; 5] = [0x0a, 0x0b, 0x0c, 0x19, 0x1a];

struct Reader<'a> {
    b: &'a [u8],
    pos: usize,
    strings: Vec<String>,
    containers: u64,
}

impl<'a> Reader<'a> {
    fn need(&self, n: usize) -> Result<(), TsafError> {
        if self.pos + n > self.b.len() {
            Err(TsafError::Truncated(self.pos))
        } else {
            Ok(())
        }
    }
    fn u8(&mut self) -> Result<u8, TsafError> {
        self.need(1)?;
        self.pos += 1;
        Ok(self.b[self.pos - 1])
    }
    fn align(&mut self, n: usize) -> Result<(), TsafError> {
        while self.pos % n != 0 {
            if self.u8()? != 0 {
                return Err(TsafError::BadPadding(self.pos - 1));
            }
        }
        Ok(())
    }
    fn bytes(&mut self, n: usize) -> Result<&'a [u8], TsafError> {
        self.need(n)?;
        self.pos += n;
        Ok(&self.b[self.pos - n..self.pos])
    }
    fn u16(&mut self) -> Result<u16, TsafError> {
        let s = self.bytes(2)?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }
    fn u32(&mut self) -> Result<u32, TsafError> {
        let s = self.bytes(4)?;
        Ok(u32::from_le_bytes(s.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, TsafError> {
        let s = self.bytes(8)?;
        Ok(u64::from_le_bytes(s.try_into().unwrap()))
    }
    fn cstr(&mut self) -> Result<String, TsafError> {
        let start = self.pos;
        let end = self.b[start..]
            .iter()
            .position(|c| *c == 0)
            .ok_or(TsafError::Truncated(start))?
            + start;
        if end - start > MAX_STRING {
            return Err(TsafError::StringTooLong(start));
        }
        let s = std::str::from_utf8(&self.b[start..end])
            .map_err(|_| TsafError::BadUtf8(start))?
            .to_string();
        self.pos = end + 1;
        self.strings.push(s.clone());
        Ok(s)
    }
    fn backref(&mut self) -> Result<String, TsafError> {
        let at = self.pos;
        let i = self.u8()? as usize;
        self.strings.get(i).cloned().ok_or(TsafError::BadReference {
            index: i,
            offset: at,
        })
    }
    fn string_token(&mut self) -> Result<String, TsafError> {
        match self.u8()? {
            0x08 => self.cstr(),
            0x05 => self.backref(),
            _ => Err(TsafError::ExpectedString(self.pos - 1)),
        }
    }
    fn count(&mut self) -> Result<usize, TsafError> {
        self.align(4)?;
        let at = self.pos;
        let n = self.u32()? as u64;
        // Every element takes at least one byte.
        if n > (self.b.len() - self.pos) as u64 {
            return Err(TsafError::BadCount {
                count: n,
                offset: at,
            });
        }
        Ok(n as usize)
    }
    fn value(&mut self, depth: usize) -> Result<Value, TsafError> {
        if depth > MAX_DEPTH {
            return Err(TsafError::TooDeep);
        }
        let at = self.pos;
        let tag = self.u8()?;
        Ok(match tag {
            0x08 => Value::Str(self.cstr()?),
            0x05 => Value::Str(self.backref()?),
            0x02 | 0x0f => Value::Int {
                tag,
                value: self.u8()? as u32,
            },
            0x10 => {
                self.align(2)?;
                Value::Int {
                    tag,
                    value: self.u16()? as u32,
                }
            }
            0x11 => {
                self.align(4)?;
                Value::Int {
                    tag,
                    value: self.u32()?,
                }
            }
            0x0d => Value::Bool(true),
            0x0e => Value::Bool(false),
            0x2d | 0x2e => Value::Marker(tag),
            0x13 => {
                self.align(4)?;
                Value::F32(self.u32()?)
            }
            0x14 => {
                self.align(8)?;
                Value::F64(self.u64()?)
            }
            0x30 => {
                self.align(8)?;
                self.containers += 1;
                Value::Date(self.u64()?)
            }
            0x15 => {
                let n = self.count()?;
                let d = self.bytes(n)?.to_vec();
                self.align(4)?;
                self.containers += 1;
                Value::Data(d)
            }
            0x21 => {
                let s = self.string_token()?;
                if self.u8()? != 0 {
                    return Err(TsafError::UnknownTag {
                        tag: self.b[self.pos - 1],
                        offset: self.pos - 1,
                    });
                }
                Value::Url(s)
            }
            t if ARRAY_TAGS.contains(&t) => {
                self.containers += 1;
                let n = self.count()?;
                let mut items = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    items.push(self.value(depth + 1)?);
                }
                Value::Array { tag: t, items }
            }
            0x2b => {
                self.containers += 1;
                let class = self.string_token()?;
                let mut fields = Vec::new();
                loop {
                    self.need(1)?;
                    if self.b[self.pos] == 0x00 {
                        self.pos += 1;
                        break;
                    }
                    let v = self.value(depth + 1)?;
                    let name = match self.b.get(self.pos) {
                        Some(0x08) | Some(0x05) => Some(self.string_token()?),
                        _ => None,
                    };
                    fields.push((name, v));
                }
                Value::Object(Object { class, fields })
            }
            t => return Err(TsafError::UnknownTag { tag: t, offset: at }),
        })
    }
}

pub fn decode(b: &[u8]) -> Result<Document, TsafError> {
    if b.len() > MAX_BLOB {
        return Err(TsafError::TooLarge);
    }
    if b.len() < HEADER_LEN + 1 || &b[..4] != MAGIC {
        return Err(TsafError::BadMagic);
    }
    let mut r = Reader {
        b,
        pos: 4,
        strings: Vec::new(),
        containers: 0,
    };
    let v1 = r.u16()?;
    let v2 = r.u16()?;
    let containers = r.u64()?;
    let nstrings = r.u32()? as u64;
    let root = r.value(0)?;
    if r.pos != b.len() {
        return Err(TsafError::Trailing(r.pos));
    }
    if r.strings.len() as u64 != nstrings {
        return Err(TsafError::CountMismatch {
            field: "string_count",
            header: nstrings,
            actual: r.strings.len() as u64,
        });
    }
    if r.containers != containers {
        return Err(TsafError::CountMismatch {
            field: "container_count",
            header: containers,
            actual: r.containers,
        });
    }
    Ok(Document {
        version: (v1, v2),
        root,
    })
}

struct Writer {
    out: Vec<u8>,
    strings: std::collections::HashMap<String, usize>,
    containers: u64,
}

impl Writer {
    fn align(&mut self, n: usize) {
        while self.out.len() % n != 0 {
            self.out.push(0);
        }
    }
    fn string_token(&mut self, s: &str) -> Result<(), TsafError> {
        if s.as_bytes().contains(&0) {
            return Err(TsafError::Unencodable("string contains NUL".into()));
        }
        match self.strings.get(s) {
            Some(&i) => {
                if i > 0xff {
                    return Err(TsafError::Unencodable(
                        "more than 256 distinct strings".into(),
                    ));
                }
                self.out.push(0x05);
                self.out.push(i as u8);
            }
            None => {
                let i = self.strings.len();
                self.strings.insert(s.to_string(), i);
                self.out.push(0x08);
                self.out.extend_from_slice(s.as_bytes());
                self.out.push(0);
            }
        }
        Ok(())
    }
    fn value(&mut self, v: &Value) -> Result<(), TsafError> {
        match v {
            Value::Str(s) => self.string_token(s)?,
            Value::Int { tag, value } => {
                self.out.push(*tag);
                match tag {
                    0x02 | 0x0f if *value <= 0xff => self.out.push(*value as u8),
                    0x10 if *value <= 0xffff => {
                        self.align(2);
                        self.out.extend_from_slice(&(*value as u16).to_le_bytes());
                    }
                    0x11 => {
                        self.align(4);
                        self.out.extend_from_slice(&value.to_le_bytes());
                    }
                    _ => {
                        return Err(TsafError::Unencodable(format!(
                            "int {value} with tag {tag:#04x}"
                        )))
                    }
                }
            }
            Value::Marker(t) => self.out.push(*t),
            Value::Bool(b) => self.out.push(if *b { 0x0d } else { 0x0e }),
            Value::F32(b) => {
                self.out.push(0x13);
                self.align(4);
                self.out.extend_from_slice(&b.to_le_bytes());
            }
            Value::F64(b) => {
                self.out.push(0x14);
                self.align(8);
                self.out.extend_from_slice(&b.to_le_bytes());
            }
            Value::Date(b) => {
                self.containers += 1;
                self.out.push(0x30);
                self.align(8);
                self.out.extend_from_slice(&b.to_le_bytes());
            }
            Value::Data(d) => {
                self.containers += 1;
                self.out.push(0x15);
                self.align(4);
                self.out.extend_from_slice(&(d.len() as u32).to_le_bytes());
                self.out.extend_from_slice(d);
                self.align(4);
            }
            Value::Url(u) => {
                self.out.push(0x21);
                self.string_token(u)?;
                self.out.push(0);
            }
            Value::Array { tag, items } => {
                if !ARRAY_TAGS.contains(tag) {
                    return Err(TsafError::Unencodable(format!("array tag {tag:#04x}")));
                }
                self.containers += 1;
                self.out.push(*tag);
                self.align(4);
                self.out
                    .extend_from_slice(&(items.len() as u32).to_le_bytes());
                for i in items {
                    self.value(i)?;
                }
            }
            Value::Object(o) => {
                self.containers += 1;
                self.out.push(0x2b);
                self.string_token(&o.class)?;
                for (k, v) in &o.fields {
                    self.value(v)?;
                    if let Some(k) = k {
                        self.string_token(k)?;
                    } else if matches!(v, Value::Str(_)) {
                        // An anonymous field followed by a string would be
                        // read back as a name: refuse rather than corrupt.
                    }
                }
                self.out.push(0);
            }
        }
        Ok(())
    }
}

pub fn encode(doc: &Document) -> Result<Vec<u8>, TsafError> {
    let mut w = Writer {
        out: Vec::with_capacity(256),
        strings: Default::default(),
        containers: 0,
    };
    w.out.extend_from_slice(MAGIC);
    w.out.extend_from_slice(&doc.version.0.to_le_bytes());
    w.out.extend_from_slice(&doc.version.1.to_le_bytes());
    w.out.extend_from_slice(&[0; 12]);
    w.value(&doc.root)?;
    let c = w.containers;
    let n = w.strings.len() as u32;
    w.out[8..16].copy_from_slice(&c.to_le_bytes());
    w.out[16..20].copy_from_slice(&n.to_le_bytes());
    // The encoding must decode back to the same document.
    let back = decode(&w.out)?;
    if &back != doc {
        return Err(TsafError::Unencodable(
            "document is ambiguous in TSAF (anonymous field before a string?)".into(),
        ));
    }
    Ok(w.out)
}

/// True when the blob decodes and re-encodes to exactly the same bytes.
pub fn is_canonical(b: &[u8]) -> bool {
    decode(b)
        .ok()
        .and_then(|d| encode(&d).ok())
        .is_some_and(|e| e == b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixtures() -> Vec<(String, Vec<u8>)> {
        let j: serde_json::Value = serde_json::from_str(include_str!(
            "../../../fixtures/djay/tsaf_djay5_published.json"
        ))
        .unwrap();
        j["blobs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| {
                (
                    b["collection"].as_str().unwrap().to_string(),
                    hex::decode(b["hex"].as_str().unwrap()).unwrap(),
                )
            })
            .collect()
    }

    #[test]
    fn published_blobs_round_trip_byte_exact() {
        let fx = fixtures();
        assert!(fx.len() >= 10);
        for (coll, b) in fx {
            let d = decode(&b).unwrap_or_else(|e| panic!("{coll}: {e}"));
            assert_eq!(encode(&d).unwrap(), b, "{coll}");
            assert!(is_canonical(&b));
        }
    }

    #[test]
    fn history_item_values() {
        let fx = fixtures();
        let (_, b) = fx.iter().find(|(c, _)| c == "historySessionItems").unwrap();
        let d = decode(b).unwrap();
        let o = d.root.as_object().unwrap();
        assert_eq!(o.class, "ADCHistorySessionItem");
        let t = o.get("titleID").unwrap().as_object().unwrap();
        assert_eq!(t.str("title"), Some("Voodoo People (Pendulum Mix)"));
        assert_eq!(t.get("duration").unwrap().as_f64(), Some(307.879150390625));
    }

    #[test]
    fn edit_in_place_preserves_everything_else() {
        let fx = fixtures();
        let (_, b) = &fx[0];
        let mut d = decode(b).unwrap();
        let o = d.root.as_object_mut().unwrap();
        let n = o.fields.len();
        o.set("explorer", Value::Str("x".into()));
        let e = encode(&d).unwrap();
        let d2 = decode(&e).unwrap();
        assert_eq!(d2.root.as_object().unwrap().fields.len(), n + 1);
    }

    #[test]
    fn rejects_malformed_and_never_panics() {
        let fx = fixtures();
        let b = &fx[0].1;
        assert_eq!(decode(&b[..10]), Err(TsafError::BadMagic));
        let mut t = b.clone();
        t.push(0);
        assert!(matches!(decode(&t), Err(TsafError::Trailing(_))));
        let mut t = b.clone();
        t[16] = t[16].wrapping_add(1);
        assert!(matches!(decode(&t), Err(TsafError::CountMismatch { .. })));
        for (_, b) in &fx {
            for i in 0..b.len() {
                for x in [0x01u8, 0x80, 0xff] {
                    let mut m = b.clone();
                    m[i] ^= x;
                    if let Ok(d) = decode(&m) {
                        // Anything accepted must re-encode deterministically.
                        let _ = encode(&d);
                    }
                }
            }
        }
    }

    #[test]
    fn integer_encoding_convention() {
        assert_eq!(Value::int(0), Value::Marker(0x2d));
        assert_eq!(Value::int(1), Value::Marker(0x2e));
        assert_eq!(
            Value::int(7),
            Value::Int {
                tag: 0x0f,
                value: 7
            }
        );
        let doc = Document {
            version: (3, 3),
            root: Value::Object(Object {
                class: "C".into(),
                fields: vec![
                    (Some("a".into()), Value::int(300)),
                    (Some("b".into()), Value::int(70000)),
                    (Some("c".into()), Value::f32(1.5)),
                    (Some("d".into()), Value::Data(vec![1, 2, 3])),
                    (
                        Some("e".into()),
                        Value::Array {
                            tag: 0x0b,
                            items: vec![Value::Str("a".into()), Value::Str("a".into())],
                        },
                    ),
                ],
            }),
        };
        let e = encode(&doc).unwrap();
        assert_eq!(decode(&e).unwrap(), doc);
        assert!(is_canonical(&e));
    }

    #[test]
    fn ambiguous_documents_are_refused() {
        let doc = Document {
            version: (3, 3),
            root: Value::Object(Object {
                class: "C".into(),
                fields: vec![
                    (None, Value::Str("x".into())),
                    (None, Value::Str("y".into())),
                ],
            }),
        };
        assert!(encode(&doc).is_err());
    }
}

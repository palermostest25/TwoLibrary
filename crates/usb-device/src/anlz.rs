//! Strict reader for Pioneer ANLZ analysis files (`ANLZ0000.DAT/.EXT/.2EX`).
//!
//! Layout as documented by crate-digger and pyrekordbox (no code copied):
//! a `PMAI` file header followed by tagged sections, every integer big-endian.
//! TwoLibrary only *reads* ANLZ files: they are reused in place on the stick
//! and never modified. The parser checks that sections tile the file exactly
//! and that every length stays in bounds; anything else is an error.

use serde::Serialize;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AnlzError {
    #[error("not an ANLZ file (missing PMAI header)")]
    BadMagic,
    #[error("file length {actual} does not match header ({header})")]
    LengthMismatch { header: u32, actual: usize },
    #[error("section at offset {offset} is truncated or has invalid lengths")]
    BadSection { offset: usize },
    #[error("{tag} section is malformed: {why}")]
    BadPayload { tag: String, why: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SectionInfo {
    pub tag: String,
    pub offset: usize,
    pub len_header: u32,
    pub len_tag: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CueListKind {
    Memory,
    Hot,
    Unknown(u32),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AnlzCue {
    pub list: CueListKind,
    /// 0 = memory cue, 1..=8 = hot cue A..H (larger values exist on newer players).
    pub hot_cue: u32,
    /// 1 = cue point, 2 = loop.
    pub cue_type: u8,
    pub time_ms: u32,
    /// `None` when not a loop (`0xFFFFFFFF`).
    pub loop_end_ms: Option<u32>,
    /// From `PCO2` entries only.
    pub color_id: Option<u8>,
    pub comment: Option<String>,
    /// Which tag the cue came from (`PCOB` or `PCO2`).
    pub source: &'static str,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BeatGrid {
    pub beats: u32,
    pub first_beat_ms: Option<u32>,
    pub first_bpm: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AnlzFile {
    pub len: usize,
    pub sections: Vec<SectionInfo>,
    /// `PPTH`: the audio file's path on the stick.
    pub path: Option<String>,
    pub cues: Vec<AnlzCue>,
    pub beat_grid: Option<BeatGrid>,
    pub waveform_tags: Vec<String>,
}

impl AnlzFile {
    pub fn has(&self, tag: &str) -> bool {
        self.sections.iter().any(|s| s.tag == tag)
    }

    /// Cues as an older player would use them: the `PCOB` lists.
    pub fn legacy_cues(&self) -> impl Iterator<Item = &AnlzCue> {
        self.cues.iter().filter(|c| c.source == "PCOB")
    }

    /// Extended cues (`PCO2`), with colours and comments.
    pub fn extended_cues(&self) -> impl Iterator<Item = &AnlzCue> {
        self.cues.iter().filter(|c| c.source == "PCO2")
    }
}

fn be32(d: &[u8], o: usize) -> Option<u32> {
    d.get(o..o + 4)
        .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}
fn be16(d: &[u8], o: usize) -> Option<u16> {
    d.get(o..o + 2).map(|b| u16::from_be_bytes([b[0], b[1]]))
}

fn utf16be(d: &[u8]) -> String {
    let units: Vec<u16> = d
        .chunks_exact(2)
        .map(|c| u16::from_be_bytes([c[0], c[1]]))
        .take_while(|u| *u != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

pub const MAX_ANLZ_LEN: usize = 64 * 1024 * 1024;

pub fn parse(data: &[u8]) -> Result<AnlzFile, AnlzError> {
    if data.len() < 12 || &data[..4] != b"PMAI" || data.len() > MAX_ANLZ_LEN {
        return Err(AnlzError::BadMagic);
    }
    let len_header = be32(data, 4).unwrap() as usize;
    let len_file = be32(data, 8).unwrap();
    if len_file as usize != data.len() {
        return Err(AnlzError::LengthMismatch {
            header: len_file,
            actual: data.len(),
        });
    }
    if len_header < 12 || len_header > data.len() {
        return Err(AnlzError::BadSection { offset: 0 });
    }
    let mut out = AnlzFile {
        len: data.len(),
        sections: vec![],
        path: None,
        cues: vec![],
        beat_grid: None,
        waveform_tags: vec![],
    };
    let mut off = len_header;
    while off < data.len() {
        let tag_bytes = data
            .get(off..off + 4)
            .ok_or(AnlzError::BadSection { offset: off })?;
        let lh = be32(data, off + 4).ok_or(AnlzError::BadSection { offset: off })?;
        let lt = be32(data, off + 8).ok_or(AnlzError::BadSection { offset: off })?;
        if lh < 12 || lt < lh || off + lt as usize > data.len() {
            return Err(AnlzError::BadSection { offset: off });
        }
        let tag = String::from_utf8_lossy(tag_bytes).into_owned();
        let sec = &data[off..off + lt as usize];
        match tag.as_str() {
            "PPTH" => {
                let n = be32(sec, 12).ok_or_else(|| bad(&tag, "short header"))? as usize;
                let p = sec
                    .get(lh as usize..lh as usize + n)
                    .ok_or_else(|| bad(&tag, "path out of bounds"))?;
                out.path = Some(utf16be(p));
            }
            "PCOB" => parse_pcob(sec, lh as usize, &mut out.cues)?,
            "PCO2" => parse_pco2(sec, lh as usize, &mut out.cues)?,
            "PQTZ" => {
                let n = be32(sec, 20).ok_or_else(|| bad(&tag, "short header"))?;
                let body = &sec[lh as usize..];
                if body.len() < n as usize * 8 {
                    return Err(bad(&tag, "beat entries out of bounds"));
                }
                out.beat_grid = Some(BeatGrid {
                    beats: n,
                    first_beat_ms: (n > 0).then(|| be32(body, 4).unwrap()),
                    first_bpm: (n > 0).then(|| be16(body, 2).unwrap() as f64 / 100.0),
                });
            }
            t if t.starts_with("PWV") || t == "PWAV" => out.waveform_tags.push(tag.clone()),
            _ => {}
        }
        out.sections.push(SectionInfo {
            tag,
            offset: off,
            len_header: lh,
            len_tag: lt,
        });
        off += lt as usize;
    }
    Ok(out)
}

fn bad(tag: &str, why: &str) -> AnlzError {
    AnlzError::BadPayload {
        tag: tag.to_string(),
        why: why.to_string(),
    }
}

fn list_kind(v: u32) -> CueListKind {
    match v {
        0 => CueListKind::Memory,
        1 => CueListKind::Hot,
        x => CueListKind::Unknown(x),
    }
}

fn parse_pcob(sec: &[u8], lh: usize, cues: &mut Vec<AnlzCue>) -> Result<(), AnlzError> {
    let kind = list_kind(be32(sec, 12).ok_or_else(|| bad("PCOB", "short header"))?);
    let n = be16(sec, 18).ok_or_else(|| bad("PCOB", "short header"))? as usize;
    let mut o = lh;
    for _ in 0..n {
        let e = sec
            .get(o..)
            .ok_or_else(|| bad("PCOB", "entry out of bounds"))?;
        if e.get(..4) != Some(b"PCPT") {
            return Err(bad("PCOB", "expected PCPT entry"));
        }
        let elh = be32(e, 4).ok_or_else(|| bad("PCOB", "entry header"))? as usize;
        let elt = be32(e, 8).ok_or_else(|| bad("PCOB", "entry header"))? as usize;
        if elt < 0x24 || elt > e.len() || elh > elt {
            return Err(bad("PCOB", "entry length"));
        }
        let hot = be32(e, 12).unwrap();
        let ty = e[0x1c];
        let time = be32(e, 0x20).unwrap();
        let lend = be32(e, 0x24).unwrap_or(u32::MAX);
        cues.push(AnlzCue {
            list: kind,
            hot_cue: hot,
            cue_type: ty,
            time_ms: time,
            loop_end_ms: (lend != u32::MAX && ty == 2).then_some(lend),
            color_id: None,
            comment: None,
            source: "PCOB",
        });
        o += elt;
    }
    Ok(())
}

fn parse_pco2(sec: &[u8], lh: usize, cues: &mut Vec<AnlzCue>) -> Result<(), AnlzError> {
    let kind = list_kind(be32(sec, 12).ok_or_else(|| bad("PCO2", "short header"))?);
    let n = be16(sec, 16).ok_or_else(|| bad("PCO2", "short header"))? as usize;
    let mut o = lh;
    for _ in 0..n {
        let e = sec
            .get(o..)
            .ok_or_else(|| bad("PCO2", "entry out of bounds"))?;
        if e.get(..4) != Some(b"PCP2") {
            return Err(bad("PCO2", "expected PCP2 entry"));
        }
        let elt = be32(e, 8).ok_or_else(|| bad("PCO2", "entry header"))? as usize;
        if elt < 0x2c || elt > e.len() {
            return Err(bad("PCO2", "entry length"));
        }
        let hot = be32(e, 12).unwrap();
        let ty = e[16];
        let time = be32(e, 20).unwrap();
        let lend = be32(e, 24).unwrap();
        let color = e[28];
        let len_comment = be32(e, 0x28).unwrap_or(0) as usize;
        let comment = if len_comment > 0 {
            let c = e
                .get(0x2c..0x2c + len_comment)
                .ok_or_else(|| bad("PCO2", "comment out of bounds"))?;
            Some(utf16be(c)).filter(|s| !s.is_empty())
        } else {
            None
        };
        cues.push(AnlzCue {
            list: kind,
            hot_cue: hot,
            cue_type: ty,
            time_ms: time,
            loop_end_ms: (lend != u32::MAX && ty == 2).then_some(lend),
            color_id: Some(color),
            comment,
            source: "PCO2",
        });
        o += elt;
    }
    Ok(())
}

/// Builders for synthetic ANLZ files used in tests and fixtures. They follow
/// the documented layout; real files written by rekordbox carry more tags.
pub mod synth {
    fn sec(tag: &[u8; 4], header_rest: &[u8], body: &[u8]) -> Vec<u8> {
        let lh = 12 + header_rest.len();
        let lt = lh + body.len();
        let mut v = Vec::with_capacity(lt);
        v.extend_from_slice(tag);
        v.extend_from_slice(&(lh as u32).to_be_bytes());
        v.extend_from_slice(&(lt as u32).to_be_bytes());
        v.extend_from_slice(header_rest);
        v.extend_from_slice(body);
        v
    }

    pub fn ppth(path: &str) -> Vec<u8> {
        let mut p: Vec<u8> = path
            .encode_utf16()
            .chain(Some(0))
            .flat_map(|u| u.to_be_bytes())
            .collect();
        let n = p.len() as u32;
        let hdr = n.to_be_bytes();
        let body = std::mem::take(&mut p);
        sec(b"PPTH", &hdr, &body)
    }

    pub struct SynthCue {
        pub hot: u32,
        pub loop_end_ms: Option<u32>,
        pub time_ms: u32,
        pub color_id: u8,
        pub comment: String,
    }

    pub fn pcob(hot_list: bool, cues: &[SynthCue]) -> Vec<u8> {
        let mut hdr = Vec::new();
        hdr.extend_from_slice(&(hot_list as u32).to_be_bytes());
        hdr.extend_from_slice(&0u16.to_be_bytes());
        hdr.extend_from_slice(&(cues.len() as u16).to_be_bytes());
        hdr.extend_from_slice(&u32::MAX.to_be_bytes());
        let mut body = Vec::new();
        for (i, c) in cues.iter().enumerate() {
            let mut rest = Vec::new();
            rest.extend_from_slice(&c.hot.to_be_bytes());
            rest.extend_from_slice(&4u32.to_be_bytes()); // status
            rest.extend_from_slice(&0x10000u32.to_be_bytes());
            rest.extend_from_slice(&(if i == 0 { 0xffff } else { i as u16 - 1 }).to_be_bytes());
            rest.extend_from_slice(
                &(if i + 1 == cues.len() {
                    0xffff
                } else {
                    i as u16 + 1
                })
                .to_be_bytes(),
            );
            let mut b = Vec::new();
            b.push(if c.loop_end_ms.is_some() { 2 } else { 1 });
            b.push(0);
            b.extend_from_slice(&1000u16.to_be_bytes());
            b.extend_from_slice(&c.time_ms.to_be_bytes());
            b.extend_from_slice(&c.loop_end_ms.unwrap_or(u32::MAX).to_be_bytes());
            b.extend_from_slice(&[0u8; 16]);
            body.extend(sec(b"PCPT", &rest, &b));
        }
        sec(b"PCOB", &hdr, &body)
    }

    pub fn pco2(hot_list: bool, cues: &[SynthCue]) -> Vec<u8> {
        let mut hdr = Vec::new();
        hdr.extend_from_slice(&(hot_list as u32).to_be_bytes());
        hdr.extend_from_slice(&(cues.len() as u16).to_be_bytes());
        hdr.extend_from_slice(&0u16.to_be_bytes());
        let mut body = Vec::new();
        for c in cues {
            let mut rest = Vec::new();
            rest.extend_from_slice(&c.hot.to_be_bytes());
            let mut b = Vec::new();
            b.push(if c.loop_end_ms.is_some() { 2 } else { 1 });
            b.extend_from_slice(&[0; 3]);
            b.extend_from_slice(&c.time_ms.to_be_bytes());
            b.extend_from_slice(&c.loop_end_ms.unwrap_or(u32::MAX).to_be_bytes());
            b.push(c.color_id);
            b.extend_from_slice(&[0; 7]);
            b.extend_from_slice(&0u16.to_be_bytes());
            b.extend_from_slice(&0u16.to_be_bytes());
            let com: Vec<u8> = if c.comment.is_empty() {
                vec![]
            } else {
                c.comment
                    .encode_utf16()
                    .chain(Some(0))
                    .flat_map(|u| u.to_be_bytes())
                    .collect()
            };
            b.extend_from_slice(&(com.len() as u32).to_be_bytes());
            b.extend_from_slice(&com);
            b.extend_from_slice(&[0, 0, 0, 0]); // colour code + RGB
            b.extend_from_slice(&[0; 4]);
            body.extend(sec(b"PCP2", &rest, &b));
        }
        sec(b"PCO2", &hdr, &body)
    }

    pub fn pqtz(bpm: f64, beats: u32) -> Vec<u8> {
        let mut hdr = Vec::new();
        hdr.extend_from_slice(&0u32.to_be_bytes());
        hdr.extend_from_slice(&0x80000u32.to_be_bytes());
        hdr.extend_from_slice(&beats.to_be_bytes());
        let mut body = Vec::new();
        let step = 60_000.0 / bpm;
        for i in 0..beats {
            body.extend_from_slice(&((i % 4 + 1) as u16).to_be_bytes());
            body.extend_from_slice(&((bpm * 100.0).round() as u16).to_be_bytes());
            body.extend_from_slice(&((i as f64 * step).round() as u32).to_be_bytes());
        }
        sec(b"PQTZ", &hdr, &body)
    }

    pub fn pwav(len: usize) -> Vec<u8> {
        let mut hdr = Vec::new();
        hdr.extend_from_slice(&(len as u32).to_be_bytes());
        hdr.extend_from_slice(&0x10000u32.to_be_bytes());
        sec(b"PWAV", &hdr, &vec![0x15; len])
    }

    pub fn file(sections: &[Vec<u8>]) -> Vec<u8> {
        let mut body: Vec<u8> = sections.concat();
        let total = 28 + body.len();
        let mut v = Vec::with_capacity(total);
        v.extend_from_slice(b"PMAI");
        v.extend_from_slice(&28u32.to_be_bytes());
        v.extend_from_slice(&(total as u32).to_be_bytes());
        v.extend_from_slice(&[0, 0, 0, 1, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
        v.append(&mut body);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::synth::*;
    use super::*;

    #[test]
    fn synthetic_round_trip() {
        let cues = vec![
            SynthCue {
                hot: 1,
                loop_end_ms: None,
                time_ms: 1000,
                color_id: 3,
                comment: "Drop".into(),
            },
            SynthCue {
                hot: 3,
                loop_end_ms: Some(9000),
                time_ms: 5000,
                color_id: 0,
                comment: String::new(),
            },
        ];
        let f = file(&[
            ppth("/Contents/A/b.mp3"),
            pqtz(128.0, 16),
            pwav(400),
            pcob(true, &cues),
            pcob(false, &[]),
            pco2(true, &cues),
        ]);
        let a = parse(&f).unwrap();
        assert_eq!(a.path.as_deref(), Some("/Contents/A/b.mp3"));
        assert_eq!(a.beat_grid.as_ref().unwrap().beats, 16);
        assert_eq!(a.beat_grid.as_ref().unwrap().first_bpm, Some(128.0));
        assert_eq!(a.legacy_cues().count(), 2);
        let ext: Vec<_> = a.extended_cues().collect();
        assert_eq!(ext[0].comment.as_deref(), Some("Drop"));
        assert_eq!(ext[1].loop_end_ms, Some(9000));
        assert_eq!(ext[1].hot_cue, 3);
        assert!(a.has("PWAV"));
    }

    #[test]
    fn rejects_damage() {
        let f = file(&[ppth("/x.mp3"), pqtz(120.0, 4)]);
        let mut t = f.clone();
        t.truncate(f.len() - 3);
        assert!(parse(&t).is_err());
        let mut t = f.clone();
        t[0] = b'X';
        assert_eq!(parse(&t), Err(AnlzError::BadMagic));
        let mut t = f.clone();
        // Corrupt the first section's tag length to run past the end.
        t[28 + 8..28 + 12].copy_from_slice(&0xffffu32.to_be_bytes());
        assert!(parse(&t).is_err());
        // Random bytes never panic.
        for seed in 0..200u32 {
            let mut v = f.clone();
            let i = (seed as usize * 7919) % v.len();
            v[i] ^= (seed as u8).wrapping_mul(31) | 1;
            let _ = parse(&v);
        }
    }
}

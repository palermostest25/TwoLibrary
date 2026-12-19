//! Content digests. SHA-256 over canonical JSON; maps are `BTreeMap`s, so the
//! serialisation is deterministic.

use crate::model::LibrarySnapshot;
use serde::Serialize;
use sha2::{Digest, Sha256};

pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

pub fn json_digest<T: Serialize + ?Sized>(value: &T) -> String {
    let bytes = serde_json::to_vec(value).expect("model types always serialise");
    sha256_hex(&bytes)
}

/// Digest of the synchronised content of a snapshot (tracks, cues, playlists).
/// Warnings and the digest itself are excluded.
pub fn snapshot_digest(s: &LibrarySnapshot) -> String {
    #[derive(Serialize)]
    struct View<'a> {
        side: crate::model::Side,
        index: &'a Option<crate::model::PlaylistIndex>,
        instance: &'a str,
        tracks: &'a std::collections::BTreeMap<String, crate::model::Track>,
        cues: &'a std::collections::BTreeMap<String, Vec<crate::cue::Cue>>,
        playlists: &'a std::collections::BTreeMap<String, crate::model::Playlist>,
    }
    json_digest(&View {
        side: s.side,
        index: &s.playlist_index,
        instance: &s.source.instance_id,
        tracks: &s.tracks,
        cues: &s.cues,
        playlists: &s.playlists,
    })
}

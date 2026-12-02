# USB formats and the in-place conversion

## Why

djay Pro exports **OneLibrary** (`PIONEER/rekordbox/exportLibrary.db`, the
former Device Library Plus). Older players such as the XDJ-RR read only the
original **Device Library** (`PIONEER/rekordbox/export.pdb`, DeviceSQL).
Renaming the database is not enough: the legacy tables must be generated,
pointing at the same audio and ANLZ analysis files. TwoLibrary writes that
second database next to the first, giving one stick with both databases and
one copy of the audio.

## What is read

- `exportLibrary.db`: SQLCipher 4 defaults (AES-256-CBC, 4096-byte pages,
  PBKDF2-HMAC-SHA512 256,000 iterations) with a string passphrase
  (v1vendi/onelibrary). **The passphrase is not shipped**; supply it with
  `twolibrary keys set onelibrary` or `TWOLIBRARY_ONELIBRARY_KEY`. The db,
  `-wal` and `-shm` are copied byte-exactly into a private 0700 folder and
  read there, so committed WAL data is honoured while the stick's files are
  never opened by SQLite, checkpointed or truncated. The copy is repeated if
  the files change while being copied.
- Tables used: `content`, `artist`, `album`, `genre`, `label`, `key`, `color`,
  `image`, `playlist`, `playlist_content`, `property`. `playlist.attribute`
  1 = folder, 0 = playlist (rekordbox-written exports). Other values are
  reported and classified by structure.
- ANLZ (`.DAT`, `.EXT`): parsed strictly (sections must tile the file). The
  `PPTH` path must match the track. Reported per track: beat grid, waveform
  tags, basic (`PCOB`) and extended (`PCO2`) hot cues, memory cues and loops.

## What is written

| File | When |
|---|---|
| `PIONEER/rekordbox/export.pdb` | Always, when the plan action is `write` |
| `PIONEER/rekordbox/exportExt.pdb` | When absent or previously written by TwoLibrary (or replace/merge) |
| `PIONEER/rekordbox/.twolibrary-manifest.json` | After verification |
| `.twolibrary-staging/`, `.twolibrary-journal.json`, `.twolibrary-backup/` | During the write / as backups |

Nothing else is written. Audio, ANLZ files, artwork and the OneLibrary
database are reused in place, so **zero bytes of audio are copied**.

Mapping: legacy ids = OneLibrary ids (content, artist, album, genre, label,
key, playlist). Tempo is ×100 in both, duration in seconds, rating 0–5, and
colour ids 1–8 are the same palette. Device-relative paths are copied
verbatim. Nested folders, sibling order (`sequenceNo`) and repeated entries
are preserved. Comments longer than 256 characters are shortened, with a
warning, because a DeviceSQL row must fit a page. Legacy artwork uses the
small `a<N>.jpg` file when it exists; otherwise artwork is omitted, with a
warning.

Player history and player settings recorded in an existing `export.pdb` are
carried over (baken's reader). Plays of tracks that are no longer on the stick
are reported.

## Tracks that cannot be exported fully

Missing audio, an unsafe path (`..`, absolute or drive paths, symlink
escapes), a missing or unreadable ANLZ file, an ANLZ file belonging to
another file, or an analysis without a beat grid all skip the track, with the
reason shown. `--include-without-analysis` exports them without analysis
instead (no waveform, grid or stored cues on legacy players). TwoLibrary
never runs audio analysis.

Hot cues present only in the extended `.EXT` (not in the basic `.DAT`) are
reported: older players show only the basic set. Writing legacy-only cue
side-cars is **not implemented**.

## Existing legacy library

| Found | Default | Options |
|---|---|---|
| none | write | — |
| written by TwoLibrary, unchanged | write if the source changed, otherwise **up to date (no-op)** | — |
| changed since TwoLibrary wrote it, or written by something else | **needs a decision** | `keep` (no-op), `replace` (backup first), `merge` (backup first; carries playlists whose tracks all exist by path) |

## Transaction and verification

Re-check volume identity, source bytes and existing files → regenerate (must
hash to the plan) → stage on the stick, fsync → independent read-back with
rekordcrate (counts, ids, paths, order, duplicates, reference closure) → back
up replaced files on the stick → fsynced journal → rename into place, fsync
directory → re-verify from disk, re-read the OneLibrary database and compare
logical and byte digests → manifest → remove journal. FAT32 has no
multi-file transactions; see [RECOVERY](RECOVERY.md).

## Not implemented

- Mode B (direct legacy/OneLibrary/dual export from desktop libraries).
- Writing OneLibrary databases to user media (a synthetic writer exists for
  tests only).
- Synthesising legacy ANLZ cue tags.

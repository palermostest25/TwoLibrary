# Compatibility

_As of 2026-12-02._ Every capability is **verified**, **experimental**,
**read-only**, **unavailable** or **pending validation**.

## Registry

`compat/registry.json` is compiled into each build. A desktop write capability
is enabled only for an entry matching **all** of: app, exact version, build,
platform, and the schema fingerprint printed by `twolibrary doctor`. Entries
need evidence from the procedure below. Wildcards are rejected and there is
no override of the registry itself. **The registry is empty.**

**Testing mode** (`experimental_writes`, on by default in 0.x test builds,
switchable in Settings or with `twolibrary config set experimental-writes
false`) additionally grants every write path the adapter implements, so the
real-app validation below can be done. It changes nothing else: writes need
an explicit apply, the target app closed, a verified backup, a journal and
read-back verification. rekordbox playlist create/delete/move and djay
memory cues stay unavailable because they are not implemented.

## Desktop

| Capability | rekordbox 7 | djay Pro 6 |
|---|---|---|
| Read library | Experimental: verified on rekordbox 6.6.2 test DB (plain and SQLCipher); rekordbox 7 layout checked at runtime | Experimental: verified on published djay 5 records; djay 6 unknown |
| Hot cues: write | Implemented, **pending validation** | Implemented, **pending validation** |
| Memory cues: write | Implemented, pending validation | **Unavailable** (no djay memory cue representation known) |
| Loops | Implemented as `OutMsec`, pending validation | Hot loops as `endTime`, pending validation |
| Cue labels / colours | Labels pending; colours only within the same palette | Same |
| Playlist entries, rename | Implemented, pending validation | Implemented, pending validation |
| Playlist create / delete / move | **Unavailable** (needs `masterPlaylists6.xml` maintenance) | Implemented for static playlists, pending validation; folders read-only |
| New track registration | Unavailable (shown as unmatched; import in the app) | Implemented for local files (`mediaItems`, `mediaArtists`, `mediaAlbums`, `mediaItemTitleIDs`, `localMediaItemLocations`, `secondaryIndex_mediaItemLocationIndex`), pending validation |
| Smart playlists | Read-only (excluded from sync) | Not detected |
| Streaming tracks | Reference only | Reference only |
| BPM, key, grids, waveforms, stems, analysis | Never synchronised or touched | Never synchronised or touched |
| Ratings, tags, history | Not synchronised | Not synchronised |
| iCloud / cloud library sync | Unknown: keep it off for validation | Unknown: keep it off; writes would bypass djay's cloud queue |

### Hypotheses that need real-app evidence

- **H-RB-1**: `djmdCue.Kind` 0 = memory cue; A–C = 1–3, D–H = 5–9.
  Unverified; reads use it for display only.
- **H-RB-2**: cue writes need no `contentCue`, ANLZ or `CueUpdated` changes for
  rekordbox to show them. If rekordbox mirrors cues into desktop ANLZ files,
  cue writes stay disabled (no analysis changes by default).
- **H-DJ-1**: djay 6 uses the djay 5 collections and classes listed in
  `crates/djay/src/library.rs`.
- **H-DJ-2**: djay displays playlists from YapDatabase extension tables
  (`view_mediaItemPlaylistsView`, `view_mediaItemPlaylistView`,
  `secondaryIndex_mediaItemPlaylistIndex`, `relationship_relationship`) and
  renders each playlist row via `mediaItemPlaylistItemMediaItem` edges into
  `mediaItems` (`ADCMediaItem`). From 0.6.0 on, TwoLibrary audits both the
  browser views and `mediaItems` / `mediaItemPlaylistItemMediaItem` links,
  registers local rekordbox tracks into `mediaItems` + locations, updates
  `mediaItemPlaylist-root.childUUIDs`, resets `yap2` `versionTag` for derived
  views/indexes so djay rebuilds them on launch, increments `yap2`'s `snapshot`
  counter, and refuses playlist writes if the extension layout is unrecognised.
- **H-DJ-3**: `ADCCuePoint.number` 0–7 = pads 1–8 and `endTime` > `time` is a
  hot loop; `colorIndex` palette unknown.

## Real-app validation procedure (Milestone 3)

Do this per platform and exact build, in a **disposable** user profile with
self-generated test tones. Never use a real library.

1. `twolibrary doctor --json > before-doctor.json`; note version, build and
   schema fingerprint.
2. For each capability: make one change in the app (add/move/delete a hot cue,
   reorder a playlist, rename it), quit, copy the database set, and diff with
   `sqlite3`/`twolibrary scan --json`. Confirm the reader sees exactly that
   change.
3. Build a test registry entry for the exact tuple (a private build). Use
   `twolibrary sync plan` and `sync apply` to write the same change from the
   other app's library. Reopen the target app and confirm the UI shows it,
   edit it again in the app, quit, and confirm TwoLibrary reads that edit.
   Check that no reanalysis starts and that analysis files and caches are
   unchanged (hash `PIONEER/USBANLZ` / `share` and djay's analysis records
   before and after).
4. Repeat with cloud sync on and off, and after an app restart.
5. Record the evidence (dates, versions, captures) in `TEST_REPORT.md`, add
   the registry entry with only the capabilities that passed, and release.

## USB hardware

| Device | Library read | Status |
|---|---|---|
| XDJ-RR | Device Library (`export.pdb`) only, per AlphaTheta's notice | **Experimental: no physical test recorded.** Hot cue slot count and supported formats unverified. |
| OneLibrary players (CDJ-3000X, XDJ-AZ, OPUS-QUAD, OMNIS-DUO, CDJ-3000 fw 3.15+) | OneLibrary preferred when both exist | Conversion leaves the OneLibrary database byte-identical (tested). |

Hardware profiles are dated in `crates/usb-device/src/profiles.rs`.

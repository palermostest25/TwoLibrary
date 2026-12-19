# Changelog

## 0.6.1

- **Fix djay Pro 6 startup crash after syncing imported tracks.** `ADCMediaItem.artistUUIDs`
  is an `NSOrderedSet` (TSAF tag `0x0c`) in djay Pro 6, not an `NSSet` (`0x0b`). Writing
  `0x0b` caused `-[ADCDatabaseManager setupSearchIndexExtension]` to throw
  `NSInvalidArgumentException` (`-[__NSSingleObjectSetI array]`) on launch. TwoLibrary
  now encodes `artistUUIDs` as `0x0c` (`NSOrderedSet`) and automatically repairs any
  `mediaItems` rows written by 0.6.0 on the next Sync.
- **Playable tracks in sandboxed djay Pro 6 via rekordbox source URIs.** Newly imported
  local rekordbox tracks now store both `third-party:rekordbox:track:<ID>` and `file:///`
  in `localMediaItemLocations.sourceURIs` (while preserving existing macOS
  `urlBookmarkData` bookmarks untouched). Sandboxed djay Pro 6 can immediately resolve
  and play tracks via its rekordbox integration (auto-caching its own security-scoped
  bookmark) as well as via Files or Relink. Existing unbookmarked locations written by
  0.6.0 are upgraded automatically on the next Sync.
- **Ignore rekordbox streaming tracks with `ServiceID != 0`.** Beatport/TIDAL streaming
  tracks whose `FolderPath` starts with `/` (e.g. `/v4/catalog/tracks/...`) are now
  properly classified as streaming instead of local files.
- **Verify against real djay Pro 6.0.2 on macOS.** Confirmed clean launch, zero crashes,
  native rebuild of all YapDatabase views/FTS search indexes, complete playlist track
  counts and metadata, and 0-op idempotency after sync.

## 0.6.0

- **Import local rekordbox tracks into djay Pro (no more partial playlists).**
  Previously TwoLibrary could only place tracks already present in djay Pro into
  djay playlists, silently dropping every rekordbox-only local track (for
  example turning an 80-track Breakbeat playlist into 6 songs). TwoLibrary now
  registers missing local rekordbox tracks directly into djay Pro's collection
  (`mediaItems`, `mediaArtists`, `mediaAlbums`, `mediaItemTitleIDs`,
  `localMediaItemLocations`, and `secondaryIndex_mediaItemLocationIndex`) so
  playlists and hot cues sync in full in one pass. Streaming-only tracks without
  local files continue to stay out without blocking the rest of the playlist.
- **Fix blank song rows in djay Pro playlists.** djay Pro renders each playlist
  row by following a `mediaItemPlaylistItemMediaItem` relationship edge from the
  playlist entry to an `ADCMediaItem` row in `mediaItems`. Tracks loaded from
  Finder/rekordbox can exist in `mediaItemTitleIDs` and
  `localMediaItemLocations` without a `mediaItems` record, which caused playlists
  written by 0.5.0 to display blank rows. TwoLibrary now:
  - reads `mediaItems`, `mediaArtists`, `mediaAlbums`, and `mediaGenres`,
  - creates `mediaItems` rows for any local playlist track missing one (preserving
    existing `mediaItemTitleIDs` and macOS `urlBookmarkData` bookmarks),
  - writes `mediaItemPlaylistItemMediaItem` edges alongside playlist item edges,
  - keeps `mediaItemPlaylist-root.childUUIDs` updated while preserving existing
    children, and
  - resets `yap2` `versionTag` to `'0'` for derived djay views and indexes
    (`mediaItemsView`, `mediaView`, `searchIndex`, `relationship`, etc., leaving
    `cloudKit` untouched) so djay Pro rebuilds All Music, search, and playlist
    views cleanly on next launch.
- **Automatic healing for playlists written by 0.5.0.** Existing listed playlists
  whose entries lack `mediaItems` rows or `mediaItemPlaylistItemMediaItem` edges
  are automatically detected, populated with missing local rekordbox tracks, and
  re-linked in place on the next Sync.
- **Bug fixes & performance.** Fixed `DeletePlaylist` falsely flagging top-level
  playlists as having children when `mediaItemPlaylist-root.childUUIDs` listed
  them, ensured local file locations never fall back to
  `globalMediaItemLocations`, and batched state DB status updates into a single
  SQLite transaction for large track imports.

## 0.5.0

- **djay Pro playlists actually appear in djay Pro.** Writing playlists to djay
  now maintains all four YapDatabase browser extension structures alongside
  `database2`: `view_mediaItemPlaylistsView_{page,map}`,
  `view_mediaItemPlaylistView_{page,map}`,
  `secondaryIndex_mediaItemPlaylistIndex`, and `relationship_relationship`,
  and increments `yap2`'s snapshot counter. Previously TwoLibrary only wrote to
  `database2`, so playlists showed up in TwoLibrary's count but stayed hidden in
  djay Pro.
- **Automatic in-place repair for v0.4.x playlists.** Playlists written to
  djay's `database2` by earlier releases without browser index entries are now
  detected accurately (excluded from the visible playlist count and flagged as
  unlisted) and reconnected in place on your next sync without creating
  duplicates.
- **Zero-restart settings & live Performance Lock.** Toggling Performance Lock,
  auto-sync, directions, or library paths applies immediately without
  restarting. The background agent ticks at 1 second, rebuilds file watchers
  when library paths change, and reloads automatically when custom Keychain /
  DPAPI passphrases change. Performance Lock now has a 1-click toggle in the
  macOS sidebar and Windows status bar, plus a calm banner with a 1-click
  Resume button instead of error alerts.
- **Per-domain `Off` direction & conflict-free one-way sync.** Cues & loops and
  Playlists can each be set to `Both ways`, `rekordbox → djay`,
  `djay → rekordbox`, or `Off`. One-way directions now always let the chosen
  source win (including initial sync and concurrent edits) with zero conflicts.
- **Rekordbox `TrackNo` gap fix.** Rekordbox playlists with gaps in `TrackNo`
  (normal after deleting tracks in rekordbox) are now writable instead of
  falsely marked read-only; only duplicate `TrackNo` values stay read-only.
- **Clearer sync previews and status.** Operation previews and error reports
  show human-readable track/playlist names instead of internal database IDs.
  Permanent cross-app limits (like djay memory cues or creating new playlists
  in rekordbox) are separated into a calm "Not supported by the other app"
  section and no longer trigger false "Changes pending" status.
- **macOS & Windows UI overhaul.** Fixed clipped 4-way controls, missing
  counts, broken menu-bar navigation ("Sync…", "Decide conflicts…", "Convert
  USB stick…"), busy-spinner flicker, and post-sync stale states. Windows
  WinUI 3 now has full parity with macOS: separate Cues/Playlists 4-way
  directions, first-sync controls, Performance Lock quick toggle & banners,
  djay playlist reconnect callout, simplified Settings, side-by-side Conflicts
  with batch resolve, and live post-sync refresh.

## 0.4.3

- Playlists are written to djay libraries that keep their top-level
  playlists without a shared parent, or inside a container record. Before,
  every new playlist failed with "djay has no playlists yet…" even when
  djay had playlists.
- After a sync the Sync page compares again, so the library tiles show the
  real counts instead of 0, and the result stays on screen.
- The same failure for many changes is shown once, with a count.
- The diagnostics report describes how djay's playlists are laid out
  (counts and types only, no names).

## 0.4.2

- Sync no longer fails with "djay Pro changed since this plan was made":
  if a library changed after the comparison, TwoLibrary compares again and
  writes the fresh result (each change still checks its own starting point).
- Settings changed in the window (Performance Lock, directions, automatic
  sync) take effect at once; no restart needed. Opening or quitting an app
  updates the status straight away.
- Settings page cut down to Syncing (automatic sync, Performance Lock),
  Libraries and App; passphrases under Advanced. "Testing mode" and
  "Create playlists that exist in one app only" are no longer settings:
  writes happen only when you press Sync (or with automatic sync), always
  after a backup.
- Things one app can't take (djay has no memory cues) are listed as "Left
  out" in plain words instead of as errors.
- Sync page: the track-matching details are folded away.

## 0.4.1

- Playlists rekordbox marks read-only (for example when its track
  numbering has gaps, common in real libraries) were skipped silently; they
  are now copied to djay, and only changes *into* them are held back, with
  the reason shown.
- With "Create playlists that exist in one app only" off, those playlists
  are listed as not written (with the reason) instead of being skipped.
- macOS: the Sync button is always shown (greyed out when there is nothing
  to write); "in sync" no longer claims playlists match when none are paired.

## 0.4.0

- Playlists sync even when some of their tracks are in one app only: they
  are compared and written over the tracks both apps have, and each app's
  own extra tracks stay where they are (before, one missing track blocked
  the whole playlist).
- Playlists inside rekordbox folders are created at djay's top level as
  "Folder ▸ Playlist" (djay folders cannot be written yet).
- Separate directions for cues and for playlists; for the first sync,
  choose per domain: ask me, rekordbox wins, djay wins, or (playlists)
  merge both.
- First-sync differences can be decided one by one; many decisions are
  saved in one go (`resolve_conflicts`). Conflicts name the track or
  playlist and show each app's version.
- Names or folders that differ but changed in neither app are no longer
  reported as conflicts.
- CLI: `config set playlist-direction | initial-cues | initial-playlists`.
- Conflicts page lists the conflicts from the latest comparison, so it
  agrees with Home and Sync (it could show "No conflicts" while Home said
  43). First-sync differences are marked `initial` in the plan and settled
  by choosing which app wins; only conflicts after a sync are decided one
  by one.
- macOS: Sync page shows the first-sync choice and the Sync button above the
  list of possible matches (now collapsible); the changes card no longer
  says "Everything is in sync" while conflicts wait; the chosen winner is
  shown and can be changed.
- macOS: Home shows "Decide…" when conflicts wait; app cards share one
  height; open/closed shown the same way on every page; Conflicts page
  scrolls like the others; button sizes made consistent.
- macOS: automatic updates (Sparkle). The app checks daily, and on
  request from the app menu, the menu bar or Settings › Updates. Each
  release publishes a signed feed to the `updates` release (secret
  `SPARKLE_ED_PRIVATE_KEY`; script `apps/macos/scripts/make-appcast.sh`).
- macOS: app icon (Dock, Finder, app switcher); source SVG and
  `make-icns.py` in `apps/macos/Resources/AppIcon`.

## 0.3.1

- Fix a crash reading djay records with multi-byte text (byte slicing
  inside a character); same fix for path prefixes.
- Internal errors report the panic message and location.

## 0.3.0

- djay: class-based reader (collections found by record class, file
  locations searched in every field and in bookmark data, titles taken from
  any record); writer uses the detected collections.
- Matching: automatic pairing by title, artist and length when unique
  (setting, on by default); user-confirmed pairs (`pair_tracks`).
- Sync page rebuilt on macOS and Windows: direction control, first-sync
  winner, possible matches with Pair, changes grouped by target app.
- djay writes leave out impossible operations instead of failing the batch.
- One-way direction also picks the winner at the first sync.
- Liquid Glass (macOS 26 SDK), Mica (Windows); demo libraries for UI tests.

## 0.1.1

- macOS: open the main window and show the Dock icon at launch; keep running
  in the menu bar when the window is closed. CI launch test from the DMG.
- Install notes for Gatekeeper on macOS 15.
- Testing mode for desktop writes (on by default in 0.x builds).

## 0.1.0

- Rust workspace: core model, three-way sync engine, state database,
  platform services, rekordbox and djay adapters, USB converter, CLI and C
  ABI bridge.
- USB: in-place OneLibrary → legacy Device Library conversion with staging,
  journal, backups, recovery, independent verification and no audio copying
  (experimental; no physical XDJ-RR test yet).
- Desktop: read-only scanning, matching, plans, conflicts and baselines.
  Write paths are implemented but disabled by an empty compatibility
  registry.
- Native macOS (SwiftUI) and Windows (WinUI 3) apps; CI packaging to DMG and
  MSI.

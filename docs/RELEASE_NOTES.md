**TwoLibrary 0.6.0: full local rekordbox track import into djay Pro, complete fix for blank djay playlist rows, and one-click healing for 0.5.0 playlists.**

## Why 0.5.0 playlists were partial and showed blank rows — and how 0.6.0 fixes both

After 0.5.0 made playlists appear in djay Pro's sidebar, two deeper issues remained:

1. **Missing tracks (partial playlists):** TwoLibrary only included tracks djay Pro already had in its database, dropping every other local track in your rekordbox playlists (so a large playlist could shrink to just the handful of tracks djay had previously seen).
2. **Blank song rows:** djay Pro renders each track row in a playlist by following a `mediaItemPlaylistItemMediaItem` edge in `relationship_relationship` to an `ADCMediaItem` record in the `mediaItems` collection. Tracks opened earlier from Finder/rekordbox often exist in `mediaItemTitleIDs` and `localMediaItemLocations` with no `mediaItems` record at all, so pointing playlist items at them made djay show blank rows.

In **0.6.0**:
- **Local rekordbox tracks are imported into djay Pro automatically.** TwoLibrary now creates the full collection records djay Pro expects (`mediaItems`, `mediaArtists`, `mediaAlbums`, `mediaItemTitleIDs`, `localMediaItemLocations` with standard `file:///` URLs, and `secondaryIndex_mediaItemLocationIndex`), so your playlists and hot cues carry across completely instead of dropping unmatched local tracks.
- **Proper track links and view rebuilds.** Every playlist entry now writes its `mediaItemPlaylistItemMediaItem` edge to `mediaItems`, updates `mediaItemPlaylist-root.childUUIDs` (preserving existing playlists), and resets `yap2` `versionTag` for derived djay views and search indexes (`mediaItemsView`, `mediaView`, `searchIndex`, `relationship`, etc., never touching `cloudKit`) so djay Pro refreshes All Music, search, and playlists natively on launch.
- **Automatic healing for 0.5.0 playlists.** On your next Sync, TwoLibrary detects existing listed playlists whose tracks lack `mediaItems` rows or `mediaItemPlaylistItemMediaItem` edges, materializes their `mediaItems` records (keeping existing macOS `urlBookmarkData` bookmarks intact), imports the rest of each playlist's local rekordbox tracks, and re-links every row in place.
- **Clearer Sync previews & faster large imports.** Both macOS and Windows Sync previews break down tracks to import/link alongside playlist and cue changes, and batch status writes into a single SQLite transaction so multi-thousand-track imports finish quickly.

## Downloads

| File | For |
|---|---|
| `TwoLibrary-0.6.0-macos-arm64-x86_64.dmg` | macOS 13+ (Apple silicon and Intel). |
| `TwoLibrary-0.6.0-windows-x64.msi` | Windows 10/11 x64. Installs for your user, no admin rights. |
| `twolibrary-cli-0.6.0-windows-x64.zip` | Optional command-line tool. |

**Updating on macOS:** existing 0.4.x / 0.5.0 installs can update directly via **Check for Updates…** in the app menu, menu bar, or Settings.
**First launch on macOS:** the app isn't signed with an Apple Developer ID yet. Open it once, then go to System Settings → Privacy & Security → **Open Anyway** (or run `xattr -dr com.apple.quarantine /Applications/TwoLibrary.app`).
**Windows:** SmartScreen may warn — More info → Run anyway.

## Please note

- Every library write takes a verified byte-exact backup first and can be restored from the **Backups** page (quit the target app first).
- Streaming-only rekordbox tracks (without local audio files) are still skipped from djay Pro without blocking the rest of the playlist.
- rekordbox still can't receive brand-new playlists created from outside (changes to playlists that exist in both apps do sync).
- Track import and playlist re-linking are verified against automated SQLite/TSAF integration tests modeled on real macOS/Windows djay Pro 5 databases and upstream YapDatabase internals, and have not yet been tested against a live personal djay Pro desktop session.
- USB conversion has not been tried on a physical XDJ-RR yet. Test the stick on the player before a gig.

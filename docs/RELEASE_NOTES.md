**TwoLibrary 0.6.1: fixes the djay Pro 6 startup crash from 0.6.0, makes imported rekordbox tracks playable in sandboxed djay Pro, and automatically heals libraries synced with 0.6.0.**

## What's fixed in 0.6.1

- **Fixes djay Pro 6 crashing on launch after a 0.6.0 sync.** In djay Pro 6 (`ARMediaLibraryData`), `ADCMediaItem.artistUUIDs` is an `NSOrderedSet` (TSAF tag `0x0c`), not an `NSSet` (`0x0b`). 0.6.0 wrote `0x0b`, which caused djay Pro's search indexer to crash with `NSInvalidArgumentException` (`-[__NSSingleObjectSetI array]`) on startup. 0.6.1 writes `0x0c` and automatically repairs any `mediaItems` rows left with `0x0b` by 0.6.0 on the next Sync.
- **Makes imported rekordbox tracks resolve and play in sandboxed djay Pro 6.** Imported local rekordbox tracks now include both `third-party:rekordbox:track:<ID>` and `file:///` in `localMediaItemLocations.sourceURIs` (existing macOS `urlBookmarkData` bookmarks are never modified). Sandboxed djay Pro resolves tracks directly through its rekordbox library integration (and caches its own security-scoped bookmark), while still supporting Files and Relink. Any unbookmarked locations created by 0.6.0 are automatically upgraded on the next Sync.
- **Properly classifies rekordbox streaming service tracks (`ServiceID != 0`).** Beatport/TIDAL streaming entries whose `FolderPath` starts with `/` (such as `/v4/catalog/tracks/...`) are now treated as streaming tracks rather than local files.
- **Verified live against djay Pro 6.0.2 on macOS.** Tested end-to-end with real rekordbox 7 and djay Pro 6.0.2 libraries: clean launch with zero crashes, native rebuild of all YapDatabase views and FTS search indexes, complete playlists with full metadata, and 0 pending ops after sync.

## Downloads

| File | For |
|---|---|
| `TwoLibrary-0.6.1-macos-arm64-x86_64.dmg` | macOS 13+ (Apple silicon and Intel). |
| `TwoLibrary-0.6.1-windows-x64.msi` | Windows 10/11 x64. Installs for your user, no admin rights. |
| `twolibrary-cli-0.6.1-windows-x64.zip` | Optional command-line tool. |

**Updating on macOS:** existing 0.4.x / 0.5.0 / 0.6.0 installs can update directly via **Check for Updates…** in the app menu, menu bar, or Settings.
**First launch on macOS:** the app isn't signed with an Apple Developer ID yet. Open it once, then go to System Settings → Privacy & Security → **Open Anyway** (or run `xattr -dr com.apple.quarantine /Applications/TwoLibrary.app`).
**Windows:** SmartScreen may warn — More info → Run anyway.

## Please note

- Every library write takes a verified byte-exact backup first and can be restored from the **Backups** page (quit the target app first).
- Streaming-only rekordbox tracks (without local audio files) are skipped from djay Pro without blocking the rest of the playlist.
- rekordbox still can't receive brand-new playlists created from outside (changes to playlists that exist in both apps do sync).
- USB conversion has not been tried on a physical XDJ-RR yet. Test the stick on the player before a gig.

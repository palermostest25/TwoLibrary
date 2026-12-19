**TwoLibrary 0.5.0: djay Pro playlists actually appear in djay, automatic repair for 0.4.x syncs, zero-restart settings, and full macOS + Windows UI overhaul.**

## Why 0.4.3 playlists didn't show up in djay Pro — and how 0.5.0 fixes it

In 0.4.x, TwoLibrary wrote playlists into djay Pro's main `database2` table without updating djay's YapDatabase browser index tables (`view_mediaItemPlaylistsView`, `view_mediaItemPlaylistView`, `secondaryIndex_mediaItemPlaylistIndex`, and `relationship_relationship`). Because TwoLibrary only read `database2`, it counted those playlists as synced even though djay Pro's sidebar only showed playlists present in the browser index.

In **0.5.0**:
- **Full djay Pro browser indexing.** Creating, updating, renaming, moving, and deleting playlists in djay Pro now updates `database2`, all four YapDatabase browser extension tables, and `yap2`'s snapshot counter atomically inside the backed-up transaction, then verifies read-back against the browser views.
- **Safe in-place reconnection for playlists written by 0.4.x.** TwoLibrary now counts only playlists actually visible in djay's browser. Any playlist saved by an earlier release into `database2` without browser entries is surfaced clearly and reconnected in place when you press **Sync** — no duplicates created.

## Also new in 0.5.0

- **Zero-restart settings & instant Performance Lock.** Performance Lock, automatic sync, sync directions, and library locations take effect immediately with no restart. Performance Lock now sits one click away in the macOS sidebar and Windows status bar, with a calm banner and 1-click **Turn off Performance Lock** button on Sync and Conflicts.
- **`Off` per domain & zero-conflict one-way sync.** Set **Cues & loops** and **Playlists** independently to **Both ways**, **rekordbox → djay**, **djay → rekordbox**, or **Off**. Choosing a one-way direction means the source app always wins whenever the two differ — no conflicts to resolve.
- **Human-readable previews & honest status.** Sync previews and error reports show track and playlist titles instead of internal database IDs. Permanent cross-app format limits (like rekordbox memory cues that djay doesn't support) are shown calmly under **Not supported by the other app** and no longer report fake "Changes pending" warnings.
- **Rekordbox playlists with `TrackNo` gaps are writable.** Gaps left behind when deleting tracks in rekordbox no longer falsely lock a playlist read-only.
- **macOS & Windows UI overhaul.** Fixed menu bar navigation, clipped controls, overlapping busy states, stale counts after syncing, and added a conflict search filter plus **Reset saved conflict decisions**. Windows WinUI 3 now matches macOS with separate Cues/Playlists directions, first-sync controls, simplified Settings, reconnect callouts, and batch conflict resolution.

## Downloads

| File | For |
|---|---|
| `TwoLibrary-0.5.0-macos-arm64-x86_64.dmg` | macOS 13+ (Apple silicon and Intel). |
| `TwoLibrary-0.5.0-windows-x64.msi` | Windows 10/11 x64. Installs for your user, no admin rights. |
| `twolibrary-cli-0.5.0-windows-x64.zip` | Optional command-line tool. |

**Updating on macOS:** existing 0.4.x installs can update directly via **Check for Updates…** in the app menu, menu bar, or Settings.
**First launch on macOS:** the app isn't signed with an Apple Developer ID yet. Open it once, then go to System Settings → Privacy & Security → **Open Anyway** (or run `xattr -dr com.apple.quarantine /Applications/TwoLibrary.app`).
**Windows:** SmartScreen may warn — More info → Run anyway.

## Please note

- Every library write takes a verified backup first and can be restored from the **Backups** page (quit the target app first).
- rekordbox still can't receive brand-new playlists created from outside (changes to playlists that exist in both apps do sync).
- The djay Pro YapDatabase browser index writer is verified against automated SQLite/TSAF integration tests and upstream YapDatabase schemas, and has not yet been tested against a live personal djay Pro 6 desktop session; if djay uses an unexpected extension schema on your machine, TwoLibrary pauses playlist writes and reports the anonymous index layout in **Copy diagnostics**.
- USB conversion has not been tried on a physical XDJ-RR yet. Test the stick on the player before a gig.

**TwoLibrary 0.4.3 (pre-release): playlists that actually sync, your choice per domain, and updates built in.**

Fixed in 0.4.3: new playlists failed to reach djay with "djay has no
playlists yet" on libraries that lay out their top level differently; they
are written now. After a sync the page shows the real track and playlist
counts, and repeated failures are grouped.

Fixed in 0.4.2: Sync no longer stops with "djay Pro changed since this
plan was made" (it compares again and carries on); Performance Lock and
other settings work without restarting; a much shorter Settings page;
things djay can't take (memory cues) are explained instead of shown as
errors.

Fixed in 0.4.1: rekordbox playlists that rekordbox marks read-only (often
because of gaps in their track numbering) were skipped without a word, so
djay received no playlists and the Sync page said "Everything is in sync".
They are copied to djay now. If creating playlists is turned off in
Settings, the Sync page says so. The Sync button is always visible.

New in 0.4.0:

## New

- **Playlists sync.** A playlist no longer gets stuck because one of its
  tracks is only in one app. TwoLibrary syncs the tracks both apps have and
  leaves each app's extra tracks where they are. New rekordbox playlists are
  created in djay with every track djay has; the Sync page says how many
  were left out.
- **rekordbox folders.** djay can't receive folders yet, so playlists inside
  a rekordbox folder are created at djay's top level, named
  "Folder ▸ Playlist".
- **Cues and playlists each have their own direction.** For example, cues
  from djay → rekordbox and playlists from rekordbox → djay. With *Both
  ways*, choose what happens where the apps differ before the first sync:
  **Ask me**, **rekordbox wins**, **djay wins**, or for playlists **Merge
  both** (keeps every track from both apps).
- **Decide conflicts yourself.** The Conflicts page lists each track (with
  the pad) or playlist and shows both versions, such as "0:01.0" against
  "0:09.0". Click the one to keep, or use **All rekordbox** / **All djay**,
  then **Save and review changes**.
- **macOS:** new app icon; automatic updates (Settings › Updates, or *Check
  for Updates…* in the app and menu bar menus); a cleaner Sync page with
  native controls; Home, Sync and Conflicts always agree on what needs a
  decision.

The Windows app gets the sync engine changes (playlists with missing tracks,
folders, no false conflicts); its Sync page keeps the single direction
control for now.

## Downloads

| File | For |
|---|---|
| `TwoLibrary-0.4.2-macos-arm64-x86_64.dmg` | macOS 13+ (Apple silicon and Intel). |
| `TwoLibrary-0.4.2-windows-x64.msi` | Windows 10/11 x64. Installs for your user, no admin rights. |
| `twolibrary-cli-0.4.2-windows-x64.zip` | Optional command-line tool. |

**First launch on macOS:** the app isn't signed with an Apple Developer ID yet.
Open it once, then go to System Settings → Privacy & Security → **Open
Anyway** (or run `xattr -dr com.apple.quarantine /Applications/TwoLibrary.app`).
From 0.4.0 on, the app updates itself.
**Windows:** SmartScreen may warn — More info → Run anyway.

## Please note

- Desktop sync writes run in *testing mode*: they have not been validated
  against every rekordbox 7 / djay Pro 6 build. Backups are automatic and
  can be restored from the Backups page.
- rekordbox can't receive new playlists from djay yet (changes to playlists
  that exist in both apps do sync).
- The USB conversion has not been tried on a physical XDJ-RR yet. Test the
  stick on the player before a gig.

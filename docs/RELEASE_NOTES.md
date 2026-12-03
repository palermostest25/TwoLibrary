**TwoLibrary 0.2.1 (pre-release): a real desktop app for macOS and Windows.**

New in 0.2.1: the Sync page shows what TwoLibrary found in each library
(tracks, cues, playlists), how many tracks matched between the apps,
examples of tracks that did not match, and why nothing can be compared when
that happens. **Copy diagnostics** puts a report of both libraries' structure
on the clipboard (no passphrases, no cue data) — send it if sync shows
nothing, so support for your djay / rekordbox version can be fixed.

## Downloads

| File | For |
|---|---|
| `TwoLibrary-0.2.1-macos-arm64-x86_64.dmg` | macOS 13+ (Apple silicon and Intel). |
| `TwoLibrary-0.2.1-windows-x64.msi` | Windows 10/11 x64. Installs for your user, no admin rights. |
| `twolibrary-cli-0.2.1-windows-x64.zip` | Optional command-line tool. |

**First launch on macOS:** the app isn't signed with an Apple Developer ID yet.
Open it once, then go to System Settings → Privacy & Security → **Open
Anyway** (or run `xattr -dr com.apple.quarantine /Applications/TwoLibrary.app`).
**Windows:** SmartScreen may warn — More info → Run anyway.

## What's in the app

- **USB Converter.** Plug in a stick exported from djay Pro (OneLibrary) and
  it appears automatically. TwoLibrary shows every track, BPM, length, cue
  counts and playlist, then **Convert** adds a Device Library so older
  players (XDJ-RR, CDJ-2000NXS2 and similar) can read the same stick. No
  audio is copied; the OneLibrary database, music and analysis files are not
  changed; anything replaced is backed up on the stick. Verify and Eject
  buttons included. Sticks that already have a Device Library get a choice:
  keep, replace or merge.
- **Libraries.** Finds your rekordbox and djay libraries automatically.
  Browse tracks with their hot cues and loops, see which tracks are in both
  apps, browse playlists, export a rekordbox XML.
- **Sync.** Compares hot cues, loops and playlists between rekordbox and
  djay, shows every change, and writes them when you press **Write changes**
  (the receiving app must be closed). Conflicts get their own page — keep
  rekordbox's or djay's version.
- **Backups.** Every write is backed up first; restore any backup from the
  Backups page.
- **Menu bar / tray.** Status, quick switching between the apps,
  Performance Lock, automatic sync.
- Works out of the box: the standard Pioneer database passphrases are
  built in.

## Please note

- Desktop sync writes run in *testing mode*: they have not been validated
  against every rekordbox 7 / djay Pro 6 build. Try it on a copy of your
  library first; backups are automatic.
- The USB conversion has not been tried on a physical XDJ-RR yet. Test the
  stick on the player before a gig.

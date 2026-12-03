**TwoLibrary 0.3.1 (pre-release): sync that works with djay Pro 6, and a Liquid Glass look on macOS.**

Fixed in 0.3.1: comparing libraries crashed ("internal error (panic)") when
a djay record contained text with characters such as Japanese or accented
letters. Internal errors now say where they happened.


New in 0.3.0:

- **djay Pro 6 libraries are read properly.** Records are now recognised by
  their type, wherever djay keeps them, and file locations are found in any
  field (including macOS bookmark data). Tracks that only had cues stored
  are now found too, so djay shows its real track count.
- **Tracks match even when the files live in different places.** Besides the
  same file location, tracks with the same title, artist and length are
  matched automatically when the match is unique. Possible matches that are
  not unique are listed on the Sync page — tick the ones that are the same
  recording and press **Pair**.
- **Clear sync controls.** The Sync page shows both apps side by side with
  the direction between them: **Both ways**, **rekordbox → djay** or **djay →
  rekordbox**. On the first sync, choose **rekordbox wins** or **djay wins**
  for cues that differ. Changes are grouped by the app that receives them,
  and the page tells you which app to quit before writing.
- **A sync no longer fails as a whole** because one change can't be made
  (for example a new top-level playlist in a djay library that has no
  playlists yet): that change is listed as not written, the rest go through.
- **macOS:** Liquid Glass on macOS 26 (glass panels, glass buttons, toolbar);
  translucent materials on macOS 13–15. **Windows:** Mica window backdrop and
  the same Sync page.

## Downloads

| File | For |
|---|---|
| `TwoLibrary-0.3.1-macos-arm64-x86_64.dmg` | macOS 13+ (Apple silicon and Intel). |
| `TwoLibrary-0.3.1-windows-x64.msi` | Windows 10/11 x64. Installs for your user, no admin rights. |
| `twolibrary-cli-0.3.1-windows-x64.zip` | Optional command-line tool. |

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

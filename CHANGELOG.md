# Changelog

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

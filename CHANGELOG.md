# Changelog

## 0.1.0 — unreleased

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

# Architecture

A Rust core with native UI shells. The core is a Cargo workspace; the apps
call it through a narrow, versioned C ABI.

```text
apps/macos (SwiftUI)   apps/windows (WinUI 3, C#)
        \                    /
         crates/bridge  ── C ABI, JSON in/out (include/twolibrary.h, ABI 1)
                |
         crates/app     ── orchestration: doctor, scan, plan, apply, switch, agent, USB
        /    |     \
 crates/  crates/   crates/usb ── planner, staging, journal, recovery, verification
 core     state       |        \
   |                  |    crates/usb-onelibrary (exportLibrary.db reader, synthetic writer)
   |                  |    crates/usb-device (PDB writer [baken], ANLZ reader, rekordcrate verifier, profiles)
 crates/rekordbox  crates/djay ── vendor adapters (read, derived XML, gated writers)
        \            /
        crates/platform ── paths, app discovery, process probe, locks, durable IO,
                           SQLite/SQLCipher access, guarded write transactions, volumes, watcher
 crates/cli ── `twolibrary` binary
```

## Crates

| Crate | Responsibility |
|---|---|
| `core` | Neutral model (`LibrarySnapshot`, `Track`, `Cue`, `Playlist`), path normalisation, track matching, three-way merge (scalar and sequence diff3), the sync planner, baselines, the compatibility registry. No I/O. |
| `state` | TwoLibrary's own SQLite database (WAL): instances, canonical ids, native maps, baselines, plans, pending ops, conflicts, tombstones, journal, USB manifests, capability snapshots, settings. |
| `platform` | Data dir, app/library discovery, process probe (failure counts as "running"), exclusive locks, atomic writes, byte-exact DB copies with stability checks, schema fingerprints, `guarded_write` transactions with journal and recovery, volume identity/filesystem, debounced watcher. |
| `rekordbox` | `master.db` reader (plain or SQLCipher), derived XML writer and strict reader, gated writer (cues, playlist entries, rename) with USN bookkeeping. |
| `djay` | Lossless TSAF codec, YapDatabase reader, gated in-place writer (cues, entries, rename, move, create, delete). |
| `usb-onelibrary` | OneLibrary reader (copy db/-wal/-shm privately, honour the WAL, never checkpoint the stick). |
| `usb-device` | Legacy PDB writer (vendored from baken), strict ANLZ reader, independent read-back with rekordcrate, dated hardware profiles. |
| `usb` | OneLibrary → legacy planning, transactional apply, recovery, stick verification, synthetic test sticks. |
| `app` | Glue used by the CLI and the bridge. |
| `bridge` | C ABI (`tl_call`, `tl_agent_start/stop`, `tl_free`). |
| `cli` | `twolibrary` command. |

## Identity

Canonical track ids are TwoLibrary UUIDs. A native key is (side, native id);
the library instance is recorded separately. Resolution order: existing
mapping, then the same normalised path corroborated by duration and size,
then an identical content hash among equal-size files (hashed lazily), then
metadata as a *suggestion only*. Ambiguities are reported, never guessed.
Mappings whose native record disappears become dormant; they are never
re-paired with another file while their partner may be on a disconnected
drive.

Paths are normalised for comparison only: percent-decoding, NFC, separators,
drive letters, UNC, `..` resolution, case rules per volume. They are never
written back.

## Sync algorithm

1. **Read** both libraries in one consistent read transaction each (WAL
   snapshot isolation). Live databases are opened read-only with
   `query_only`, never `immutable`, never checkpointed. Schema is validated
   and fingerprinted; undecodable records make the snapshot *Partial*.
2. **Reconcile** tracks and pair playlists (unique full path and kind only).
3. **Three-way diff** each entity against the last *verified* baseline, per
   side, in that side's native representation (exact). One-sided changes
   propagate, equal changes converge, differing changes conflict,
   delete-versus-edit conflicts. Playlist entries merge with diff3 (repeats
   preserved). Deletions are derived only from *Complete* snapshots. At
   initial reconciliation nothing is deleted, and no winner is chosen unless
   the user picks an initial source.
4. **Plan**: minimal operations with exact pre-states (`before` cue,
   `expected` entries, `expected` name). Missing capability means *Blocked*,
   and the excluded direction means *Held*. Neither holds back unrelated
   operations. Plans are deterministic and content-addressed.
5. **Apply** (per side, independently committed; cross-app is not atomic):
   both libraries must still match the plan's revision digests. Then
   `guarded_write` checks the app is closed, takes the lock, makes a
   byte-exact backup with an integrity check, writes the journal, runs
   `BEGIN IMMEDIATE`, re-probes, re-checks preconditions inside the
   transaction, applies, compares an unrelated-data digest, runs
   `quick_check`, probes again, `COMMIT`s, reopens read-only and verifies.
6. **Advance baseline** only for verified entities. Conflicted, blocked, held
   and failed entities keep their old baseline, so the difference stays
   visible.

Conflict resolution ("keep djay") rebases that one entity's baseline so the
next plan propagates the kept value through the normal gated path.

## USB conversion

See [USB_FORMATS](USB_FORMATS.md) and [RECOVERY](RECOVERY.md).

## Agent and switching

The agent (`twolibrary agent`, or the tray/menu-bar app) holds a
single-instance lock. It watches the database directories with debouncing
and polls the process table. When an app quits and auto-sync is on, it plans,
and applies only if writes are consented and there is something validated to
write. A controlled switch waits for the outgoing app to quit (it never
force-quits), syncs, then launches the target. If the target is already
open, its changes stay pending.

## Native apps

- macOS: SwiftUI `MenuBarExtra` and a main window (Overview, Libraries,
  Conflicts, USB, Backups, Settings). Passphrases are kept in the keychain.
  Login item is opt-in (`SMAppService`).
- Windows: WinUI 3 window with a notification-area icon (H.NotifyIcon).
  Passphrases are protected with DPAPI. Start at sign-in is opt-in (per-user
  Run key). Closing the window keeps the agent in the tray.

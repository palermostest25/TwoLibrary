# Test report

_Date: 2026-12-02. Build host: Linux x86_64 container, 4 vCPU Intel Xeon @
2.10 GHz, rustc 1.97.0. CI: GitHub Actions on Ubuntu 24.04, macOS 15 and
Windows Server 2022._

## Summary

| Area | Result |
|---|---|
| Automated tests | **99 passed, 0 failed** (`cargo test --workspace --release`, Linux). CI test jobs on **ubuntu-24.04: pass** and **macos-15: pass** on the pushed branch; the windows-2022 job result is in the CI run. |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings`: clean. `cargo fmt --check`: clean. |
| Supply chain | `cargo deny check` (0.22.2): advisories, bans, licences and sources pass. |
| Real data: OneLibrary | Real rekordbox-written OneLibrary export (v1vendi/onelibrary sample, 3 CC-BY tracks with hot/memory cues): read, converted in place, verified by an independent parser, **source files byte-identical**, second run a **no-op**. |
| Real data: ANLZ | All **57** real ANLZ files available (onelibrary sample, pyrekordbox and rekordcrate fixtures) parse strictly. |
| Real data: rekordbox | pyrekordbox's rekordbox 6.6.2 `master.db`, both the plain copy and the **SQLCipher-encrypted** original (passphrase supplied at runtime): 6 tracks and 2 playlists read; the unknown playlist attribute (−128) is reported read-only. |
| Real data: djay | All **14** published djay 5 TSAF records round-trip byte-exactly. **No djay 6 data was available.** |
| Real apps | **Not tested.** No rekordbox or djay installation was available. Every desktop write capability stays disabled. |
| Hardware | **No XDJ-RR (or any player) test.** USB conversion is labelled experimental. |
| Native apps | Swift and C# sources compile only in CI (package jobs). They were not run interactively. |

Real-data tests used files from upstream repositories locally; they and the
vendor passphrases are not committed. To re-run:
`TWOLIBRARY_REAL_STICK=<sample dir> TWOLIBRARY_ONELIBRARY_KEY=<passphrase> cargo test -p twolibrary-usb real_onelibrary`.

## Automated tests by crate

| Crate | Tests | Covers |
|---|---|---|
| core (unit) | 20 | path normalisation (URLs, UNC, drive letters, NFC/NFD, traversal), cue keys/equivalence, track matching (path, hash, ambiguity, dormant mappings, metadata suggestions only), diff3 (including property tests), registry exact matching and wildcard rejection |
| core (sync engine) | 14 | initial union, one-sided propagation, no-op rerun, concurrent edit conflict persisting, delete-vs-edit, partial/unavailable snapshots never deleting, capability blocking without holding back others, production registry blocking everything, direction holds, playlist pairing/merge with duplicates, same-name non-conflation, rename/delete/create, unmapped tracks block, initial choice, deterministic plan ids |
| platform | 14 | atomic writes, synced copies, containment and symlink escapes, locks, process name matching, watcher, read-only and private snapshots honouring WAL without touching sources, SQLCipher wrong/right passphrase, guarded writes (commit and backup, unrelated-change rollback, running/unknown app blocking, recovery classification and restore) |
| usb-device | 13 | synthetic ANLZ round trip, corruption rejection (200 mutations, no panic), PDB write → rekordcrate read-back identical for 0/1/5/300 tracks with duplicates, mismatch detection |
| usb-onelibrary | 1 | encrypted WAL-mode round trip; stick WAL unchanged after reading; wrong key refused |
| usb (integration) | 12 | convert + verify + no-op rerun; source change regenerates only legacy files; foreign library needs a decision (keep/replace with byte-exact backup); merge; interruption at 4 stages then recovery; uncertain state blocks planning and restores; stale plan refusal (source changed, file appeared, different volume); missing audio/ANLZ/unsafe paths skipped not faked; wrong passphrase; extended-only cue warning; 2,000 tracks / 4,000 entries; real sample (when configured) |
| djay (unit) | 6 | published blobs byte-exact, decoded values, in-place edits, malformed input never panics, integer convention, ambiguous documents refused |
| djay (integration) | 7 | read tracks/cues/loops/playlists/folders; writes refused without capability; cue update/add/remove in place with everything else unchanged; cue record creation; stale precondition rolls back the whole transaction; entries (occurrence ids preserved), create, move, delete; running djay blocks |
| rekordbox | 3 | plain and encrypted reads, XML export/strict re-read (escaping, file URLs, marks, nested nodes, smart excluded), gated writes with USN bookkeeping, tree changes refused |
| state | 1 | persistence of mappings, playlist maps, baselines, settings, journal across reopen |
| app (end to end) | 4 | scan matches by path; production registry writes nothing and keeps changes pending; with a test registry: rekordbox→djay cue and djay→rekordbox playlist sync with duplicates, then no-op; stale plan and Performance Lock refused; conflict resolution keeps the chosen side |
| bridge | 2 | JSON dispatch, errors, C ABI round trip, null handling |
| cli | 2 | USB inspect/plan/apply/verify/no-op via the binary; Performance Lock exit code; doctor |

## Measurements

`cargo run --release -p twolibrary-app --example scale -- N` (synthetic
libraries in both apps: N tracks, cues on half, 10 playlists × 2,000 entries;
includes reading both databases, matching, pairing, planning and state I/O):

| N | First plan | Baseline apply | Steady-state plan | Files hashed | Peak RSS (whole process, incl. fixture build) |
|---|---|---|---|---|---|
| 5,000 | 0.34 s | 0.49 s | 0.32 s | 0 | 64 MB |
| 50,000 | 3.06 s | 3.82 s | 3.20 s | 0 | 354 MB |

USB: 2,000 synthetic tracks with a 4,000-entry playlist planned, staged,
verified, applied and re-verified in about 2 s (release).

Steady-state sync re-reads both libraries (no full-library hashing); an
incremental reader is not implemented. Idle CPU and the helper/UI memory
target (<100 MB) were not measured on macOS or Windows.

## Not done, and why

- **Real-app round trips** (rekordbox 7, djay Pro 6; macOS and Windows): no
  installations available. Follow `docs/COMPATIBILITY.md` before enabling
  any capability.
- **Physical XDJ-RR test**: no hardware. Do not rely on a converted stick at a
  gig until you have tested it.
- **Third independent PDB parser** (fragmede/rekordbox-pdb, Python): running
  downloaded third-party code was not permitted in this environment.
  rekordcrate is the independent parser used.
- **FAT32 media**: tests ran on ext4 directories. The code makes no
  FAT-specific assumption beyond rename semantics, but a real FAT32 stick
  test is pending.
- **Signing/notarisation**: no credentials. Builds are ad-hoc signed (macOS)
  and unsigned (Windows); the scripts sign when credentials are provided.
- **Windows CLI on this host**: cross-compiled for x86_64-pc-windows-gnu and
  packaged as a CLI MSI with msitools, but not executed (no Windows host or
  Wine). The CI Windows job runs the test suite natively and builds the
  MSVC MSI.

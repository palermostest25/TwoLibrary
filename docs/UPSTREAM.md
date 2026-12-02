# Upstream projects

Inspected 2026-12-02. "Use" says exactly how each project is used. Nothing
here was modified upstream; none of the user's own repositories
(rkbx_wave_den, djay_wave_den, djaySync) were changed.

| Project | Commit (date) | Licence | Use in TwoLibrary |
|---|---|---|---|
| M-Igashi/baken (`baken-export`) | 7efa6608 (2026-12-01) | MIT | **Vendored** `pdb/` writer and reader (`crates/usb-device/src/pdb`). Not linked as a crate: the crate also embeds a vendor passphrase and pulls audio/image codecs. |
| Holzhaus/rekordcrate | 82a6077b (2026-11-23) | MPL-2.0 | **Linked unmodified** (git rev pin) as the independent PDB reader for verification. |
| v1vendi/onelibrary | 02c6f80c (2026-08-31) | MIT | Schema, SQLCipher parameters and WAL behaviour (facts); sample stick used **locally** for a real-data test (not redistributed). |
| dylanljones/pyrekordbox | 50b4604d (2026-11-13) | MIT | `master.db` table layout, USN bookkeeping, ANLZ notes; its rekordbox 6.6.2 test DB (plain and encrypted) read **locally** by the rekordbox adapter (not redistributed). |
| dylanljones/rbox | 6d16c7b0 (2026-11-28) | **GPL-3.0** | Reference reading only. Not linked or copied, to keep TwoLibrary MIT. |
| payne0420/djay-pro-autohotcue | 686ff9fe (2026-06-15) | MIT | TSAF grammar (validated there on 38,385 real blobs); cue record shape. Reimplemented in Rust. |
| palermostest25/djaySync (branch claude/adoring-franklin-z4vgcx) | 583e9bb5 (2026-12-02) | MIT | Safety design notes, collection/class model, published-record fixture collection (attributed). No code copied; its registry and write claims were not reused. |
| chrisle/djay-connect | 56fe8c66 (2026-09-27) | MIT | Source of published djay 5 TSAF records (fixtures). |
| chrisle/djay-connect-rs | dca477e6 (2026-11-07) | MIT | Fixture provenance. |
| mathiassp/setlist-sync | 7fa53459 (2026-09-12) | MIT | Source of published playlist records (fixtures). |
| fragmede/rekordbox-pdb-rs | b9896c4e (2026-07-05) | MIT | Evaluated as an alternative writer and oracle; not used (baken's writer builds whole exports from a model). |
| fragmede/rekordbox-pdb | ee3bac2f (2026-07-05) | MIT | Evaluated as a third parser. Running it in this environment was not permitted (it executes downloaded third-party code), so it is not part of the test evidence. |
| Deep-Symmetry/crate-digger | 7c9d5358 (2026-09-11) | EPL-2.0 | ANLZ/PDB format documentation only. |
| YasiSaps/rekordbox-playlist-sync | 1e2373f0 (2026-09-28) | MIT | Safety patterns reference (closed-app guard, backups). |

Not inspected further in this pass: openwave-studio/opendj,
alex-foster-personal/opendj, lewinfox/cratelib, cprkrn/crate-toolkit,
chrisle/rbxport, Radexito/DjManager, haivala/dj-usb-tkit,
szkchan/rekordbox-flat-export, vynulldev/vynull, digital-dj-tools/
dj-data-converter and the other conversion references in the handoff. None of
their code is used.

Infrastructure versions are pinned in `Cargo.lock` (rusqlite 0.43 with
bundled SQLCipher 4.20.0 community, notify 9, sysinfo 0.40, quick-xml 0.42,
clap 4). Windows: Microsoft.WindowsAppSDK 1.8.260804001, H.NotifyIcon.WinUI
2.3.2, WiX 5.0.2.

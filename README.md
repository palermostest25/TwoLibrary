# TwoLibrary

**Two apps. One collection.** A small, local-first companion for DJs who use
both **rekordbox 7** and **Algoriddim djay Pro 6**, plus a USB tool that makes
a djay **OneLibrary** stick readable by older players such as the **XDJ-RR**.

TwoLibrary has no account, server, telemetry or subscription, and makes no
network calls.

## What it does

**USB Converter** — plug in a stick exported from djay Pro (OneLibrary). It
shows up automatically with its tracks, cues and playlists; **Convert** adds a
Device Library next to it so older players such as the **XDJ-RR** can read the
same stick. No audio is copied and nothing djay wrote is changed.

**Libraries and Sync** — finds your rekordbox and djay libraries, shows tracks
with their cues and playlists, compares the two apps and writes the
differences (hot cues, loops, playlists) when you say so, with a backup first.
Conflicting edits get a Conflicts page; every backup can be restored from the
Backups page.

**Menu bar / tray** — status, switch between the apps, Performance Lock,
automatic sync.

| Feature | Status |
|---|---|
| USB: OneLibrary → Device Library in place | Working; verified with an independent parser and a real rekordbox-made export. Not yet tried on a physical XDJ-RR. |
| Read rekordbox / djay libraries | Working (rekordbox 6/7 encrypted `master.db`, djay YapDatabase). |
| Write cues and playlists to rekordbox / djay | Testing mode: works on test libraries; not validated on every app build. Backups are automatic. |
| rekordbox playlist create/delete/move, djay memory cues | Not implemented yet. |

## How it stays safe

- Reads never modify vendor files (read-only SQLite, no checkpoints; USB
  databases are copied to a private folder first).
- Writes need **all** of: a capability validated for your exact app build,
  your consent, the target app closed, a verified byte-exact backup, a
  journal, preconditions checked again inside the transaction, unchanged
  unrelated data, and read-back verification. One unsupported item never
  blocks unrelated changes, and nothing is ever silently dropped.
- Conflicting edits become conflicts you resolve. There is no
  last-writer-wins.
- An unavailable library or missing drive is never treated as "everything was
  deleted".
- USB conversion writes only `export.pdb` / `exportExt.pdb` plus its own
  manifest. It copies no audio, never touches analysis files or the
  OneLibrary database, stages and verifies before activating, keeps backups,
  and recovers from removal mid-write.
- Performance Lock stops all writes, USB changes and scans.

## Install

Download from the CI artifacts or a release:

- **macOS 13+**: `TwoLibrary-<version>-macos-arm64-x86_64.dmg`. Not yet
  signed with an Apple Developer ID: on the first launch go to System
  Settings → Privacy & Security → **Open Anyway** (macOS 15+), or right-click →
  Open (macOS 13–14), or run
  `xattr -dr com.apple.quarantine /Applications/TwoLibrary.app`. The CLI is
  inside the app at `TwoLibrary.app/Contents/Resources/bin/twolibrary`.
- **Windows 10/11 x64**: `TwoLibrary-<version>-windows-x64.msi`, a per-user
  install that needs no admin rights. The CLI is installed as
  `twolibrary-cli.exe`; `twolibrary-cli-...zip` contains it alone.

## Command line

```bash
twolibrary doctor                                   # what is installed, readable, supported
twolibrary config set rekordbox-db ~/Library/Pioneer/rekordbox/master.db
twolibrary config set djay-db "~/Music/djay/djay Media Library.djayMediaLibrary/MediaLibrary.db"
printf '%s' "$PASS" | twolibrary keys set rekordbox  # or TWOLIBRARY_REKORDBOX_KEY
twolibrary scan --read-only
twolibrary sync plan --direction both               # preview; prints a plan id
twolibrary sync apply --plan <plan-id>              # only validated capabilities are written
twolibrary conflicts list
twolibrary conflicts resolve <id> --keep djay
twolibrary switch --to djay                         # wait for rekordbox to quit, sync, open djay
twolibrary xml --from djay --out ~/Desktop/rekordbox.xml

printf '%s' "$PASS" | twolibrary keys set onelibrary
twolibrary usb inspect --volume /Volumes/USB
twolibrary usb plan --volume /Volumes/USB --mode onelibrary-to-legacy   # dry run
twolibrary usb apply --plan <plan-id>
twolibrary usb verify --volume /Volumes/USB
twolibrary usb recover --volume /Volumes/USB        # after an interrupted conversion
twolibrary usb eject --volume /Volumes/USB
```

Add `--json` to any command for machine-readable output.

## Build from source

```bash
cargo test --workspace            # all tests (Rust 1.85+, a C compiler and perl for SQLCipher/OpenSSL)
cargo build --release -p twolibrary-cli
apps/macos/scripts/build-app.sh   # on macOS: app + DMG
pwsh apps/windows/build.ps1       # on Windows: app + MSI + CLI zip
cargo run --release -p twolibrary-app --example scale -- 50000
```

## Documents

[ARCHITECTURE](docs/ARCHITECTURE.md) · [COMPATIBILITY](docs/COMPATIBILITY.md)
· [USB_FORMATS](docs/USB_FORMATS.md) · [RECOVERY](docs/RECOVERY.md) ·
[SECURITY](SECURITY.md) · [UPSTREAM](docs/UPSTREAM.md) ·
[TEST_REPORT](docs/TEST_REPORT.md) · [CHANGELOG](CHANGELOG.md) ·
[THIRD_PARTY_NOTICES](THIRD_PARTY_NOTICES.md)

## Important

Direct database writes are unofficial; Algoriddim states that third-party
Media Library writes are not supported. Keep backups, use controlled
switching, and practise with a spare USB stick before a gig. TwoLibrary is not
affiliated with AlphaTheta, Pioneer DJ or Algoriddim.

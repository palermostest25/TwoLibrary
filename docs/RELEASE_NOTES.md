**TwoLibrary 0.1.1 (pre-release).**

Fixed in 0.1.1: the macOS app now opens its main window and shows a Dock icon
at launch (0.1.0 started silently as a menu-bar-only app). CI now launches the
app from the DMG and fails the build if it crashes or shows no window.

## Downloads

| File | For |
|---|---|
| `TwoLibrary-0.1.1-macos-arm64-x86_64.dmg` | macOS 13+ (Apple silicon and Intel). Menu-bar app; CLI inside at `TwoLibrary.app/Contents/Resources/bin/twolibrary`. Not Developer-ID signed: on macOS 15+ go to System Settings → Privacy & Security → **Open Anyway** after the first launch attempt (or run `xattr -dr com.apple.quarantine /Applications/TwoLibrary.app`). |
| `TwoLibrary-0.1.1-windows-x64.msi` | Windows 10/11 x64, per-user install, no admin rights. App with tray icon; CLI as `twolibrary-cli.exe` in the install folder. Unsigned: SmartScreen may ask you to confirm. |
| `twolibrary-cli-0.1.1-windows-x64.zip` | Windows command-line tool only. |
| `SHA256SUMS.txt`, `*.cdx.json` | Checksums and SBOM. |

## What works

- **USB: make a djay OneLibrary stick readable by older players (XDJ-RR).**
  Writes a legacy `export.pdb` next to the OneLibrary database, without
  copying audio or changing analysis files. Every write is staged, verified
  with an independent parser, backed up and recoverable. **Experimental: not
  yet tested on a physical XDJ-RR. Try a spare stick before a gig.**
- **Desktop:** reads rekordbox (`master.db`, plain or encrypted) and djay
  libraries; matches tracks; previews cue and playlist differences and
  conflicts; writes them (testing mode, below); exports a derived
  `rekordbox.xml`.

## Not yet

- **Desktop writes are in testing mode.** Cue and playlist writes into
  rekordbox and djay are switched on so you can test them, but no app build
  is validated yet. Nothing is written until you press "Write changes" (or
  run `twolibrary sync apply`, or enable auto-sync). Every write needs the
  target app closed and first makes a verified backup that
  `twolibrary recover` can restore. **Test on a copy of your library first.**
  Turn it off in Settings or with
  `twolibrary config set experimental-writes false`.
- You need the SQLCipher passphrases for encrypted databases; TwoLibrary does
  not ship vendor secrets.
- Direct dual-format USB export from the desktop libraries is not
  implemented.

Full details: `docs/TEST_REPORT.md`, `README.md`.

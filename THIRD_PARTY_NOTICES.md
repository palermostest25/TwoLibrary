# Third-party notices

TwoLibrary is MIT-licensed. It contains or links the following third-party
work. Exact versions of every Rust dependency are pinned in `Cargo.lock`; the
CI `supply-chain` job produces a CycloneDX SBOM and checks licences with
`cargo deny` (`deny.toml`).

## Code included in this repository

### baken-export — PDB writer (vendored, modified)
`crates/usb-device/src/pdb/` is copied from
<https://github.com/M-Igashi/baken>, commit
`7efa66085d209f9f44bd231ce63d05a2a88a8e18`, `crates/baken-export/src/pdb/`.
Changes: removed references to the rest of baken-export (layout root, My Tag
defaults) and fixture-based tests.

```
MIT License
Copyright (c) 2025 Jesse Pinkman (JPHFA)
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:
The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.
THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND.
```

### Test vectors (fixtures)
`fixtures/djay/tsaf_djay5_published.json` contains djay Pro 5 TSAF records
published in MIT-licensed test fixtures of chrisle/djay-connect (commit
`56fe8c66`, Copyright (c) 2025 Chris Le) and mathiassp/setlist-sync (commit
`7fa53459`, Copyright (c) 2026 Mathias Spiessens), as collected by
palermostest25/djaySync (MIT, commit `583e9bb5`). Used only as decoder test
vectors.

## Formats and knowledge (no code copied)
- TSAF grammar: payne0420/djay-pro-autohotcue (MIT) and palermostest25/djaySync
  docs (MIT); reimplemented in Rust in `crates/djay/src/tsaf.rs`.
- OneLibrary schema and SQLCipher parameters: v1vendi/onelibrary (MIT),
  `spec/ONELIBRARY.md`, `spec/schema.sql`.
- ANLZ layout: Deep-Symmetry/crate-digger (EPL-2.0) documentation and
  dylanljones/pyrekordbox (MIT); parser written from the documentation.
- rekordbox `master.db` table layout and update-sequence bookkeeping:
  dylanljones/pyrekordbox (MIT) test database and source.
- dylanljones/rbox is GPL-3.0 and was used as a reading reference only; no
  rbox code is included or linked.

## Linked libraries (selection)
- **rekordcrate** (MPL-2.0, <https://github.com/Holzhaus/rekordcrate>, commit
  `82a6077b`), used unmodified as the independent PDB reader. MPL-2.0 source
  is available from that repository.
- **SQLite** (public domain) and **SQLCipher** (BSD-3-Clause, Zetetic LLC),
  bundled through `libsqlite3-sys`.
- **OpenSSL** (Apache-2.0), vendored through `openssl-src` for SQLCipher.
- rusqlite, serde, serde_json, quick-xml, uuid, sha2, hex, notify, sysinfo,
  fs4, dirs, clap, tracing, time, plist, percent-encoding,
  unicode-normalization, binrw, fallible-iterator, thiserror, anyhow,
  tempfile — MIT and/or Apache-2.0.
- macOS app: Apple system frameworks and **Sparkle** (MIT,
  <https://github.com/sparkle-project/Sparkle>) for updates, embedded as
  `Contents/Frameworks/Sparkle.framework`.
- Windows app: Microsoft.WindowsAppSDK (MIT), H.NotifyIcon.WinUI (MIT),
  System.Security.Cryptography.ProtectedData (MIT).

TwoLibrary is not affiliated with AlphaTheta, Pioneer DJ or Algoriddim.
rekordbox, djay, OneLibrary and Device Library are trademarks of their owners.
The project name has not been checked for trademark availability.

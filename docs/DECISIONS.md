# Decisions

1. **Rust core, native shells (SwiftUI, WinUI 3), C ABI with JSON.** One
   entry point (`tl_call`) keeps the ABI small and versioned; both shells use
   the same orchestration crate as the CLI.
2. **MIT licence; no GPL linking.** rbox (GPL-3.0) is a reading reference
   only. rekordcrate (MPL-2.0) is linked unmodified for verification.
3. **Vendored baken PDB writer instead of depending on `baken-export`.** The
   crate embeds the OneLibrary passphrase and brings audio and image codecs.
   The `pdb` module is self-contained and MIT.
4. **No vendor passphrases in the binary.** Users supply them (keychain,
   DPAPI, key file or environment variable). This costs convenience, but
   matches the handoff's "never redistribute vendor DB secrets".
5. **One SQLite: bundled SQLCipher.** Plain and encrypted databases go through
   the same library. Snapshots of the user's live desktop databases use a
   read-only read transaction; USB databases are copied privately first so
   the stick is never opened by SQLite.
6. **Baselines per side in native form.** Change detection compares a side
   with its own previous state exactly. Cross-app tolerance (1 ms) is used
   only for "are these equivalent?".
7. **Writes are implemented but gated by an exact-match registry with no
   entries.** A write that has not been validated on a real app build is
   worse than no write. The registry has no wildcard and no runtime override;
   a `test-hooks` cargo feature, used only by integration tests, lets
   synthetic libraries report a version.
8. **Conflict resolution rebases the baseline** instead of writing directly,
   so resolved values go through the same gated, journalled write path.
9. **USB conversion writes only the legacy databases.** ANLZ files are reused
   and never patched; legacy cue side-cars are not implemented.
10. **Cross-app writes are not atomic.** Each side commits independently;
    failed sides keep their old baseline and are retried from fresh
    snapshots, never by replay.

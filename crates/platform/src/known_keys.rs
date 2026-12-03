//! Default SQLCipher passphrases for the Pioneer database formats, as
//! published by the reverse-engineering community (pyrekordbox,
//! v1vendi/onelibrary). They are the same for every installation, so
//! TwoLibrary uses them by default. A user-supplied passphrase (settings,
//! keychain or environment) always takes precedence, so a future rotation can
//! be handled without a new release.

/// rekordbox 6/7 `master.db`.
pub const REKORDBOX_MASTER_DB: &str =
    "402fd482c38817c35ffa8ffb8c7d93143b749e7d315df7a81732a1ff43608497";

/// OneLibrary / Device Library Plus `exportLibrary.db` on USB media.
pub const ONELIBRARY_EXPORT_DB: &str =
    "r8gddnr4k847830ar6cqzbkk0el6qytmb3trbbx805jm74vez64i5o8fnrqryqls";

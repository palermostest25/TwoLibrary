# Security

## Threat model and guarantees

- **No network.** TwoLibrary makes no network requests. Sync is local.
- **No vendor secrets.** SQLCipher passphrases for rekordbox `master.db` and
  OneLibrary are supplied by the user and stored in the macOS keychain,
  protected with Windows DPAPI, or in an owner-only key file
  (`<data>/keys/`). `Passphrase` values are never printed or logged.
- **Least privilege.** No administrator rights, no services, no kernel or
  process injection, no patching of vendor binaries. The Windows MSI installs
  per user.
- **Vendor data.** Reads are read-only; writes are capability-gated and
  journalled (see `docs/ARCHITECTURE.md`). TwoLibrary never adds tables or
  triggers to vendor databases.
- **Untrusted input.** Database records, ANLZ files, TSAF blobs and USB paths
  are treated as untrusted. Parsers are bounded (sizes, depth, counts), reject
  unknown structures, and are fuzzed with mutated inputs in tests. Paths read
  from a stick are checked for traversal, absolute or drive components and
  symlink escapes before use.
- **Privacy.** TwoLibrary's own database stores ids, digests, normalised
  paths and cue/playlist baselines, but no audio and no credentials. Logs go
  to stderr; there is no telemetry.

## Reporting

Please open a private security advisory on the repository, or an issue
without exploit details asking for a contact.

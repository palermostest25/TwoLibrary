# Compatibility registry

`registry.json` is compiled into every TwoLibrary build. A desktop write
capability is enabled only for an entry that matches the application, exact
version, build, platform and schema fingerprint reported by `twolibrary doctor`.
Entries need evidence from the real-app validation procedure in
`docs/COMPATIBILITY.md`. Wildcards are rejected when the registry is parsed.

**Current state: no entries. Every desktop write is disabled.** Nothing has been
validated against a real rekordbox 7 or djay Pro 6 installation yet.

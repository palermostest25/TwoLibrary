# Recovery

## Desktop libraries

Every write is preceded by a byte-exact backup of the database file set in
`<data>/backups/<app>/<timestamp>-<plan>/`, integrity-checked. A journal in
`<data>/journal/` records the pre-state digest, then (after `COMMIT`) the
post-state digest. It is removed after verification.

On the next run, or with `twolibrary recover --side <app>`:

| Live database equals | Outcome |
|---|---|
| post-state | completed; journal removed |
| pre-state | not applied; journal removed |
| neither | **uncertain**: all writes to that library stay blocked |

To restore after an uncertain write, quit the app and run
`twolibrary recover --side djay --restore --yes`. The backup's hashes are
checked, the current files are saved to `pre-restore/` first, and the backup
is put in place. Nothing is ever restored automatically.

`<data>` is `~/Library/Application Support/TwoLibrary` on macOS and
`%LOCALAPPDATA%\TwoLibrary` on Windows.

## USB sticks

A conversion keeps the old `export.pdb` usable until the staged, verified
replacement is renamed into place, and backs up replaced files in
`PIONEER/rekordbox/.twolibrary-backup/<date>-<plan>/`. If the stick is
removed or power fails:

```
twolibrary usb recover --volume /Volumes/USB
```

| Stick state | Outcome |
|---|---|
| no journal | nothing to do |
| new files in place | completed (manifest written) |
| old files in place | rolled back (staging removed) |
| anything else | **uncertain**: planning is refused; restore with `--restore-backup --yes` |

Tested by stopping the write after staging, after the journal, between the two
renames and after the renames (`crates/usb/tests/conversion.rs`).

## Uninstall

Uninstalling the app keeps `<data>` (state, backups, keys). Delete that
folder manually to remove everything.

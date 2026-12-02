//! `rb_dump <master.db>`; passphrase from TWOLIBRARY_REKORDBOX_KEY when encrypted.
fn main() {
    let p = std::path::PathBuf::from(std::env::args().nth(1).expect("path"));
    let key = twolibrary_rekordbox::key_for(&p, None).expect("key");
    match twolibrary_rekordbox::read_library(&p, key.as_ref()) {
        Ok(s) => println!(
            "tracks {} cues {} playlists {} warnings {:?}\nfirst track {:?}\nplaylists {:?}",
            s.tracks.len(),
            s.cues.values().map(|v| v.len()).sum::<usize>(),
            s.playlists.len(),
            s.warnings,
            s.tracks.values().next(),
            s.playlists
                .values()
                .map(|p| (&p.name, p.kind, p.read_only_reason.clone()))
                .collect::<Vec<_>>()
        ),
        Err(e) => println!("ERROR {e}"),
    }
}

//! `ol_dump <stick-root>` with the passphrase in TWOLIBRARY_ONELIBRARY_KEY.
fn main() {
    let root = std::env::args().nth(1).expect("stick root");
    let key = std::env::var("TWOLIBRARY_ONELIBRARY_KEY").expect("TWOLIBRARY_ONELIBRARY_KEY");
    match twolibrary_usb_onelibrary::read(
        std::path::Path::new(&root),
        &twolibrary_platform::sqlite::Passphrase(key),
    ) {
        Ok(l) => println!("{}", serde_json::to_string_pretty(&l).unwrap()),
        Err(e) => println!("ERROR: {e}"),
    }
}

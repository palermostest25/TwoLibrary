//! Print what the strict ANLZ reader sees in a file: `anlz_dump <file>...`.
fn main() {
    for p in std::env::args().skip(1) {
        let data = std::fs::read(&p).expect("read");
        match twolibrary_usb_device::anlz::parse(&data) {
            Ok(a) => println!("{p}\n{}", serde_json::to_string_pretty(&a).unwrap()),
            Err(e) => println!("{p}: ERROR {e}"),
        }
    }
}

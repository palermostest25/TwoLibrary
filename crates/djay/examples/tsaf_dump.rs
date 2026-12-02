fn main() {
    let j: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(std::env::args().nth(1).unwrap()).unwrap())
            .unwrap();
    for b in j["blobs"].as_array().unwrap() {
        let bytes = hex::decode(b["hex"].as_str().unwrap()).unwrap();
        println!(
            "{}: {:?}\n",
            b["collection"],
            twolibrary_djay::tsaf::decode(&bytes).map(|d| d.root)
        );
    }
}

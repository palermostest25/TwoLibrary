//! The CLI end to end on a synthetic stick: inspect, dry-run, apply, verify,
//! no-op rerun, and safe failures.

use std::process::Command;
use twolibrary_usb::testkit::{make_onelibrary_stick, StickSpec, TEST_PASSPHRASE};

fn run(home: &std::path::Path, args: &[&str]) -> (i32, serde_json::Value) {
    let out = Command::new(env!("CARGO_BIN_EXE_twolibrary"))
        .args(["--json"])
        .args(args)
        .env("TWOLIBRARY_HOME", home)
        .env("TWOLIBRARY_ONELIBRARY_KEY", TEST_PASSPHRASE)
        .output()
        .unwrap();
    let v = serde_json::from_slice(&out.stdout).unwrap_or(serde_json::Value::Null);
    (out.status.code().unwrap_or(-1), v)
}

#[test]
fn usb_round_trip_via_cli() {
    let stick = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    make_onelibrary_stick(stick.path(), &StickSpec::default()).unwrap();
    let vol = stick.path().to_str().unwrap();
    let (c, v) = run(home.path(), &["usb", "inspect", "--volume", vol]);
    assert_eq!(c, 0);
    assert_eq!(v["onelibrary"]["tracks"], 4);
    let (c, v) = run(home.path(), &["usb", "plan", "--volume", vol]);
    assert_eq!(c, 0, "{v}");
    assert_eq!(v["action"], "write");
    assert!(
        !stick.path().join("PIONEER/rekordbox/export.pdb").exists(),
        "planning never writes"
    );
    let id = v["plan_id"].as_str().unwrap().to_string();
    let (c, v) = run(home.path(), &["usb", "apply", "--plan", &id]);
    assert_eq!(c, 0, "{v}");
    assert_eq!(v["verified_tracks"], 4);
    let (c, v) = run(home.path(), &["usb", "verify", "--volume", vol]);
    assert_eq!(c, 0, "{v}");
    let (_, v) = run(home.path(), &["usb", "plan", "--volume", vol]);
    assert_eq!(v["action"], "up_to_date");
    let (c, _) = run(home.path(), &["usb", "apply", "--plan", "0000000000000000"]);
    assert_ne!(c, 0);
    let (_, v) = run(home.path(), &["journal"]);
    assert!(v
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["kind"] == "usb.apply"));
}

#[test]
fn performance_lock_blocks_usb_and_doctor_runs() {
    let stick = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    make_onelibrary_stick(stick.path(), &StickSpec::default()).unwrap();
    let (c, _) = run(home.path(), &["config", "set", "performance-lock", "true"]);
    assert_eq!(c, 0);
    let (c, v) = run(
        home.path(),
        &["usb", "plan", "--volume", stick.path().to_str().unwrap()],
    );
    assert_eq!(c, 3, "{v}");
    let (c, v) = run(home.path(), &["doctor"]);
    assert_eq!(c, 0);
    assert_eq!(v["registry_entries"], 0);
    let (c, _) = run(home.path(), &["sync", "plan"]);
    assert_eq!(c, 2, "no libraries configured is a configuration error");
}

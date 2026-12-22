//! A new Rust plugin builds with nothing but Rust: no checkout of this repository, no network.

use std::{fs, path::Path, process::Command};

#[test]
fn a_new_rust_plugin_brings_its_own_sdk() {
    let targets = Command::new("rustup").args(["target", "list", "--installed"]).output();
    if !targets.is_ok_and(|list| String::from_utf8_lossy(&list.stdout).contains("wasm32-unknown-unknown")) {
        eprintln!("skipped: this Rust has no Wasm target");
        return;
    }
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("new-plugin");
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).expect("the folder can be made");
    let paisley = |arguments: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_paisley"));
        let output = command.args(arguments).current_dir(&folder).env("CARGO_NET_OFFLINE", "true").output();
        let output = output.expect("paisley starts");
        assert!(output.status.success(), "{output:?}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    paisley(&["new", "no-ads", "--rust"]);
    paisley(&["build", "no-ads"]);
    assert!(paisley(&["check", "no-ads/plugin.wasm"]).starts_with("No ads\n"));
    let manifest = fs::read_to_string(folder.join("no-ads/Cargo.toml")).expect("it has one");
    assert!(!manifest.contains(env!("CARGO_MANIFEST_DIR")), "{manifest}");
}

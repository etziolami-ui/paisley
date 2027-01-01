//! Plugins on a real Tab.: set `PAISLEY_TEST_TAB` to its program to run these. Without it they pass without checking.

use std::process::Command;

fn tab() -> Option<String> {
    std::env::var("PAISLEY_TEST_TAB").ok().filter(|tab| !tab.is_empty())
}

#[test]
fn tab_runs_plugins_like_every_other_engine() {
    let Some(tab) = tab() else { return };
    let output = Command::new(env!("CARGO_BIN_EXE_paisley"))
        .args(["check-engine", "--tab", &tab])
        .output()
        .expect("paisley starts");
    let printed = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{printed}{}", String::from_utf8_lossy(&output.stderr));
}

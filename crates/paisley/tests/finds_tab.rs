//! Without `--engine`, plugins run on the Tab. that is installed, if it can run them.
#![cfg(unix)]

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

/// A home folder with a program called `kingmaker` that answers Paisley's question the way a Tab. would: `typeof` of a
/// global that was just deleted. `None` for no program at all.
fn home(name: &str, deleted_global_is: Option<&str>) -> PathBuf {
    let home = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&home);
    let programs = home.join(".local/bin");
    fs::create_dir_all(&programs).expect("the folder can be made");
    if let Some(kind) = deleted_global_is {
        let tab = programs.join("kingmaker");
        let script = format!(
            r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"id":1,'*) echo '{{"jsonrpc":"2.0","id":1,"result":{{}}}}' ;;
    *'"id":2,'*) echo '{{"jsonrpc":"2.0","id":2,"result":{{"content":[{{"type":"text","text":"{{}}"}}]}}}}' ;;
    *'"id":3,'*) echo '{{"jsonrpc":"2.0","id":3,"result":{{"content":[{{"type":"text","text":"{{\"ok\":true,\"value\":\"{kind}\"}}"}}]}}}}' ;;
  esac
done
"#
        );
        fs::write(&tab, script).expect("it can be written");
        fs::set_permissions(&tab, fs::Permissions::from_mode(0o755)).expect("it can be made a program");
    }
    home
}

fn sidecar(home: &Path) -> Output {
    let mut paisley = Command::new(env!("CARGO_BIN_EXE_paisley"));
    paisley.arg("sidecar").env_clear().env("HOME", home).stdin(Stdio::null());
    paisley.output().expect("paisley starts")
}

#[test]
fn an_installed_tab_is_used() {
    let output = sidecar(&home("new", Some("undefined")));
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn a_newer_tab_is_found_behind_an_old_one() {
    let old = home("behind-old", Some("function"));
    let new = home("behind-new", Some("undefined"));
    let mut paisley = Command::new(env!("CARGO_BIN_EXE_paisley"));
    paisley.arg("sidecar").env_clear().env("HOME", new).stdin(Stdio::null());
    let path = std::env::join_paths([old.join(".local/bin"), "/bin".into(), "/usr/bin".into()]).expect("a path");
    assert!(paisley.env("PATH", path).status().expect("paisley starts").success());
}

#[test]
fn an_old_tab_is_not_used() {
    let output = sidecar(&home("old", Some("function")));
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("too old to run plugins"), "{output:?}");
}

#[test]
fn a_missing_tab_says_where_to_get_it() {
    let output = sidecar(&home("none", None));
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("https://gettab.dev"), "{output:?}");
}

#[test]
fn a_broken_tab_is_not_called_old() {
    let home = home("broken", Some(""));
    fs::write(home.join(".local/bin/kingmaker"), "not a program").expect("it can be written");
    let output = sidecar(&home);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("couldn't be started"), "{output:?}");
}

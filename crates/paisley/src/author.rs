//! What a plugin author types: `new`, `build`, `check` and `test`.

use crate::{engine::Engine, pretend::Pretend};
use paisley_browser::{Limits, Manifest, State, StopReason};
use std::{
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const TYPES: &str = include_str!("../../../sdk/javascript/paisley.d.ts");
const TESTS: &str = include_str!("../../../templates/tests.txt");
const TYPESCRIPT: &[(&str, &str)] = &[
    ("plugin.ts", include_str!("../../../templates/typescript/plugin.ts")),
    ("tsconfig.json", include_str!("../../../templates/typescript/tsconfig.json")),
    ("paisley.d.ts", TYPES),
    ("tests.txt", TESTS),
];
const JAVASCRIPT: &[(&str, &str)] = &[
    ("plugin.js", include_str!("../../../templates/javascript/plugin.js")),
    ("jsconfig.json", include_str!("../../../templates/javascript/jsconfig.json")),
    ("paisley.d.ts", TYPES),
    ("tests.txt", TESTS),
];
const RUST: &[(&str, &str)] = &[
    ("Cargo.toml", include_str!("../../../templates/rust/Cargo.template.toml")),
    ("src/lib.rs", include_str!("../../../templates/rust/src/lib.rs")),
    ("tests.txt", TESTS),
    // The SDK, in the same folders as in this repository, so the paths inside it still work.
    ("paisley/LICENSE", include_str!("../../../LICENSE")),
    ("paisley/sdk/rust/Cargo.toml", include_str!("../../../sdk/rust/Cargo.toml")),
    ("paisley/sdk/rust/src/lib.rs", include_str!("../../../sdk/rust/src/lib.rs")),
    ("paisley/sdk/rust/src/generated.rs", include_str!("../../../sdk/rust/src/generated.rs")),
    ("paisley/crates/paisley-wire/Cargo.toml", include_str!("../../paisley-wire/Cargo.toml")),
    ("paisley/crates/paisley-wire/src/lib.rs", include_str!("../../paisley-wire/src/lib.rs")),
    ("paisley/crates/paisley-wire/src/generated.rs", include_str!("../../paisley-wire/src/generated.rs")),
];

pub fn new(arguments: &[OsString]) -> Result<(), String> {
    let mut files = TYPESCRIPT;
    let mut name = None;
    for argument in arguments {
        match argument.to_str() {
            Some("--ts") => files = TYPESCRIPT,
            Some("--js") => files = JAVASCRIPT,
            Some("--rust") => files = RUST,
            Some(text) if !text.starts_with('-') && name.is_none() => name = Some(text),
            _ => return Err(format!("`paisley new` doesn't know {argument:?}")),
        }
    }
    let name = name.ok_or("what should it be called? Try `paisley new no-ads`.")?;
    let plain = |ch: char| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-';
    if !name.starts_with(|ch: char| ch.is_ascii_lowercase()) || !name.chars().all(plain) {
        return Err("use small letters, digits and dashes for the name, such as no-ads".into());
    }
    // no-ads becomes "No ads" on the approval screen.
    let words = name.replace('-', " ");
    let shown = words[..1].to_uppercase() + &words[1..];

    let folder = Path::new(name);
    fs::create_dir(folder).map_err(|error| format!("{name}: {error}"))?;
    for (file, text) in files {
        let path = folder.join(file);
        let text = text.replace("{{NAME}}", &shown).replace("{{CRATE}}", name);
        fs::create_dir_all(path.parent().expect("it is inside the folder")).map_err(|error| error.to_string())?;
        fs::write(&path, text).map_err(|error| format!("{}: {error}", path.display()))?;
    }
    println!("Made {name}/{}. Next:\n\n  cd {name}\n  paisley test", files[0].0.replace("Cargo.toml", "src/lib.rs"));
    Ok(())
}

pub fn build(arguments: &[OsString]) -> Result<(), String> {
    let folder = PathBuf::from(arguments.first().cloned().unwrap_or(".".into()));
    let file = build_rust(&folder)?;
    let size = fs::metadata(&file).map_err(|error| error.to_string())?.len();
    println!("Made {} ({} KB)", file.display(), size.div_ceil(1024));
    Ok(())
}

pub fn check(arguments: &[OsString]) -> Result<(), String> {
    let plugin = Plugin::find(arguments.first())?;
    println!("{}", plugin.manifest.name);
    for need in &plugin.manifest.needs {
        println!("  wants to {}", explain(need));
    }
    if plugin.manifest.needs.is_empty() {
        println!("  doesn't ask for anything");
    }
    Ok(())
}

/// A permission in the words a person reads before saying yes.
fn explain(need: &str) -> &str {
    match need {
        "requests:block" => "stop addresses of its choice from loading",
        _ => need,
    }
}

pub fn test(arguments: &[OsString], engine: &Engine) -> Result<(), String> {
    let is_address = |argument: &OsString| argument.to_str().is_some_and(|text| text.contains("://"));
    let (addresses, plugins): (Vec<_>, Vec<_>) = arguments.iter().partition(|argument| is_address(argument));
    if plugins.len() > 1 {
        return Err("test one plugin at a time".into());
    }
    let plugin = Plugin::find(plugins.first().copied())?;
    let browser = Pretend::launch(engine, Limits { memory_bytes: 256 << 20, turn_millis: 5_000 })?;
    let id = browser.install(&plugin.file_name, &plugin.source).map_err(|error| error.to_string())?;
    let state = browser.wait(id, Duration::from_secs(20));
    for line in browser.lines(id) {
        println!("  {line}");
    }
    match state {
        Some(State::Finished) => println!("{} is on.\n", plugin.manifest.name),
        Some(State::Off(StopReason::Threw, _)) => {
            return Err(format!("{} stopped with an error.", plugin.manifest.name))
        }
        Some(State::Off(..)) => return Err(format!("{} was switched off.", plugin.manifest.name)),
        _ => return Err(format!("{} is still running after 20 seconds.", plugin.manifest.name)),
    }

    let shown = |blocked| if blocked { "blocked" } else { "allowed" };
    if !addresses.is_empty() {
        for address in addresses.iter().filter_map(|address| address.to_str()) {
            println!("{}  {address}", shown(browser.blocked_by(address).is_some()));
        }
        return Ok(());
    }
    let Some(tests) = plugin.tests else {
        println!("There is no tests.txt, so nothing was checked.");
        return Ok(());
    };
    let mut wrong = 0;
    let mut right = 0;
    for (number, line) in tests.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (expected, address) = match line.split_once(char::is_whitespace) {
            Some((expected @ ("blocked" | "allowed"), address)) => (expected, address.trim()),
            _ => {
                return Err(format!(
                    "tests.txt line {}: start with `blocked` or `allowed`, then an address",
                    number + 1
                ))
            }
        };
        let actual = shown(browser.blocked_by(address).is_some());
        if actual == expected {
            right += 1;
        } else {
            wrong += 1;
            println!("WRONG  {address}\n       should be {expected}, but it is {actual}");
        }
    }
    println!("{right} right, {wrong} wrong");
    if wrong > 0 {
        return Err("tests.txt doesn't match what the plugin does.".into());
    }
    Ok(())
}

struct Plugin {
    file_name: String,
    source: Vec<u8>,
    manifest: Manifest,
    tests: Option<String>,
}

impl Plugin {
    /// A file, or the plugin in a folder. A Rust folder is built first.
    fn find(argument: Option<&OsString>) -> Result<Plugin, String> {
        let given = PathBuf::from(argument.cloned().unwrap_or(".".into()));
        let path = if !given.is_dir() {
            given
        } else if given.join("Cargo.toml").exists() {
            build_rust(&given)?
        } else {
            let files = ["plugin.ts", "plugin.js", "plugin.wasm"].map(|file| given.join(file));
            files.into_iter().find(|file| file.exists()).ok_or("there is no plugin here. Try `paisley new no-ads`.")?
        };
        let source = fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        let file_name = path.file_name().and_then(|name| name.to_str()).ok_or("the file needs a name")?.to_owned();
        let manifest = Manifest::read(&file_name, &source).map_err(|why| format!("{file_name}: {why}"))?;
        // Next to the plugin, or one folder up so several versions can share one.
        let folder = path.canonicalize().ok().and_then(|path| path.parent().map(Path::to_owned)).unwrap_or_default();
        let tests = [folder.join("tests.txt"), folder.join("../tests.txt")];
        let tests = tests.iter().find_map(|file| fs::read_to_string(file).ok());
        Ok(Plugin { file_name, source, manifest, tests })
    }
}

const TARGET: &str = "wasm32-unknown-unknown";

/// Runs cargo and puts the result in `plugin.wasm`.
fn build_rust(folder: &Path) -> Result<PathBuf, String> {
    add_wasm_target(folder);
    let cargo = env::var_os("CARGO").unwrap_or("cargo".into());
    let mut command = Command::new(cargo);
    command.args(["build", "--quiet", "--release", "--target", TARGET, "--target-dir", "target"]).current_dir(folder);
    let status = command.status().map_err(|error| {
        format!(
            "a Rust plugin is built with cargo, which couldn't be started ({error}). Get Rust from https://rustup.rs."
        )
    })?;
    if !status.success() {
        return Err(format!("the plugin didn't build. If Rust can't find `core`, it needs its {TARGET} target."));
    }
    let output = folder.join("target").join(TARGET).join("release");
    let files = fs::read_dir(&output).map_err(|error| format!("{}: {error}", output.display()))?;
    let mut modules =
        files.flatten().map(|file| file.path()).filter(|path| path.extension().is_some_and(|end| end == "wasm"));
    let (Some(module), None) = (modules.next(), modules.next()) else {
        return Err(format!("expected one .wasm file in {}", output.display()));
    };
    let plugin = folder.join("plugin.wasm");
    fs::copy(module, &plugin).map_err(|error| format!("{}: {error}", plugin.display()))?;
    Ok(plugin)
}

/// Rust comes without its Wasm target. When rustup looks after this Rust, it can add it. Otherwise cargo will complain.
fn add_wasm_target(folder: &Path) {
    let installed = Command::new("rustup").args(["target", "list", "--installed"]).current_dir(folder).output();
    let missing = |list: &[u8]| !String::from_utf8_lossy(list).lines().any(|line| line == TARGET);
    if installed.is_ok_and(|output| output.status.success() && missing(&output.stdout)) {
        println!("Adding Rust's Wasm target, which it needs once.");
        let _ = Command::new("rustup").args(["target", "add", TARGET]).current_dir(folder).status();
    }
}

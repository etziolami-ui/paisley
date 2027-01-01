//! The `paisley` program: what a browser starts, and what a plugin author types.

mod author;
mod engine;
mod pretend;
mod sidecar;
mod tab;

use std::{env, ffi::OsString, process::ExitCode};

const HELP: &str = "\
Make a plugin:
  paisley new NAME              start one in TypeScript
  paisley new NAME --js         ... in JavaScript
  paisley new NAME --rust       ... in Rust, which becomes Wasm
  paisley build [PLUGIN]        turn a Rust plugin into plugin.wasm
  paisley check [PLUGIN]        what a person would be asked to approve
  paisley test [PLUGIN]         run it in a pretend browser and check tests.txt
  paisley test [PLUGIN] URL...  ... or say what happens to these addresses

PLUGIN is a file or a folder. Without one, it is this folder.

Make a browser or an engine:
  paisley sidecar               what a browser starts
  paisley check-engine          does an engine run plugins the way every other one does?

Plugins run on Tab., the browser from https://gettab.dev, 0.1.3260 or newer. To use a Tab.
that isn't on your PATH, give its program with --tab. To use another engine, give its
program with --engine or in PAISLEY_ENGINE.
";

fn main() -> ExitCode {
    let mut arguments: Vec<OsString> = env::args_os().skip(1).collect();
    let picked = match engine::take(&mut arguments) {
        Ok(picked) => picked,
        Err(message) => return fail(&message),
    };
    // Only looked for by the commands that run a plugin.
    let engine = || picked.map_or_else(engine::find_tab, Ok);
    let command = arguments.first().and_then(|command| command.to_str()).unwrap_or("help").to_owned();
    let rest = arguments.get(1..).unwrap_or_default();
    let result = match command.as_str() {
        "new" => author::new(rest),
        "build" => author::build(rest),
        "check" => author::check(rest),
        "test" => engine().and_then(|engine| author::test(rest, &engine)),
        "check-engine" => engine().and_then(|engine| pretend::check_engine(&engine)),
        "sidecar" => engine().and_then(|engine| sidecar::starter(&engine).map_err(|error| error.to_string())),
        "router" => engine().and_then(|engine| sidecar::router(&engine).map_err(|error| error.to_string())),
        // What the sidecar starts for each plugin when the engine is Tab.
        "tab-engine" => match rest.first() {
            Some(tab) => tab::engine(std::path::Path::new(tab)).map_err(|error| error.to_string()),
            None => Err("tab-engine needs the path of Tab.".into()),
        },
        "help" | "--help" | "-h" => {
            print!("{HELP}");
            Ok(())
        }
        _ => Err(format!("there is no command {command:?}. Try `paisley help`.")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => fail(&message),
    }
}

fn fail(message: &str) -> ExitCode {
    eprintln!("{message}");
    ExitCode::FAILURE
}

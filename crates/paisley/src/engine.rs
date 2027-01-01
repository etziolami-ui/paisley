//! Which program runs the plugins: Tab., unless someone picked another one.

use crate::tab;
use paisley_wire::ENGINE_FLAG;
use std::{
    env,
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::Command,
};

const GET_TAB: &str = if cfg!(windows) {
    "Get the newest one from https://gettab.dev, and put its folder on your PATH."
} else {
    "Get the newest one with:\n\n  curl -fsSL https://gettab.dev/install.sh | sh\n"
};

/// A program that runs one plugin each time it is started.
#[derive(Clone, Debug)]
pub enum Engine {
    /// An engine of its own, started with `--paisley-engine`.
    Program(PathBuf),
    /// Tab., which `paisley tab-engine` drives through its agent interface.
    Tab(PathBuf),
}

impl Engine {
    pub fn path(&self) -> &Path {
        match self {
            Engine::Program(path) | Engine::Tab(path) => path,
        }
    }

    /// The option that names this engine on another `paisley` command line.
    pub fn flag(&self) -> &'static str {
        match self {
            Engine::Program(_) => "--engine",
            Engine::Tab(_) => "--tab",
        }
    }

    /// The command that runs one plugin.
    pub fn command(&self) -> io::Result<Command> {
        Ok(match self {
            Engine::Program(path) => {
                let mut command = Command::new(path);
                command.arg(ENGINE_FLAG);
                command
            }
            Engine::Tab(path) => {
                let mut command = Command::new(env::current_exe()?);
                command.arg("tab-engine").arg(path);
                command
            }
        })
    }
}

/// The engine given with `--engine` (or `--tab`, how the sidecar hands Tab. on) or in `PAISLEY_ENGINE`.
pub fn take(arguments: &mut Vec<OsString>) -> Result<Option<Engine>, String> {
    for (flag, make) in [("--engine", Engine::Program as fn(PathBuf) -> Engine), ("--tab", Engine::Tab)] {
        let Some(at) = arguments.iter().position(|argument| argument == flag) else { continue };
        if at + 1 >= arguments.len() {
            return Err(format!("{flag} needs the path of an engine program"));
        }
        let engine = arguments.remove(at + 1);
        arguments.remove(at);
        return Ok(Some(make(engine.into())));
    }
    Ok(env::var_os("PAISLEY_ENGINE").map(|path| Engine::Program(path.into())))
}

/// The Tab. that is installed here. Its program is called `kingmaker`.
pub fn find_tab() -> Result<Engine, String> {
    let home = env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let path = env::var_os("PATH").unwrap_or_default();
    let program = format!("kingmaker{}", env::consts::EXE_SUFFIX);
    let mut places: Vec<PathBuf> = env::split_paths(&path).map(|folder| folder.join(&program)).collect();
    if cfg!(windows) {
        places.extend(env::split_paths(&path).map(|folder| folder.join("Tab.exe")));
    }
    // Where its installer puts it, in case that isn't on the path.
    places.push(home.join(".local/bin").join(&program));
    for applications in [Path::new("/Applications"), &home.join("Applications")] {
        places.push(applications.join("Tab.app/Contents/MacOS").join(&program));
    }
    // An old one can be first on the path while a newer one is somewhere else. The first one that is no use says why.
    let mut problem = format!("Plugins run on Tab., and it isn't installed here. {GET_TAB}");
    for (index, tab) in places.into_iter().filter(|place| place.is_file()).enumerate() {
        let why = match tab::can_run_plugins(&tab) {
            Ok(true) => return Ok(Engine::Tab(tab)),
            Ok(false) => format!("is too old to run plugins, which need Tab. 0.1.3260 or newer. {GET_TAB}"),
            Err(error) => format!("couldn't be started: {error}"),
        };
        if index == 0 {
            problem = format!("The Tab. at {} {why}", tab.display());
        }
    }
    Err(problem)
}

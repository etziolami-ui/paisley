//! Which program runs the plugins: Tab., unless someone picked another one.

use paisley_wire::ENGINE_FLAG;
use std::{
    env,
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const GET_TAB: &str = if cfg!(windows) {
    "Get the newest one from https://gettab.dev, and put its folder on your PATH."
} else {
    "Get the newest one with:\n\n  curl -fsSL https://gettab.dev/install.sh | sh\n"
};

/// The engine given with `--engine` or in `PAISLEY_ENGINE`.
pub fn take(arguments: &mut Vec<OsString>) -> Result<Option<PathBuf>, String> {
    let Some(flag) = arguments.iter().position(|argument| argument == "--engine") else {
        return Ok(env::var_os("PAISLEY_ENGINE").map(PathBuf::from));
    };
    if flag + 1 >= arguments.len() {
        return Err("--engine needs the path of an engine program".into());
    }
    let engine = arguments.remove(flag + 1);
    arguments.remove(flag);
    Ok(Some(engine.into()))
}

/// The Tab. that is installed here. Its program is called `kingmaker`.
pub fn find_tab() -> Result<PathBuf, String> {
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
        let why = match help(&tab) {
            Ok(help) if help.contains(ENGINE_FLAG) => return Ok(tab),
            Ok(_) => format!("is too old to run plugins. {GET_TAB}"),
            Err(error) => format!("couldn't be started: {error}"),
        };
        if index == 0 {
            problem = format!("The Tab. at {} {why}", tab.display());
        }
    }
    Err(problem)
}

/// Asked first, because an older Tab. would open a window instead of running a plugin.
fn help(tab: &Path) -> io::Result<String> {
    let help = Command::new(tab).arg("--help").stdin(Stdio::null()).stderr(Stdio::null()).output()?;
    Ok(String::from_utf8_lossy(&help.stdout).into_owned())
}

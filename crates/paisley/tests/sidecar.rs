//! The browser side and the sidecar together, with real processes and an engine that misbehaves on purpose.

use paisley_browser::{Browser, InstallError, Limits, Manifest, Paisley, PluginId, State, StopReason};
use std::{
    path::Path,
    process::Command,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
        Arc, Mutex,
    },
    thread::sleep,
    time::{Duration, Instant},
};

const LONG: Duration = Duration::from_secs(20);

/// One person's browser.
struct Person {
    says_yes: AtomicBool,
    asked: AtomicUsize,
    lines: Mutex<Vec<(PluginId, String)>>,
}

impl Browser for Person {
    fn approve(&self, _: &Manifest, _: &str, _: &[u8]) -> bool {
        self.asked.fetch_add(1, SeqCst);
        self.says_yes.load(SeqCst)
    }

    fn log(&self, plugin: PluginId, line: &str) {
        self.lines.lock().unwrap().push((plugin, line.into()));
    }
}

impl Person {
    fn lines(&self, id: PluginId) -> Vec<String> {
        let lines = self.lines.lock().unwrap();
        lines.iter().filter(|(plugin, _)| *plugin == id).map(|(_, line)| line.clone()).collect()
    }

    fn pid(&self, id: PluginId) -> u32 {
        let start = Instant::now();
        loop {
            let pid = self.lines(id).iter().rev().find_map(|line| line.strip_prefix("pid ")?.parse().ok());
            if let Some(pid) = pid {
                return pid;
            }
            assert!(start.elapsed() < LONG, "the plugin never started");
            sleep(Duration::from_millis(5));
        }
    }
}

fn browser_with(engine: &str) -> (Paisley, Arc<Person>) {
    let person = Arc::new(Person { says_yes: true.into(), asked: 0.into(), lines: Mutex::default() });
    let mut sidecar = Command::new(env!("CARGO_BIN_EXE_paisley"));
    sidecar.args(["sidecar", "--engine", engine]);
    let limits = Limits { memory_bytes: 64 << 20, turn_millis: 200 };
    (Paisley::launch(&mut sidecar, limits, person.clone()).unwrap(), person)
}

fn browser() -> (Paisley, Arc<Person>) {
    browser_with(env!("CARGO_BIN_EXE_fake-engine"))
}

const BLOCKER: &str = "needs: ['requests:block']";

fn install(paisley: &Paisley, needs: &str, script: &str) -> PluginId {
    let source = format!("export const plugin = {{ name: 'Test', {needs} }};\n{script}");
    paisley.install("plugin.js", source.as_bytes()).unwrap()
}

fn gone(pid: u32) -> bool {
    let start = Instant::now();
    while Path::new(&format!("/proc/{pid}")).exists() {
        if start.elapsed() > Duration::from_secs(5) {
            return false;
        }
        sleep(Duration::from_millis(5));
    }
    true
}

#[test]
fn each_person_has_their_own_plugins() {
    let (yours, _) = browser();
    let (garys, _) = browser();
    let id = install(&yours, BLOCKER, "block *://*.feed.example/*");
    assert_eq!(yours.wait(id, LONG), Some(State::Finished));
    assert_eq!(yours.blocked_by("https://any.feed.example/"), Some(id));
    assert_eq!(garys.blocked_by("https://any.feed.example/"), None);

    yours.remove(id);
    assert_eq!(yours.blocked_by("https://any.feed.example/"), None);
    assert_eq!(yours.state(id), None);
}

#[test]
fn nothing_happens_without_permission() {
    let (paisley, person) = browser();
    let id = install(&paisley, "needs: []", "block *://a.test/*");
    paisley.wait(id, LONG);
    assert!(person.lines(id)[0].starts_with("NotAllowed: "), "{:?}", person.lines(id));
    assert_eq!(paisley.blocked_by("https://a.test/"), None);

    person.says_yes.store(false, SeqCst);
    let source = "export const plugin = { name: 'No' };\npid";
    assert_eq!(paisley.install("plugin.js", source.as_bytes()), Err(InstallError::Refused));
    let asked = person.asked.load(SeqCst);
    assert!(matches!(paisley.install("plugin.js", b"let x"), Err(InstallError::BadPlugin(_))));
    assert_eq!(person.asked.load(SeqCst), asked, "nobody is asked about a file that isn't a plugin");
}

#[test]
fn odd_calls_are_refused() {
    let (paisley, person) = browser();
    let id = install(&paisley, BLOCKER, "call cookies.read\ngarbled-call\nblock nonsense\nblock *://a.test/*");
    assert_eq!(paisley.wait(id, LONG), Some(State::Finished));
    let codes: Vec<_> = person.lines(id).iter().map(|line| line.split(':').next().unwrap().to_owned()).collect();
    assert_eq!(codes, ["NotSupported", "BadArgument", "BadArgument", "ok"]);
}

#[test]
fn a_long_mistake_doesnt_cut_off_the_sidecar() {
    let (paisley, person) = browser();
    for (script, code) in [("long-pattern", "BadArgument"), ("long-name", "NotSupported")] {
        let id = install(&paisley, BLOCKER, &format!("{script}\nblock *://{script}.test/*"));
        assert_eq!(paisley.wait(id, LONG), Some(State::Finished), "{script}");
        let lines = person.lines(id);
        assert!(lines[0].starts_with(code) && lines[0].len() < 2_000, "{script}: {}", lines[0].len());
        assert_eq!(lines[1], "ok", "{script}");
    }
}

#[test]
fn a_message_too_big_to_pass_on_ends_only_its_plugin() {
    let (paisley, person) = browser();
    let other = install(&paisley, BLOCKER, "pid\nwait");
    let pid = person.pid(other);
    for script in ["full-call", "full-error"] {
        let id = install(&paisley, BLOCKER, script);
        let state = paisley.wait(id, LONG);
        assert!(
            matches!(&state, Some(State::Off(StopReason::Threw, why)) if why.len() <= 64 << 10),
            "{script}: {:.200}",
            format!("{state:?}")
        );
    }
    assert_eq!(paisley.state(other), Some(State::Running));
    assert_eq!(person.lines(other), [format!("pid {pid}")], "the router didn't have to start again");
}

#[test]
fn a_plugin_that_breaks_gets_one_more_try() {
    let (paisley, person) = browser();
    for (script, reason) in [
        ("crash", StopReason::Crashed),
        ("hog", StopReason::OutOfMemory),
        ("hang", StopReason::TooSlow),
        ("garbage", StopReason::Crashed),
        ("huge", StopReason::Crashed),
        ("flood", StopReason::TooSlow),
    ] {
        let id = install(&paisley, BLOCKER, &format!("pid\nblock *://{script}.test/*\n{script}"));
        let state = paisley.wait(id, LONG);
        assert!(matches!(&state, Some(State::Off(actual, _)) if *actual == reason), "{script}: {state:?}");
        assert_eq!(person.lines(id).iter().filter(|line| line.starts_with("pid")).count(), 2, "{script}");
        assert!(gone(person.pid(id)), "{script}");
        assert_eq!(paisley.blocked_by(&format!("https://{script}.test/")), Some(id), "its rules stay in force");
    }
    let id = install(&paisley, BLOCKER, "block *://after.test/*");
    assert_eq!(paisley.wait(id, LONG), Some(State::Finished), "the others keep working");
}

#[test]
fn processes_dont_outlive_their_plugin() {
    let (paisley, person) = browser();
    let done = install(&paisley, BLOCKER, "pid\nfinish-and-stay");
    assert_eq!(paisley.wait(done, LONG), Some(State::Finished));
    assert!(gone(person.pid(done)));

    let removed = install(&paisley, BLOCKER, "pid\nwait");
    let pid = person.pid(removed);
    paisley.remove(removed);
    assert!(gone(pid));

    let left = install(&paisley, BLOCKER, "pid\nwait");
    let pid = person.pid(left);
    drop(paisley);
    assert!(gone(pid));
}

#[test]
fn a_plugin_learns_nothing_from_its_environment() {
    let (paisley, person) = browser();
    let id = install(&paisley, BLOCKER, "environment");
    paisley.wait(id, LONG);
    assert_eq!(person.lines(id), ["0 variables"]);
}

#[test]
fn a_missing_engine_is_reported() {
    let (paisley, _) = browser_with("/no/such/engine");
    let id = install(&paisley, BLOCKER, "pid");
    let state = paisley.wait(id, LONG);
    assert!(
        matches!(&state, Some(State::Off(StopReason::Crashed, why)) if why.contains("/no/such/engine")),
        "{state:?}"
    );
}

/// The process IDs of a process's children.
#[cfg(target_os = "linux")]
fn children(parent: u32) -> Vec<u32> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir("/proc").unwrap().flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else { continue };
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        let fields = stat.rsplit(") ").next().unwrap_or_default();
        if fields.split(' ').nth(1).and_then(|field| field.parse().ok()) == Some(parent) {
            found.push(pid);
        }
    }
    found
}

#[cfg(target_os = "linux")]
fn kill(pid: u32) {
    assert!(Command::new("kill").args(["-9", &pid.to_string()]).status().unwrap().success());
}

#[test]
#[cfg(target_os = "linux")]
fn the_browser_survives_losing_the_sidecar() {
    let (paisley, person) = browser();
    let done = install(&paisley, BLOCKER, "block *://done.test/*");
    paisley.wait(done, LONG);
    let running = install(&paisley, BLOCKER, "block *://running.test/*\npid\nwait");
    let first = person.pid(running);

    // The router dies. The starter brings it back, and the plugin that was running runs again.
    let starter = paisley.sidecar_pid();
    kill(children(starter)[0]);
    assert!(gone(first));
    let start = Instant::now();
    while person.pid(running) == first {
        assert!(start.elapsed() < LONG, "the plugin wasn't started again");
        sleep(Duration::from_millis(5));
    }
    assert_eq!(paisley.state(running), Some(State::Running));
    assert_eq!(paisley.blocked_by("https://done.test/"), Some(done));
    let next = install(&paisley, BLOCKER, "block *://next.test/*");
    assert_eq!(paisley.wait(next, LONG), Some(State::Finished));

    // The starter dies too. That is the end of running plugins, but not of their rules.
    kill(starter);
    assert!(matches!(paisley.wait(running, LONG), Some(State::Off(StopReason::Crashed, _))));
    for (host, id) in [("done", done), ("running", running), ("next", next)] {
        assert_eq!(paisley.blocked_by(&format!("https://{host}.test/")), Some(id));
    }
    let source = "export const plugin = { name: 'Late' };\n";
    assert_eq!(paisley.install("plugin.js", source.as_bytes()), Err(InstallError::NoSidecar));
}

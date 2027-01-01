//! What a browser links to run Paisley plugins.
//!
//! A browser implements [`Browser`], calls [`Paisley::launch`] once, and asks [`Paisley::blocked_by`] before each
//! request and each redirect. This crate decides what a plugin may do. The sidecar only carries messages.
//!
//! ```no_run
//! use paisley_browser::{Browser, Limits, Manifest, Paisley};
//! use std::{process::Command, sync::Arc};
//!
//! struct MyBrowser;
//!
//! impl Browser for MyBrowser {
//!     fn approve(&self, plugin: &Manifest, file_name: &str, source: &[u8]) -> bool {
//!         // Show your own window with the name, what it needs and its source. Only a person may say yes.
//!         false
//!     }
//! }
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! // Once, before your browser locks its own sandbox.
//! let mut sidecar = Command::new("paisley");
//! sidecar.args(["sidecar", "--engine", "my-engine"]);
//! let limits = Limits { memory_bytes: 256 << 20, turn_millis: 5_000 };
//! let paisley = Paisley::launch(&mut sidecar, limits, Arc::new(MyBrowser))?;
//!
//! // When someone adds a plugin.
//! let plugin = paisley.install("plugin.ts", &std::fs::read("plugin.ts")?)?;
//!
//! // Before every request, and again for every redirect.
//! if paisley.blocked_by("https://example.com/").is_some() {
//!     // Don't send it.
//! }
//!
//! // When they take it out again.
//! paisley.remove(plugin);
//! # Ok(())
//! # }
//! ```
//!
//! INDEX (find a section with `grep tag:NAME`)
//!   tag:BROWSER   the trait a browser implements
//!   tag:PAISLEY   launching, installing, removing, asking about requests
//!   tag:MESSAGES  what the sidecar says and how it is answered
//!   tag:CALLS     permission checks, and what each call does

mod manifest;
mod patterns;

pub use manifest::Manifest;
pub use paisley_wire::{Limits, StopReason};
pub use patterns::RULE_LIMIT;

use paisley_wire::{
    receive, send, Call, Error, ErrorCode, Hello, PluginCall, Reply, Start, ToBrowser, ToSidecar, CALLS, VERSION,
};
use patterns::{short, Pattern, Rules, TooMany};
use std::{
    collections::BTreeMap,
    fmt, io,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{Arc, Condvar, Mutex, MutexGuard, RwLock},
    thread,
    time::{Duration, Instant},
};

// ==========================================================================================
// --- BROWSER --- tag:BROWSER
// ==========================================================================================

/// The largest plugin file.
const SOURCE_LIMIT: usize = 8 << 20;

/// A plugin's number. The browser picks it, and it is never reused.
pub type PluginId = u32;

pub trait Browser: Send + Sync + 'static {
    /// Ask a person, in the browser's own window. Return `true` only when they pressed the button themselves.
    ///
    /// Runs on the thread that called [`Paisley::install`], and may block until they decide.
    fn approve(&self, plugin: &Manifest, file_name: &str, source: &[u8]) -> bool;

    /// A line the plugin printed, or why it stopped.
    fn log(&self, _plugin: PluginId, _line: &str) {}

    fn changed(&self, _plugin: PluginId, _state: &State) {}
}

/// How a plugin is doing. Rules it added stay in force in every state, until it is removed.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Running,
    /// It ran to the end. A plugin that only sets rules spends its life here and uses no memory.
    Finished,
    /// Switched off, and why.
    Off(StopReason, String),
}

#[derive(Debug, PartialEq)]
pub enum InstallError {
    /// The file doesn't describe itself properly.
    BadPlugin(String),
    /// The person said no.
    Refused,
    /// The sidecar has gone and couldn't be restarted.
    NoSidecar,
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            InstallError::BadPlugin(why) => write!(f, "this isn't a plugin: {why}"),
            InstallError::Refused => f.write_str("the plugin wasn't approved"),
            InstallError::NoSidecar => f.write_str("the sidecar isn't running"),
        }
    }
}

impl std::error::Error for InstallError {}

// ==========================================================================================
// --- PAISLEY --- tag:PAISLEY
// ==========================================================================================

pub struct Paisley {
    shared: Arc<Shared>,
    sidecar: Child,
}

struct Shared {
    browser: Arc<dyn Browser>,
    limits: Limits,
    /// Read on every request, so it is separate from everything a slow plugin could hold up.
    rules: RwLock<Rules>,
    inner: Mutex<Inner>,
    changed: Condvar,
}

struct Inner {
    /// `None` once the sidecar has gone for good.
    pipe: Option<ChildStdin>,
    plugins: BTreeMap<PluginId, Plugin>,
    next: PluginId,
}

struct Plugin {
    manifest: Manifest,
    file_name: String,
    source: Vec<u8>,
    state: State,
}

impl Paisley {
    /// Start the sidecar. Call this before the browser locks its own sandbox: nothing here starts a program later.
    pub fn launch(sidecar: &mut Command, limits: Limits, browser: Arc<dyn Browser>) -> io::Result<Paisley> {
        let mut child = sidecar.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        let pipe = child.stdin.take();
        let mut output = child.stdout.take().expect("stdout is piped");
        let shared = Arc::new(Shared {
            browser,
            limits,
            rules: RwLock::default(),
            inner: Mutex::new(Inner { pipe, plugins: BTreeMap::new(), next: 1 }),
            changed: Condvar::new(),
        });
        let launched = Paisley { shared: shared.clone(), sidecar: child };
        shared.greet(&mut shared.lock());
        match receive::<ToBrowser>(&mut output)? {
            Some(ToBrowser::Hello(VERSION)) => {}
            Some(ToBrowser::Hello(version)) => {
                return Err(io::Error::other(format!("the sidecar speaks version {version}, not {VERSION}")));
            }
            _ => return Err(io::Error::other("the sidecar didn't say hello")),
        }
        thread::Builder::new().name("paisley".into()).spawn(move || {
            // A message that doesn't decode ends this the same way as a closed pipe. Guessing would be worse.
            while let Ok(Some(message)) = receive::<ToBrowser>(&mut output) {
                shared.handle(message);
            }
            shared.sidecar_is_gone();
        })?;
        Ok(launched)
    }

    /// Read the plugin, ask the person, and run it. `file_name` decides the language, by its ending.
    pub fn install(&self, file_name: &str, source: &[u8]) -> Result<PluginId, InstallError> {
        if source.len() > SOURCE_LIMIT {
            return Err(InstallError::BadPlugin(format!("it is larger than {} MB", SOURCE_LIMIT >> 20)));
        }
        let manifest = Manifest::read(file_name, source).map_err(InstallError::BadPlugin)?;
        if !self.shared.browser.approve(&manifest, file_name, source) {
            return Err(InstallError::Refused);
        }
        let mut inner = self.shared.lock();
        let id = inner.next;
        inner.next += 1;
        let plugin = Plugin { manifest, file_name: file_name.into(), source: source.to_vec(), state: State::Running };
        let start = ToSidecar::Start(plugin.start(id));
        inner.send(&start);
        if inner.pipe.is_none() {
            return Err(InstallError::NoSidecar);
        }
        inner.plugins.insert(id, plugin);
        Ok(id)
    }

    /// Stop the plugin and drop its rules.
    pub fn remove(&self, id: PluginId) {
        let mut inner = self.shared.lock();
        if inner.plugins.remove(&id).is_some() {
            inner.send(&ToSidecar::Stop(id));
            // Still holding `inner`, so a call that was on its way can't add rules back.
            self.shared.rules.write().unwrap_or_else(|poisoned| poisoned.into_inner()).remove(id);
        }
    }

    /// The plugin that blocks this address, if one does. Ask again for every redirect.
    ///
    /// `url` has to be the serialized form that a URL parser returns. This never waits for a plugin.
    pub fn blocked_by(&self, url: &str) -> Option<PluginId> {
        self.shared.rules.read().unwrap_or_else(|poisoned| poisoned.into_inner()).blocked_by(url)
    }

    /// `None` for a plugin that isn't installed.
    pub fn state(&self, id: PluginId) -> Option<State> {
        self.shared.lock().plugins.get(&id).map(|plugin| plugin.state.clone())
    }

    /// The sidecar's process, for a task manager.
    pub fn sidecar_pid(&self) -> u32 {
        self.sidecar.id()
    }

    /// Wait until the plugin is no longer running, or until the time is up.
    pub fn wait(&self, id: PluginId, time: Duration) -> Option<State> {
        let deadline = Instant::now() + time;
        let mut inner = self.shared.lock();
        loop {
            let state = inner.plugins.get(&id)?.state.clone();
            let left = deadline.saturating_duration_since(Instant::now());
            if state != State::Running || left.is_zero() {
                return Some(state);
            }
            inner = self.shared.changed.wait_timeout(inner, left).unwrap_or_else(|poisoned| poisoned.into_inner()).0;
        }
    }
}

impl Drop for Paisley {
    fn drop(&mut self) {
        // Closing the pipe tells the sidecar to stop its plugins and leave.
        self.shared.lock().pipe = None;
        let deadline = Instant::now() + Duration::from_millis(500);
        while matches!(self.sidecar.try_wait(), Ok(None)) {
            if Instant::now() > deadline {
                let _ = self.sidecar.kill();
                let _ = self.sidecar.wait();
                return;
            }
            thread::sleep(Duration::from_millis(2));
        }
    }
}

impl Plugin {
    fn start(&self, id: PluginId) -> Start {
        Start { plugin: id, file_name: self.file_name.clone(), source: self.source.clone() }
    }
}

impl Inner {
    fn send(&mut self, message: &ToSidecar) {
        if self.pipe.as_mut().is_some_and(|pipe| send(pipe, message).is_err()) {
            self.pipe = None;
        }
    }
}

// ==========================================================================================
// --- MESSAGES --- tag:MESSAGES
// ==========================================================================================

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn greet(&self, inner: &mut Inner) {
        inner.send(&ToSidecar::Hello(Hello { version: VERSION, limits: self.limits.clone() }));
    }

    fn handle(&self, message: ToBrowser) {
        match message {
            ToBrowser::Hello(_) => {}
            ToBrowser::Restarted => {
                let mut inner = self.lock();
                self.greet(&mut inner);
                let running = inner.plugins.iter().filter(|(_, plugin)| plugin.state == State::Running);
                let starts: Vec<_> = running.map(|(id, plugin)| ToSidecar::Start(plugin.start(*id))).collect();
                for start in &starts {
                    inner.send(start);
                }
            }
            ToBrowser::Call(call) => {
                let mut inner = self.lock();
                let outcome = self.answer(&inner, &call);
                inner.send(&ToSidecar::Reply(Reply { plugin: call.plugin, call: call.call, outcome }));
            }
            ToBrowser::Log(log) => self.browser.log(log.plugin, &log.text),
            ToBrowser::Stopped(stopped) => {
                if !stopped.message.is_empty() {
                    self.browser.log(stopped.plugin, &stopped.message);
                }
                if !stopped.will_restart {
                    self.set_state(
                        stopped.plugin,
                        match stopped.reason {
                            StopReason::Finished => State::Finished,
                            reason => State::Off(reason, stopped.message),
                        },
                    );
                }
            }
        }
    }

    fn set_state(&self, id: PluginId, state: State) {
        let known = self.lock().plugins.get_mut(&id).map(|plugin| plugin.state = state.clone()).is_some();
        if known {
            self.changed.notify_all();
            self.browser.changed(id, &state);
        }
    }

    fn sidecar_is_gone(&self) {
        let mut inner = self.lock();
        inner.pipe = None;
        let running = inner.plugins.iter().filter(|(_, plugin)| plugin.state == State::Running);
        let running: Vec<_> = running.map(|(id, _)| *id).collect();
        drop(inner);
        for id in running {
            self.set_state(id, State::Off(StopReason::Crashed, "the sidecar stopped".into()));
        }
    }
}

// ==========================================================================================
// --- CALLS --- tag:CALLS
// ==========================================================================================

fn error(code: ErrorCode, message: impl Into<String>) -> Error {
    Error { code, message: message.into() }
}

impl Shared {
    /// Every call passes through here, so nothing happens without the permission check at the top.
    fn answer(&self, inner: &Inner, call: &PluginCall) -> Result<Vec<u8>, Error> {
        let Some(plugin) = inner.plugins.get(&call.plugin) else {
            return Err(error(ErrorCode::NotAllowed, "this plugin isn't installed"));
        };
        let Some(function) = CALLS.iter().find(|function| function.full_name == call.name) else {
            return Err(error(ErrorCode::NotSupported, format!("this browser doesn't have {}", short(&call.name))));
        };
        if !plugin.manifest.needs.iter().any(|need| need == function.needs) {
            let message = format!("{} needs {:?}, which isn't in this plugin's `needs`", call.name, function.needs);
            return Err(error(ErrorCode::NotAllowed, message));
        }
        let arguments = Call::decode(&call.name, &call.arguments);
        match arguments.map_err(|why| error(ErrorCode::BadArgument, why.to_string()))? {
            Some(Call::RequestsBlock { patterns }) => {
                // Read the list before taking the lock that every request goes through.
                let patterns = Pattern::parse_all(&patterns).map_err(|why| error(ErrorCode::BadArgument, why))?;
                let mut rules = self.rules.write().unwrap_or_else(|poisoned| poisoned.into_inner());
                match rules.block(call.plugin, patterns) {
                    Ok(()) => Ok(Vec::new()),
                    Err(TooMany) => {
                        Err(error(ErrorCode::TooMany, format!("a plugin can have {RULE_LIMIT} rules at most")))
                    }
                }
            }
            None => Err(error(ErrorCode::NotSupported, format!("this browser doesn't have {}", short(&call.name)))),
        }
    }
}

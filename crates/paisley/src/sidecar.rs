//! The sidecar: a starter that brings the router back when it crashes, and a router that runs one engine program for
//! each plugin and passes messages.
//!
//! INDEX (find a section with `grep tag:NAME`)
//!   tag:STARTER  the program a browser launches; only starts the router and hands messages on
//!   tag:ROUTER   which plugin a message is for, and which one it came from
//!   tag:PLUGIN   one engine program: starting it, watching it, saying why it stopped

use crate::engine::Engine;
use paisley_engine::PRINT_LIMIT;
use paisley_wire::{
    from_bytes, read_frame, receive, send, write_frame, Answer, FromPlugin, Limits, LocalCall, Log, PluginCall, Run,
    Start, StopReason, Stopped, ToBrowser, ToPlugin, ToSidecar, MAX_FRAME, OUT_OF_MEMORY, VERSION,
};
use std::{
    collections::HashMap,
    io,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        mpsc::{self, RecvTimeoutError, Sender},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

// ==========================================================================================
// --- STARTER --- tag:STARTER
// ==========================================================================================

/// More router crashes than this in a minute means something is badly wrong, so give up.
const CRASH_LIMIT: usize = 5;

enum StarterEvent {
    Browser(Vec<u8>),
    BrowserGone,
    Router(u32, Vec<u8>),
    RouterGone(u32),
}

pub fn starter(engine: &Engine) -> io::Result<()> {
    let (events, inbox) = mpsc::channel();
    let browser = events.clone();
    thread::spawn(move || {
        while let Ok(Some(frame)) = read_frame(&mut io::stdin().lock()) {
            let _ = browser.send(StarterEvent::Browser(frame));
        }
        let _ = browser.send(StarterEvent::BrowserGone);
    });

    let mut router: Option<(Child, ChildStdin)> = None;
    let mut run = 0;
    let mut crashes: Vec<Instant> = Vec::new();
    for event in inbox {
        match event {
            StarterEvent::Browser(frame) => {
                if router.is_none() {
                    // After a crash, what the browser sent before it heard about it belongs to the router that died.
                    if !matches!(from_bytes(&frame), Ok(ToSidecar::Hello(_))) {
                        continue;
                    }
                    run += 1;
                    router = Some(start_router(engine, run, &events)?);
                }
                if let Some((_, input)) = &mut router {
                    // A router that has died is noticed below, when its output closes.
                    let _ = write_frame(input, &frame);
                }
            }
            StarterEvent::Router(from, frame) if from == run => write_frame(&mut io::stdout().lock(), &frame)?,
            StarterEvent::RouterGone(from) if from == run => {
                if let Some((mut child, _)) = router.take() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                crashes.retain(|crash| crash.elapsed() < Duration::from_secs(60));
                crashes.push(Instant::now());
                if crashes.len() > CRASH_LIMIT {
                    return Err(io::Error::other("the router keeps crashing"));
                }
                send(&mut io::stdout().lock(), &ToBrowser::Restarted)?;
            }
            StarterEvent::Router(..) | StarterEvent::RouterGone(_) => {}
            StarterEvent::BrowserGone => {
                if let Some((mut child, input)) = router.take() {
                    // The router stops its plugins and leaves when its input closes.
                    drop(input);
                    let _ = child.wait();
                }
                return Ok(());
            }
        }
    }
    Ok(())
}

fn start_router(engine: &Engine, run: u32, events: &Sender<StarterEvent>) -> io::Result<(Child, ChildStdin)> {
    let mut child = Command::new(std::env::current_exe()?)
        .arg("router")
        .arg(engine.flag())
        .arg(engine.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut output = child.stdout.take().expect("stdout is piped");
    let input = child.stdin.take().expect("stdin is piped");
    let events = events.clone();
    thread::spawn(move || {
        while let Ok(Some(frame)) = read_frame(&mut output) {
            let _ = events.send(StarterEvent::Router(run, frame));
        }
        let _ = events.send(StarterEvent::RouterGone(run));
    });
    Ok((child, input))
}

// ==========================================================================================
// --- ROUTER --- tag:ROUTER
// ==========================================================================================

/// How often to look for plugins that are stuck.
const CHECK_EVERY: Duration = Duration::from_millis(100);

enum Event {
    Browser(ToSidecar),
    BrowserGone,
    /// The browser's number for the plugin, and which of its processes this came from.
    Plugin(u32, u32, FromPlugin),
    PluginGone(u32, u32),
}

pub fn router(engine: &Engine) -> io::Result<()> {
    let (events, inbox) = mpsc::channel();
    let browser = events.clone();
    thread::spawn(move || {
        while let Ok(Some(message)) = receive(&mut io::stdin().lock()) {
            let _ = browser.send(Event::Browser(message));
        }
        let _ = browser.send(Event::BrowserGone);
    });

    let mut limits = Limits { memory_bytes: 0, turn_millis: 0 };
    let mut plugins: HashMap<u32, Plugin> = HashMap::new();
    let mut processes = 0;
    let mut checked = Instant::now();
    loop {
        // On a schedule and not only when it is quiet, or a plugin that never stops talking would never be stopped.
        if checked.elapsed() >= CHECK_EVERY {
            checked = Instant::now();
            for plugin in plugins.values_mut() {
                plugin.stop_if_stuck(&limits);
            }
        }
        let event = match inbox.recv_timeout(CHECK_EVERY) {
            Ok(event) => event,
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Err(RecvTimeoutError::Timeout) => continue,
        };
        match event {
            Event::Browser(ToSidecar::Hello(hello)) => {
                limits = hello.limits;
                tell(&ToBrowser::Hello(VERSION))?;
            }
            Event::Browser(ToSidecar::Start(start)) => {
                processes += 1;
                run_plugin(&mut plugins, start, processes, false, engine, &limits, &events)?;
            }
            Event::Browser(ToSidecar::Stop(id)) => drop(plugins.remove(&id)),
            Event::Browser(ToSidecar::Reply(reply)) => {
                if let Some(plugin) = plugins.get_mut(&reply.plugin) {
                    plugin.send(ToPlugin::Answer(Answer { call: reply.call, outcome: reply.outcome }));
                }
            }
            Event::BrowserGone => return Ok(()),
            Event::Plugin(id, process, message) => {
                if let Some(plugin) = plugins.get_mut(&id).filter(|plugin| plugin.process == process) {
                    plugin.queued.fetch_sub(1, Relaxed);
                    if let Some(message) = plugin.heard(message, &limits) {
                        tell(&message)?;
                    }
                }
            }
            Event::PluginGone(id, process) => {
                if plugins.get(&id).is_none_or(|plugin| plugin.process != process) {
                    continue;
                }
                let mut plugin = plugins.remove(&id).expect("checked above");
                let (reason, message) = plugin.why_it_stopped(&limits);
                let crashed = matches!(reason, StopReason::TooSlow | StopReason::OutOfMemory | StopReason::Crashed);
                let will_restart = crashed && !plugin.is_second_try;
                tell(&ToBrowser::Stopped(Stopped { plugin: id, reason, message, will_restart }))?;
                if will_restart {
                    processes += 1;
                    run_plugin(&mut plugins, plugin.start.clone(), processes, true, engine, &limits, &events)?;
                }
            }
        }
    }
}

fn tell(message: &ToBrowser) -> io::Result<()> {
    send(&mut io::stdout().lock(), message)
}

fn run_plugin(
    plugins: &mut HashMap<u32, Plugin>,
    start: Start,
    process: u32,
    is_second_try: bool,
    engine: &Engine,
    limits: &Limits,
    events: &Sender<Event>,
) -> io::Result<()> {
    let id = start.plugin;
    match Plugin::spawn(start, process, is_second_try, engine, limits, events) {
        Ok(plugin) => drop(plugins.insert(id, plugin)),
        Err(error) => {
            let message = format!("the engine {:?} couldn't be started: {error}", engine.path());
            let reason = StopReason::Crashed;
            tell(&ToBrowser::Stopped(Stopped { plugin: id, reason, message, will_restart: false }))?;
        }
    }
    Ok(())
}

// ==========================================================================================
// --- PLUGIN --- tag:PLUGIN
// ==========================================================================================

/// How much longer than its limit a plugin gets. An engine stops a slow plugin itself. This is for when it doesn't.
const GRACE: Duration = Duration::from_secs(2);
/// How many of its messages may wait here before the plugin has to wait too.
const QUEUE_LIMIT: usize = 4_096;

struct Plugin {
    start: Start,
    process: u32,
    is_second_try: bool,
    child: Child,
    /// A thread writes what is sent here, so a plugin that doesn't read can't hold up the others.
    input: Sender<ToPlugin>,
    queued: Arc<AtomicUsize>,
    /// Messages it hasn't finished with, and since when it has been busy with the first of them.
    owed: usize,
    busy_since: Instant,
    ending: Option<(StopReason, String)>,
}

impl Plugin {
    fn spawn(
        start: Start,
        process: u32,
        is_second_try: bool,
        engine: &Engine,
        limits: &Limits,
        events: &Sender<Event>,
    ) -> io::Result<Plugin> {
        // It gets no other arguments and no environment, so it learns nothing about the person or the machine from us.
        let mut child =
            engine.command()?.env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let mut output = child.stdout.take().expect("stdout is piped");
        let mut pipe = child.stdin.take().expect("stdin is piped");
        let (input, messages) = mpsc::channel::<ToPlugin>();
        thread::spawn(move || messages.into_iter().try_for_each(|message| send(&mut pipe, &message)));

        let id = start.plugin;
        let queued = Arc::new(AtomicUsize::new(0));
        let (queue, events) = (queued.clone(), events.clone());
        thread::spawn(move || {
            // A message that doesn't decode is treated as the end, and the process is stopped.
            while let Ok(Some(message)) = receive(&mut output) {
                while queue.load(Relaxed) >= QUEUE_LIMIT {
                    thread::sleep(Duration::from_millis(1));
                }
                queue.fetch_add(1, Relaxed);
                let _ = events.send(Event::Plugin(id, process, message));
            }
            let _ = events.send(Event::PluginGone(id, process));
        });

        let run = Run { file_name: start.file_name.clone(), source: start.source.clone(), limits: limits.clone() };
        let mut plugin = Plugin {
            start,
            process,
            is_second_try,
            child,
            input,
            queued,
            owed: 0,
            busy_since: Instant::now(),
            ending: None,
        };
        plugin.send(ToPlugin::Run(run));
        Ok(plugin)
    }

    fn send(&mut self, message: ToPlugin) {
        if self.owed == 0 {
            self.busy_since = Instant::now();
        }
        self.owed += 1;
        // This fails only when the process has gone, which is noticed when its output closes.
        let _ = self.input.send(message);
    }

    /// What to pass on to the browser. The plugin's number is ours, not something the plugin told us.
    fn heard(&mut self, message: FromPlugin, limits: &Limits) -> Option<ToBrowser> {
        if self.ending.is_some() {
            return None;
        }
        let plugin = self.start.plugin;
        match message {
            // What goes on to the browser is a little longer than what came, and has to fit in a message.
            FromPlugin::Call(LocalCall { call, name, arguments }) => {
                if name.len() + arguments.len() <= MAX_FRAME - CALL_BYTES {
                    return Some(ToBrowser::Call(PluginCall { plugin, call, name, arguments }));
                }
                self.ending = Some((StopReason::Threw, "it made a call that is too large to pass on".into()));
                let _ = self.child.kill();
            }
            FromPlugin::Log(text) => return Some(ToBrowser::Log(Log { plugin, text: cut(text) })),
            FromPlugin::Waiting => {
                self.owed = self.owed.saturating_sub(1);
                self.busy_since = Instant::now();
            }
            // It still owes for these, so a process that says it is done and then stays is stopped.
            FromPlugin::Finished => self.ending = Some((StopReason::Finished, String::new())),
            FromPlugin::Threw(message) => self.ending = Some((StopReason::Threw, cut(message))),
            FromPlugin::TooSlow => self.ending = Some((StopReason::TooSlow, too_slow(limits))),
        }
        None
    }

    fn stop_if_stuck(&mut self, limits: &Limits) {
        let limit = Duration::from_millis(limits.turn_millis.into()) + GRACE;
        if self.owed > 0 && self.busy_since.elapsed() > limit {
            self.ending.get_or_insert_with(|| (StopReason::TooSlow, too_slow(limits)));
            let _ = self.child.kill();
        }
    }

    fn why_it_stopped(&mut self, limits: &Limits) -> (StopReason, String) {
        // Its output has closed, so it is leaving. If it isn't gone very soon it is up to something.
        let deadline = Instant::now() + Duration::from_millis(200);
        while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        let _ = self.child.kill();
        let status = self.child.wait();
        if let Some(ending) = self.ending.take() {
            return ending;
        }
        match status {
            Ok(status) if status.code() == Some(OUT_OF_MEMORY) => {
                (StopReason::OutOfMemory, format!("it used more than {} MB of memory", limits.memory_bytes >> 20))
            }
            Ok(status) => (StopReason::Crashed, format!("its process stopped unexpectedly ({status})")),
            Err(error) => (StopReason::Crashed, format!("its process was lost: {error}")),
        }
    }
}

impl Drop for Plugin {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// What `ToBrowser::Call` takes besides the name and the arguments: its kind and four numbers.
const CALL_BYTES: usize = 1 + 4 * 4;

/// As much of an engine's text as is passed on.
fn cut(mut text: String) -> String {
    let mut end = text.len().min(PRINT_LIMIT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text
}

fn too_slow(limits: &Limits) -> String {
    format!("it ran for more than {} seconds without a break", f64::from(limits.turn_millis) / 1000.0)
}

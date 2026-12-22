//! Turns a JavaScript engine into a program that runs one Paisley plugin.
//!
//! ```ignore
//! fn main() -> std::io::Result<()> {
//!     paisley_engine::run(|stop| Box::new(MyEngine::new(stop)))
//! }
//! ```
//!
//! `runtime.js` holds everything a plugin sees, so an engine only has to run scripts and pass text back and forth.
//!
//! The memory limit needs the `count-memory` feature, which installs a global allocator that counts what the program
//! allocates. It is off by default, because it applies to the whole program that links this crate. Without it, an
//! engine has to keep plugins within their memory limit some other way.
//!
//! INDEX (find a section with `grep tag:NAME`)
//!   tag:ENGINE   the trait to implement
//!   tag:PROGRAM  start, take turns, stop
//!   tag:RUNTIME  what `runtime.js` is given and what it sends

#[cfg(feature = "count-memory")]
mod limits;

use paisley_wire::{
    from_bytes, receive, send, to_bytes, ErrorCode, FromPlugin, LocalCall, Param, Run, ToPlugin, Ty, CALLS,
};
use std::{
    cell::RefCell,
    io,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc, Arc,
    },
    thread,
    time::Duration,
};

// ==========================================================================================
// --- ENGINE --- tag:ENGINE
// ==========================================================================================

/// One JavaScript engine with one global scope.
///
/// Its scope has to have a function called `host`. `host(text)` passes the text's characters to [`from_script`], one
/// byte each. `host(callback)` keeps the function for [`Engine::call_back`].
///
/// Both `run_script` and `call_back` also run everything that the script queued, and return an error that nothing
/// caught, if there was one. They return soon after `stop` becomes true, and no plugin code runs after that.
pub trait Engine {
    /// Make `import("paisley:plugin")` load this source. `file_name` ends in `.ts` for TypeScript. Not called for a
    /// Wasm plugin, which `runtime.js` runs with the engine's own `WebAssembly`.
    fn set_plugin(&mut self, file_name: &str, source: &str);

    fn run_script(&mut self, source: &str) -> Option<String>;

    /// Call the function that was given to `host`. Each character of `text` is one byte.
    fn call_back(&mut self, text: &str) -> Option<String>;
}

thread_local! {
    static SENT: RefCell<Vec<Vec<u8>>> = const { RefCell::new(Vec::new()) };
}

/// What an engine does with `host(text)`.
pub fn from_script(bytes: Vec<u8>) {
    SENT.with(|sent| sent.borrow_mut().push(bytes));
}

// ==========================================================================================
// --- PROGRAM --- tag:PROGRAM
// ==========================================================================================

/// How many calls may wait for an answer at once.
const WAITING_LIMIT: usize = 1_000;
/// How many bytes a plugin may print each turn.
pub const PRINT_LIMIT: usize = 64 << 10;

/// Run the plugin that the sidecar sends on stdin, then return.
pub fn run(new_engine: fn(Arc<AtomicBool>) -> Box<dyn Engine>) -> io::Result<()> {
    let Some(ToPlugin::Run(run)) = receive(&mut io::stdin().lock())? else {
        return Ok(());
    };
    #[cfg(feature = "count-memory")]
    limits::set_memory_limit(run.limits.memory_bytes);
    // Deep recursion in a plugin has to reach the engine's own limit before it reaches the end of the stack.
    let plugin = thread::Builder::new().stack_size(1 << 30).spawn(move || run_plugin(&run, new_engine))?;
    plugin.join().unwrap_or_else(|_| Err(io::Error::other("the engine panicked")))
}

/// Any error from the pipe means the sidecar has gone, and this process goes too.
fn run_plugin(run: &Run, new_engine: fn(Arc<AtomicBool>) -> Box<dyn Engine>) -> io::Result<()> {
    let clock = Clock::new(Duration::from_millis(run.limits.turn_millis.into()))?;
    clock.start();
    let mut engine = new_engine(clock.stop.clone());
    let is_wasm = run.file_name.ends_with(".wasm");
    if !is_wasm {
        let Ok(source) = std::str::from_utf8(&run.source) else {
            return say(&FromPlugin::Threw("the file isn't UTF-8 text".into()));
        };
        engine.set_plugin(&run.file_name, source);
    }
    let mut uncaught = engine.run_script(&script(is_wasm));
    if is_wasm && uncaught.is_none() {
        uncaught = engine.call_back(&as_text(b'w', &run.source));
    }
    let mut waiting = 0;
    let mut loaded = false;
    loop {
        let mut threw = None;
        let mut left = PRINT_LIMIT;
        for bytes in SENT.take() {
            match bytes.split_first() {
                Some((b'c', call)) => {
                    let call: LocalCall = from_bytes(call).map_err(io::Error::other)?;
                    waiting += 1;
                    say(&FromPlugin::Call(call))?;
                }
                Some((b'l', line)) => match left.checked_sub(line.len()) {
                    Some(rest) => {
                        left = rest;
                        say(&FromPlugin::Log(String::from_utf8_lossy(line).into()))?;
                    }
                    None if left > 0 => {
                        left = 0;
                        say(&FromPlugin::Log("(it printed too much, so the rest is left out)".into()))?;
                    }
                    None => {}
                },
                Some((b'd', _)) => loaded = true,
                Some((b't', message)) => threw = Some(String::from_utf8_lossy(message).into()),
                _ => {}
            }
        }
        if clock.stop.load(Relaxed) {
            return say(&FromPlugin::TooSlow);
        }
        if let Some(message) = threw.or(uncaught) {
            return say(&FromPlugin::Threw(message));
        }
        if waiting == 0 {
            return say(&match loaded {
                true => FromPlugin::Finished,
                false => FromPlugin::Threw("it is waiting for something that will never happen".into()),
            });
        }
        clock.pause();
        say(&FromPlugin::Waiting)?;
        let Some(ToPlugin::Answer(answer)) = receive(&mut io::stdin().lock())? else {
            return Ok(());
        };
        waiting -= 1;
        clock.start();
        uncaught = engine.call_back(&as_text(b'a', &to_bytes(&answer)));
    }
}

fn say(message: &FromPlugin) -> io::Result<()> {
    send(&mut io::stdout().lock(), message)
}

/// Sets `stop` when a turn runs for too long.
struct Clock {
    stop: Arc<AtomicBool>,
    running: mpsc::Sender<bool>,
}

impl Clock {
    fn new(turn: Duration) -> io::Result<Clock> {
        let (running, changes) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        thread::Builder::new().stack_size(64 << 10).spawn(move || {
            while let Ok(true) = changes.recv() {
                if let Err(mpsc::RecvTimeoutError::Timeout) = changes.recv_timeout(turn) {
                    flag.store(true, Relaxed);
                    return;
                }
            }
        })?;
        Ok(Clock { stop, running })
    }

    fn start(&self) {
        let _ = self.running.send(true);
    }

    fn pause(&self) {
        let _ = self.running.send(false);
    }
}

// ==========================================================================================
// --- RUNTIME --- tag:RUNTIME
// ==========================================================================================

/// A message for the function that `runtime.js` gave to `host`: what it is, then its bytes, one character each.
pub fn as_text(kind: u8, bytes: &[u8]) -> String {
    std::iter::once(&kind).chain(bytes).map(|byte| char::from(*byte)).collect()
}

/// `runtime.js`, called with a function named `host` and the calls from `paisley.wit`: the script every engine runs
/// before the plugin. Its `import("paisley:plugin")` loads the plugin.
pub fn script(is_wasm: bool) -> String {
    let functions = CALLS.iter().map(|function| {
        let result = function.result.as_ref().map_or("null".into(), describe);
        let (part, name) = (function.part, function.name);
        format!("{{part:{part:?},name:{name:?},params:{},result:{result}}}", describe_all(function.params))
    });
    let functions = functions.collect::<Vec<_>>().join(",");
    let script = include_str!("runtime.js").trim_end();
    format!("{script}(host,[{functions}],{:?},{WAITING_LIMIT},{is_wasm})", ErrorCode::NAMES)
}

fn describe(ty: &Ty) -> String {
    match ty {
        Ty::Bool => "['bool']".into(),
        Ty::U32 => "['u32']".into(),
        Ty::F64 => "['f64']".into(),
        Ty::String => "['string']".into(),
        Ty::List(item) => format!("['list',{}]", describe(item)),
        Ty::Option(item) => format!("['option',{}]", describe(item)),
        Ty::Record(fields) => format!("['record',{}]", describe_all(fields)),
    }
}

fn describe_all(params: &[Param]) -> String {
    let params = params.iter().map(|param| format!("[{:?},{}]", param.name, describe(&param.ty)));
    format!("[{}]", params.collect::<Vec<_>>().join(","))
}

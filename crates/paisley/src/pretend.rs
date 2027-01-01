//! A pretend browser, for `paisley test` and `paisley check-engine`. It approves everything and loads nothing.

use crate::engine::Engine;
use paisley_browser::{Browser, InstallError, Limits, Manifest, Paisley, PluginId, State, StopReason};
use std::{
    process::Command,
    sync::{Arc, Mutex},
    time::Duration,
};

pub struct Pretend {
    paisley: Paisley,
    window: Arc<Window>,
}

#[derive(Default)]
struct Window {
    lines: Mutex<Vec<(PluginId, String)>>,
}

impl Browser for Window {
    fn approve(&self, _: &Manifest, _: &str, _: &[u8]) -> bool {
        true
    }

    fn log(&self, plugin: PluginId, line: &str) {
        self.lines.lock().expect("no thread panics while printing").push((plugin, line.into()));
    }
}

impl std::ops::Deref for Pretend {
    type Target = Paisley;

    fn deref(&self) -> &Paisley {
        &self.paisley
    }
}

impl Pretend {
    pub fn launch(engine: &Engine, limits: Limits) -> Result<Pretend, String> {
        if !engine.path().exists() {
            let path = engine.path().display();
            return Err(format!("there is no engine at {path}. `paisley help` says how to pick one."));
        }
        let window = Arc::new(Window::default());
        let program = std::env::current_exe().map_err(|error| error.to_string())?;
        let mut sidecar = Command::new(program);
        sidecar.arg("sidecar").arg(engine.flag()).arg(engine.path());
        let paisley = Paisley::launch(&mut sidecar, limits, window.clone());
        Ok(Pretend { paisley: paisley.map_err(|error| format!("the sidecar didn't start: {error}"))?, window })
    }

    /// Everything this plugin has printed.
    pub fn lines(&self, id: PluginId) -> Vec<String> {
        let lines = self.window.lines.lock().expect("no thread panics while printing");
        lines.iter().filter(|(plugin, _)| *plugin == id).map(|(_, line)| line.clone()).collect()
    }
}

/// What a plugin should end up doing.
enum Expect {
    /// It finishes, having printed exactly these lines.
    Prints(&'static [&'static str]),
    /// It stops with an error that contains this.
    Throws(&'static str),
    /// It is stopped, whichever limit it reaches first.
    IsStopped,
}
use Expect::{IsStopped, Prints, Throws};

const ABOUT: &str = "export const plugin = { name: 'Check', needs: ['requests:block'] };\n";

/// An engine passes when it gives these answers. The code is the same for every engine, and so are the words.
const CASES: &[(&str, &str, &str, Expect)] = &[
    ("runs JavaScript", "a.js", "console.log('hi', 1, [1, { a: 'b' }], null)", Prints(&["hi 1 [1,{\"a\":\"b\"}] null"])),
    (
        "runs TypeScript",
        "a.ts",
        "interface A { b: number }\nconst a: A = { b: 2 };\nfunction f<T>(x: T, y?: string): T { return x as T }\nconsole.log(f<number>(a.b)!);",
        Prints(&["2"]),
    ),
    ("prints any text", "a.js", "console.log('h\u{e9} \u{1f600}', '\\ud800')", Prints(&["h\u{e9} \u{1f600} \u{fffd}"])),
    ("answers a call", "a.js", "console.log(await requests.block(['*://a.test/*']))", Prints(&["undefined"])),
    (
        "answers many calls",
        "a.js",
        "const all = []; for (let i = 0; i < 200; i++) all.push(requests.block([`*://t${i}.test/*`]));\nconsole.log((await Promise.all(all)).length)",
        Prints(&["200"]),
    ),
    (
        "explains bad arguments",
        "a.js",
        "for (const bad of [undefined, 'a', [1], ['x']]) await requests.block(bad).catch((e) => console.log(e.name, e.code, e.message))",
        Prints(&[
            "TypeError bad-argument patterns has to be an array",
            "TypeError bad-argument patterns has to be an array",
            "TypeError bad-argument patterns[0] has to be a string",
            "TypeError bad-argument \"x\" isn't a pattern: it has no `://`",
        ]),
    ),
    ("limits waiting calls", "a.js", "const all = []; for (let i = 0; i < 1001; i++) all.push(requests.block([]));\nconsole.log((await Promise.allSettled(all)).filter((x) => x.reason?.code === 'too-many').length)", Prints(&["1"])),
    (
        "has nothing but JavaScript and the parts",
        "a.js",
        "const found = [];\nfor (const name of ['window', 'self', 'document', 'location', 'navigator', 'fetch', 'XMLHttpRequest', 'WebSocket', 'Worker', 'localStorage', 'indexedDB', 'setTimeout', 'postMessage', 'WebAssembly', 'process', 'require', 'Deno', 'Bun', 'host', 'print', 'load', 'read'])\n  if ((0, eval)(`typeof ${name}`) !== 'undefined' || name in globalThis) found.push(name);\nconsole.log('found:', found.join(' '), Function('return this')() === globalThis)",
        Prints(&["found:  true"]),
    ),
    ("can't import", "a.js", "await import('https://a.test/x.js').then(() => console.log('loaded'), () => console.log('refused'))", Prints(&["refused"])),
    ("reports an error", "a.js", "null.x", Throws("TypeError")),
    ("reports a mistake in the code", "a.js", "let a = ;", Throws("SyntaxError")),
    ("reports a refused call nobody handled", "a.js", "requests.block(['x'])", Throws("isn't a pattern")),
    ("notices a wait that can't end", "a.js", "await new Promise(() => {})", Throws("will never happen")),
    ("survives deep recursion", "a.js", "const f = () => f() + 1; try { f() } catch (e) { console.log(e.name) }", Prints(&["RangeError"])),
    (
        "doesn't grow with every call",
        "a.js",
        "for (let i = 0; i < 12000; i++) await requests.block([]); console.log('still here')",
        Prints(&["still here"]),
    ),
    ("stops an endless loop", "a.js", "for (;;) try { for (;;); } catch {} finally { continue }", IsStopped),
    ("stops endless promises", "a.js", "const f = () => Promise.resolve().then(f); await f()", IsStopped),
    ("stops a slow pattern", "a.js", "/^(a+)+$/.test('a'.repeat(60) + 'b'); for (;;);", IsStopped),
    ("stops a memory hog", "a.js", "const all = []; for (;;) all.push(new Uint8Array(1 << 24))", IsStopped),
    ("stops one huge string", "a.js", "let s = 'x'; for (;;) { s += s; s.charCodeAt(9); }", IsStopped),
];

/// Half a second, so the slow cases are quick to check.
const LIMITS: Limits = Limits { memory_bytes: 128 << 20, turn_millis: 500 };

pub fn check_engine(engine: &Engine) -> Result<(), String> {
    let mut failed = 0;
    for (name, file_name, source, expect) in CASES {
        let browser = Pretend::launch(engine, LIMITS)?;
        let source = format!("{ABOUT}{source}");
        let outcome = match browser.install(file_name, source.as_bytes()) {
            Err(error @ (InstallError::BadPlugin(_) | InstallError::Refused | InstallError::NoSidecar)) => {
                Err(error.to_string())
            }
            Ok(id) => {
                let state = browser.wait(id, Duration::from_secs(20));
                let lines = browser.lines(id);
                match (expect, &state) {
                    (Prints(expected), Some(State::Finished)) if lines == *expected => Ok(()),
                    (Throws(text), Some(State::Off(StopReason::Threw, message))) if message.contains(text) => Ok(()),
                    (IsStopped, Some(State::Off(..))) => Ok(()),
                    _ => Err(format!("{state:?}, printed {lines:?}")),
                }
            }
        };
        match outcome {
            Ok(()) => println!("ok     {name}"),
            Err(why) => {
                failed += 1;
                println!("FAILED {name}\n       {why}");
            }
        }
    }
    println!("\n{} passed, {failed} failed", CASES.len() - failed);
    if failed > 0 {
        return Err("this engine doesn't run plugins the way it has to.".into());
    }
    Ok(())
}

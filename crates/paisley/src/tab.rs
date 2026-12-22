//! Tab. as an engine. Tab. knows nothing about Paisley: this program drives it through its agent interface (MCP on
//! stdin and stdout), with every network request denied, and runs the plugin in a dedicated worker of an empty page.
//!
//! INDEX (find a section with `grep tag:NAME`)
//!   tag:ENGINE  `paisley tab-engine TAB`: plugin-process on one side, Tab. on the other
//!   tag:LIMITS  turn time and memory
//!   tag:SCRIPTS what runs in the page and in the worker
//!   tag:MCP     starting Tab. and asking it things
//!   tag:JSON    just enough JSON

use paisley_engine::{as_text, script, PRINT_LIMIT};
use paisley_wire::{from_bytes, receive, send, to_bytes, FromPlugin, LocalCall, ToPlugin, OUT_OF_MEMORY};
use std::{
    env, fs,
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{self, Receiver, RecvTimeoutError},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

// ==========================================================================================
// --- ENGINE --- tag:ENGINE
// ==========================================================================================

/// Does this Tab. run plugins? It does when a global that a script deletes is gone, which the runtime needs.
pub fn can_run_plugins(program: &Path) -> Result<bool, String> {
    let mut tab = Tab::start(program).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(10);
    match tab.eval("delete globalThis.setTimeout, typeof setTimeout", deadline) {
        Ok(Json::Str(kind)) => Ok(kind == "undefined"),
        Ok(_) => Ok(false),
        Err(failure) => Err(failure.to_string()),
    }
}

/// Run the plugin that the sidecar sends on stdin, then return.
pub fn engine(program: &Path) -> io::Result<()> {
    let Some(ToPlugin::Run(run)) = receive(&mut io::stdin().lock())? else {
        return Ok(());
    };
    let mut tab = match Tab::start(program) {
        Ok(tab) => tab,
        Err(error) => return say(&FromPlugin::Threw(format!("Tab. couldn't be started: {error}"))),
    };
    let turn = Duration::from_millis(run.limits.turn_millis.into());
    let over = watch_memory(&tab, run.limits.memory_bytes);
    let is_wasm = run.file_name.ends_with(".wasm");
    let plugin = if is_wasm {
        String::new()
    } else {
        match std::str::from_utf8(&run.source) {
            Ok(source) => source.to_owned(),
            Err(_) => return say(&FromPlugin::Threw("the file isn't UTF-8 text".into())),
        }
    };
    let ending = |failure: Failure| -> io::Result<()> {
        match failure {
            _ if over.load(Relaxed) => std::process::exit(OUT_OF_MEMORY),
            Failure::Slow => say(&FromPlugin::TooSlow),
            Failure::Threw(message) => say(&FromPlugin::Threw(message)),
            Failure::Gone(why) => say(&FromPlugin::Threw(format!("Tab. stopped: {why}"))),
        }
    };
    let typescript = run.file_name.ends_with(".ts");
    if let Err(failure) = tab.eval(&page_script(&plugin, typescript, is_wasm), Instant::now() + turn) {
        return ending(failure);
    }
    let mut send_next = is_wasm.then(|| as_text(b'w', &run.source));
    let mut waiting = 0usize;
    let mut loaded = false;
    loop {
        let deadline = Instant::now() + turn;
        let mut threw = None;
        let mut left = PRINT_LIMIT;
        let mut idle = false;
        while !idle {
            // An answer goes on its own, then Tab. runs the page and the worker for a moment: their reply is usually
            // there by then and comes back at once, where a promise would be looked at again only every few ms.
            if let Some(text) = send_next.take() {
                let sent = tab.eval(&format!("__paisley.send({})", json_string(&text)), deadline);
                if let Err(failure) = sent.and_then(|_| tab.pause(deadline)) {
                    return ending(failure);
                }
            }
            let messages = match tab.eval("__paisley.next()", deadline) {
                Ok(Json::Arr(messages)) => messages,
                Ok(_) => return ending(Failure::Gone("its answer wasn't a list".into())),
                Err(failure) => return ending(failure),
            };
            for message in messages {
                let Json::Str(text) = message else { return ending(Failure::Gone("a message wasn't text".into())) };
                let Some(bytes) = text.chars().map(|c| u8::try_from(c).ok()).collect::<Option<Vec<u8>>>() else {
                    return ending(Failure::Gone("a message wasn't bytes".into()));
                };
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
                    Some((b't', message)) => threw = Some(String::from_utf8_lossy(message).into_owned()),
                    Some((b'i', _)) => idle = true,
                    _ => {}
                }
            }
        }
        if let Some(message) = threw {
            return say(&FromPlugin::Threw(message));
        }
        if waiting == 0 {
            return say(&match loaded {
                true => FromPlugin::Finished,
                false => FromPlugin::Threw("it is waiting for something that will never happen".into()),
            });
        }
        say(&FromPlugin::Waiting)?;
        let Some(ToPlugin::Answer(answer)) = receive(&mut io::stdin().lock())? else {
            return Ok(());
        };
        waiting -= 1;
        send_next = Some(as_text(b'a', &to_bytes(&answer)));
    }
}

fn say(message: &FromPlugin) -> io::Result<()> {
    send(&mut io::stdout().lock(), message)
}

// ==========================================================================================
// --- LIMITS --- tag:LIMITS
// ==========================================================================================

/// How often the memory is looked at.
const MEMORY_EVERY: Duration = Duration::from_millis(50);

/// Stops Tab. when it holds more than `limit` bytes beyond what it held with nothing running. The flag says it did.
fn watch_memory(tab: &Tab, limit: u64) -> Arc<AtomicBool> {
    let over = Arc::new(AtomicBool::new(false));
    let (child, flag) = (tab.child.clone(), over.clone());
    let pid = tab.pid;
    let empty = resident_bytes(pid).unwrap_or(0);
    thread::spawn(move || {
        while let Some(used) = resident_bytes(pid) {
            if used.saturating_sub(empty) > limit {
                flag.store(true, Relaxed);
                let _ = child.lock().map(|mut child| child.kill());
                return;
            }
            thread::sleep(MEMORY_EVERY);
        }
    });
    over
}

/// How much memory a process holds now. `None` when it is gone.
fn resident_bytes(pid: u32) -> Option<u64> {
    if cfg!(target_os = "linux") {
        let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
        let line = status.lines().find(|line| line.starts_with("VmRSS:"))?;
        let kilobytes: u64 = line.trim_start_matches("VmRSS:").trim().trim_end_matches("kB").trim().parse().ok()?;
        return Some(kilobytes << 10);
    }
    let output = Command::new("ps").args(["-o", "rss=", "-p", &pid.to_string()]).output().ok()?;
    let kilobytes: u64 = String::from_utf8_lossy(&output.stdout).trim().parse().ok()?;
    Some(kilobytes << 10)
}

// ==========================================================================================
// --- SCRIPTS --- tag:SCRIPTS
// ==========================================================================================

/// Starts the worker and keeps what it says until `__paisley.next()` takes it: a promise for the next messages, so
/// nothing polls.
fn page_script(plugin: &str, typescript: bool, is_wasm: bool) -> String {
    let worker = worker_script(plugin, typescript, is_wasm);
    format!(
        r#"(() => {{
  const got = [];
  let wake = null;
  const take = () => got.splice(0);
  // A turn's messages go together, once the worker says it is waiting (`i`).
  const keep = (message) => {{ got.push(message); if (message === "i" && wake) {{ const w = wake; wake = null; w(); }} }};
  const worker = new Worker(URL.createObjectURL(new Blob([{worker}], {{ type: "text/javascript" }})));
  worker.onmessage = (event) => keep(String(event.data));
  worker.onerror = (event) => {{ event.preventDefault(); keep("t" + (event.message || "the plugin's worker failed")); keep("i"); }};
  globalThis.__paisley = {{
    next: () => got.includes("i") ? take() : new Promise((resolve) => {{ wake = () => resolve(take()); }}),
    send: (text) => worker.postMessage(text),
  }};
  return "started";
}})()"#,
        worker = json_string(&worker)
    )
}

/// The worker keeps `postMessage`, a message listener and a way to wait for a task before the runtime removes every
/// global that isn't JavaScript, all inside a function the plugin can't reach. It says `i` when the plugin has nothing
/// left to do but wait for answers.
fn worker_script(plugin: &str, typescript: bool, is_wasm: bool) -> String {
    let kind = if typescript { "application/typescript" } else { "text/javascript" };
    format!(
        r#"(() => {{
  "use strict";
  const post = postMessage;
  const listen = addEventListener;
  const tick = new MessageChannel();
  const pluginUrl = URL.createObjectURL(new Blob([{plugin}], {{ type: {kind} }}));
  const runtime = {runtime}.replace('import("paisley:plugin")', "import(" + JSON.stringify(pluginUrl) + ")");
  let back = null, sent = 0, seen = -1, quiet = 0, round = 0, settled = false;
  // A task runs only after every promise job, so two quiet tasks in a row mean the plugin is waiting (the second one
  // lets a rejection that nothing handled be reported first). Before it has started (its module is still loading) it
  // gets more of them.
  const look = (from) => {{
    if (from !== round) return;
    if (sent !== seen) {{ seen = sent; quiet = 0; }} else quiet++;
    if (quiet >= (settled || sent > 0 ? 2 : 64)) return void post("i");
    tick.port2.postMessage(from);
  }};
  const watch = () => {{ quiet = 0; seen = sent; tick.port2.postMessage(++round); }};
  tick.port1.onmessage = (event) => look(event.data);
  listen("message", (event) => {{ back(String(event.data)); watch(); }});
  // What nothing caught ends the plugin, as it does in every engine.
  const threw = (text) => {{ sent++; settled = true; post("t" + text); }};
  listen("unhandledrejection", (event) => {{ event.preventDefault(); threw(String(event.reason)); }});
  listen("error", (event) => {{ event.preventDefault(); threw(String(event.error ?? event.message)); }});
  globalThis.host = (x) => {{
    if (typeof x === "function") return void (back = x);
    sent++;
    if (x[0] === "d" || x[0] === "t") settled = true;
    post(x);
  }};
  try {{
    (0, eval)(runtime);
  }} catch (error) {{
    post("t" + String(error));
    settled = true;
  }}
  watch();
}})();
"#,
        plugin = json_string(plugin),
        kind = json_string(kind),
        runtime = json_string(&script(is_wasm)),
    )
}

// ==========================================================================================
// --- MCP --- tag:MCP
// ==========================================================================================

/// What Tab. may do: run scripts in a page it opened, and reach no address but one that doesn't exist.
const POLICY: &str = r#"{"capabilities": {"default": "deny", "eval_js": true, "navigate": true, "read": true},
 "egress": {"private_network": "deny", "allow": [{"host": "paisley.invalid"}], "deny": []}}"#;

#[derive(Debug)]
enum Failure {
    /// The turn ran out of time.
    Slow,
    /// A script threw this.
    Threw(String),
    /// Tab. went away, or said something this doesn't understand.
    Gone(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Failure::Slow => f.write_str("it didn't answer in time"),
            Failure::Threw(message) => f.write_str(message),
            Failure::Gone(why) => f.write_str(why),
        }
    }
}

struct Tab {
    child: Arc<Mutex<Child>>,
    pid: u32,
    input: ChildStdin,
    lines: Receiver<String>,
    asked: u64,
    folder: PathBuf,
}

impl Tab {
    /// Tab. in a folder of its own, with nothing from this person or machine, headless, network denied, on a blank page.
    fn start(program: &Path) -> io::Result<Tab> {
        let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or(0);
        let folder = env::temp_dir().join(format!("paisley-tab-{}-{stamp}", std::process::id()));
        for part in ["home", "data", "run"] {
            fs::create_dir_all(folder.join(part))?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(folder.join("run"), fs::Permissions::from_mode(0o700))?;
        }
        fs::write(folder.join("policy.json"), POLICY)?;
        let mut child = Command::new(program)
            .args(["--mcp", "--ephemeral", "--policy"])
            .arg(folder.join("policy.json"))
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", folder.join("home"))
            .env("XDG_DATA_HOME", folder.join("data"))
            .env("XDG_RUNTIME_DIR", folder.join("run"))
            .env("TMPDIR", folder.join("run"))
            .env("KM_AUDIO", "0")
            .env("KM_NO_PING", "1")
            .env("KM_NO_UPDATE_CHECK", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let output = child.stdout.take().expect("stdout is piped");
        let input = child.stdin.take().expect("stdin is piped");
        let (lines_in, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let Ok(line) = line else { return };
                if lines_in.send(line).is_err() {
                    return;
                }
            }
        });
        let pid = child.id();
        let mut tab = Tab { child: Arc::new(Mutex::new(child)), pid, input, lines, asked: 0, folder };
        let deadline = Instant::now() + Duration::from_secs(10);
        let hello =
            r#"{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"paisley","version":"1"}}"#;
        let ready = tab.ask("initialize", hello, deadline).and_then(|_| {
            tab.write(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)?;
            let blank = r#"{"name":"navigate","arguments":{"url":"about:blank","settle":false,"timeout_ms":10000}}"#;
            tab.ask("tools/call", blank, deadline)
        });
        ready.map_err(|failure| io::Error::other(failure.to_string()))?;
        Ok(tab)
    }

    fn write(&mut self, line: &str) -> Result<(), Failure> {
        writeln!(self.input, "{line}")
            .and_then(|()| self.input.flush())
            .map_err(|error| Failure::Gone(error.to_string()))
    }

    /// One request and its answer's `result`.
    fn ask(&mut self, method: &str, params: &str, deadline: Instant) -> Result<Json, Failure> {
        self.asked += 1;
        let id = self.asked;
        self.write(&format!(r#"{{"jsonrpc":"2.0","id":{id},"method":{},"params":{params}}}"#, json_string(method)))?;
        loop {
            let wait = deadline.saturating_duration_since(Instant::now());
            let line = match self.lines.recv_timeout(wait) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => return Err(Failure::Slow),
                Err(RecvTimeoutError::Disconnected) => return Err(Failure::Gone("it closed its output".into())),
            };
            let answer = Json::parse(&line).ok_or_else(|| Failure::Gone("it said something that isn't JSON".into()))?;
            if answer.get("id") != Some(&Json::Num(id as f64)) {
                continue; // a notification
            }
            return match (answer.get("result"), answer.get("error")) {
                (Some(result), None) => Ok(result.clone()),
                _ => Err(Failure::Gone("it refused a request".into())),
            };
        }
    }

    /// Let the page and its worker run for a moment.
    fn pause(&mut self, deadline: Instant) -> Result<(), Failure> {
        self.ask("tools/call", r#"{"name":"wait_for","arguments":{"condition":"ms","ms":1}}"#, deadline).map(drop)
    }

    /// The value of an expression; a promise is waited for.
    fn eval(&mut self, expression: &str, deadline: Instant) -> Result<Json, Failure> {
        let millis = deadline.saturating_duration_since(Instant::now()).as_millis() + 1_000;
        let params = format!(
            r#"{{"name":"eval_js","arguments":{{"expression":{},"timeout_ms":{millis}}}}}"#,
            json_string(expression)
        );
        let result = self.ask("tools/call", &params, deadline)?;
        let text = match result.get("content") {
            Some(Json::Arr(content)) => content.iter().find_map(|part| match part.get("text") {
                Some(Json::Str(text)) => Some(text.clone()),
                _ => None,
            }),
            _ => None,
        };
        let outcome =
            text.as_deref().and_then(Json::parse).ok_or_else(|| Failure::Gone("its answer has no value".into()))?;
        match (outcome.get("ok"), outcome.get("value"), outcome.get("error")) {
            (Some(Json::Bool(true)), value, _) => Ok(value.cloned().unwrap_or(Json::Null)),
            (_, _, Some(Json::Str(error))) if error.contains("timed out") => Err(Failure::Slow),
            (_, _, Some(Json::Str(error))) => Err(Failure::Threw(error.clone())),
            _ => Err(Failure::Gone("its answer has no value".into())),
        }
    }
}

impl Drop for Tab {
    fn drop(&mut self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = fs::remove_dir_all(&self.folder);
    }
}

// ==========================================================================================
// --- JSON --- tag:JSON
// ==========================================================================================

#[derive(Clone, Debug, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, value)| value),
            _ => None,
        }
    }

    /// The whole text has to be one value; anything else is `None`.
    fn parse(text: &str) -> Option<Json> {
        let mut parser = Parser { chars: text.chars().collect(), at: 0, depth: 0 };
        let value = parser.value()?;
        parser.space();
        (parser.at == parser.chars.len()).then_some(value)
    }
}

struct Parser {
    chars: Vec<char>,
    at: usize,
    depth: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.at += 1;
        Some(c)
    }

    fn space(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.at += 1;
        }
    }

    fn word(&mut self, word: &str, value: Json) -> Option<Json> {
        word.chars().all(|c| self.next() == Some(c)).then_some(value)
    }

    fn value(&mut self) -> Option<Json> {
        self.space();
        self.depth += 1;
        if self.depth > 64 {
            return None;
        }
        let value = match self.peek()? {
            'n' => self.word("null", Json::Null),
            't' => self.word("true", Json::Bool(true)),
            'f' => self.word("false", Json::Bool(false)),
            '"' => self.string().map(Json::Str),
            '[' => {
                self.at += 1;
                let mut items = Vec::new();
                self.space();
                if self.peek() == Some(']') {
                    self.at += 1;
                } else {
                    loop {
                        items.push(self.value()?);
                        self.space();
                        match self.next()? {
                            ',' => {}
                            ']' => break,
                            _ => return None,
                        }
                    }
                }
                Some(Json::Arr(items))
            }
            '{' => {
                self.at += 1;
                let mut fields = Vec::new();
                self.space();
                if self.peek() == Some('}') {
                    self.at += 1;
                } else {
                    loop {
                        self.space();
                        let name = self.string()?;
                        self.space();
                        if self.next()? != ':' {
                            return None;
                        }
                        fields.push((name, self.value()?));
                        self.space();
                        match self.next()? {
                            ',' => {}
                            '}' => break,
                            _ => return None,
                        }
                    }
                }
                Some(Json::Obj(fields))
            }
            _ => self.number(),
        };
        self.depth -= 1;
        value
    }

    fn number(&mut self) -> Option<Json> {
        let start = self.at;
        while matches!(self.peek(), Some('-' | '+' | '.' | 'e' | 'E' | '0'..='9')) {
            self.at += 1;
        }
        let text: String = self.chars.get(start..self.at)?.iter().collect();
        text.parse().ok().map(Json::Num)
    }

    fn string(&mut self) -> Option<String> {
        if self.next()? != '"' {
            return None;
        }
        let mut out = String::new();
        loop {
            match self.next()? {
                '"' => return Some(out),
                '\\' => match self.next()? {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    '/' => out.push('/'),
                    'b' => out.push('\u{8}'),
                    'f' => out.push('\u{c}'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    'u' => {
                        let first = self.hex4()?;
                        let unit = if (0xd800..0xdc00).contains(&first)
                            && self.chars.get(self.at..self.at + 2) == Some(&['\\', 'u'])
                        {
                            self.at += 2;
                            let second = self.hex4()?;
                            0x10000 + ((first - 0xd800) << 10) + (second.wrapping_sub(0xdc00) & 0x3ff)
                        } else {
                            first
                        };
                        out.push(char::from_u32(unit).unwrap_or('\u{fffd}'));
                    }
                    _ => return None,
                },
                c if (c as u32) < 0x20 => return None,
                c => out.push(c),
            }
        }
    }

    fn hex4(&mut self) -> Option<u32> {
        let mut value = 0;
        for _ in 0..4 {
            value = value * 16 + self.next()?.to_digit(16)?;
        }
        Some(value)
    }
}

/// A JSON string. Everything outside printable ASCII is escaped, so bytes carried as characters arrive unchanged.
fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            ' '..='~' => out.push(c),
            _ => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_reads_what_tab_writes() {
        let answer =
            Json::parse(r#"{"id":3,"result":{"content":[{"text":"{\"ok\":true,\"value\":[\"a\\u0001\u00ff\"]}"}]}}"#);
        let text = answer.as_ref().and_then(|a| a.get("result")).and_then(|r| r.get("content"));
        assert!(matches!(text, Some(Json::Arr(_))), "{answer:?}");
        assert_eq!(
            Json::parse(r#"{"ok":true,"value":["a\u0001ÿ"]}"#).and_then(|v| v.get("value").cloned()),
            Some(Json::Arr(vec![Json::Str("a\u{1}ÿ".into())]))
        );
        assert_eq!(Json::parse(r#"["\ud83d\ude00"]"#), Some(Json::Arr(vec![Json::Str("😀".into())])));
        for bad in ["", "{", "[1,]", r#"{"a" 1}"#, "nul", "[1] 2", "\"a\u{1}\""] {
            assert_eq!(Json::parse(bad), None, "{bad:?}");
        }
    }

    /// With `PAISLEY_TEST_TAB` set to a Tab. program: even a script that has `fetch` and `import` reaches nothing.
    #[test]
    fn tab_reaches_no_network() {
        let Some(program) = env::var_os("PAISLEY_TEST_TAB").filter(|program| !program.is_empty()) else { return };
        let mut tab = Tab::start(Path::new(&program)).expect("Tab. starts");
        let deadline = Instant::now() + Duration::from_secs(20);
        let leave = "Promise.all([fetch('https://example.com/').then(() => 'fetched', () => 'refused'), \
            import('https://example.com/x.js').then(() => 'loaded', () => 'refused')]).then((r) => r.join())";
        assert_eq!(tab.eval(leave, deadline).ok(), Some(Json::Str("refused,refused".into())));
    }

    #[test]
    fn json_strings_round_trip_bytes() {
        let bytes: String = (0u8..=255).map(char::from).collect();
        assert_eq!(Json::parse(&json_string(&bytes)), Some(Json::Str(bytes)));
    }
}

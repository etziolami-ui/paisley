// Generated from spec/paisley.wit by `cargo run -p paisley-gen`. Do not edit.

use crate::{DecodeError, Function, Param, Reader, Ty, Wire};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorCode {
    /// The person didn't approve the permission this call needs.
    NotAllowed = 0,
    /// This browser doesn't have this call.
    NotSupported = 1,
    BadArgument = 2,
    /// Over one of the browser's limits. Nothing was changed.
    TooMany = 3,
    Failed = 4,
}

impl ErrorCode {
    /// The names in `paisley.wit`, in the same order.
    pub const NAMES: &'static [&'static str] = &["not-allowed", "not-supported", "bad-argument", "too-many", "failed"];
}

impl Wire for ErrorCode {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(*self as u8);
    }

    fn decode(input: &mut Reader) -> Result<Self, DecodeError> {
        match u8::decode(input)? {
            0 => Ok(ErrorCode::NotAllowed),
            1 => Ok(ErrorCode::NotSupported),
            2 => Ok(ErrorCode::BadArgument),
            3 => Ok(ErrorCode::TooMany),
            4 => Ok(ErrorCode::Failed),
            _ => Err(DecodeError("unknown error-code")),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Error {
    pub code: ErrorCode,
    pub message: String,
}

impl Wire for Error {
    fn encode(&self, out: &mut Vec<u8>) {
        self.code.encode(out);
        self.message.encode(out);
    }

    fn decode(input: &mut Reader) -> Result<Self, DecodeError> {
        Ok(Error {
            code: Wire::decode(input)?,
            message: Wire::decode(input)?,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Limits {
    /// The most memory one plugin process may allocate.
    pub memory_bytes: u64,
    /// The longest a plugin may run without giving up control.
    pub turn_millis: u32,
}

impl Wire for Limits {
    fn encode(&self, out: &mut Vec<u8>) {
        self.memory_bytes.encode(out);
        self.turn_millis.encode(out);
    }

    fn decode(input: &mut Reader) -> Result<Self, DecodeError> {
        Ok(Limits {
            memory_bytes: Wire::decode(input)?,
            turn_millis: Wire::decode(input)?,
        })
    }
}

/// Always the first message, and the first one after `restarted`.
#[derive(Clone, Debug, PartialEq)]
pub struct Hello {
    pub version: u32,
    pub limits: Limits,
}

impl Wire for Hello {
    fn encode(&self, out: &mut Vec<u8>) {
        self.version.encode(out);
        self.limits.encode(out);
    }

    fn decode(input: &mut Reader) -> Result<Self, DecodeError> {
        Ok(Hello {
            version: Wire::decode(input)?,
            limits: Wire::decode(input)?,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Start {
    /// Chosen by the browser. It names the plugin in every later message.
    pub plugin: u32,
    /// Its ending says what `source` is: `.ts`, `.js` or `.wasm`.
    pub file_name: String,
    pub source: Vec<u8>,
}

impl Wire for Start {
    fn encode(&self, out: &mut Vec<u8>) {
        self.plugin.encode(out);
        self.file_name.encode(out);
        self.source.encode(out);
    }

    fn decode(input: &mut Reader) -> Result<Self, DecodeError> {
        Ok(Start {
            plugin: Wire::decode(input)?,
            file_name: Wire::decode(input)?,
            source: Wire::decode(input)?,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reply {
    pub plugin: u32,
    pub call: u32,
    /// The call's result as bytes, or why it failed.
    pub outcome: Result<Vec<u8>, Error>,
}

impl Wire for Reply {
    fn encode(&self, out: &mut Vec<u8>) {
        self.plugin.encode(out);
        self.call.encode(out);
        self.outcome.encode(out);
    }

    fn decode(input: &mut Reader) -> Result<Self, DecodeError> {
        Ok(Reply {
            plugin: Wire::decode(input)?,
            call: Wire::decode(input)?,
            outcome: Wire::decode(input)?,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ToSidecar {
    Hello(Hello),
    Start(Start),
    /// Stop this plugin and forget it.
    Stop(u32),
    Reply(Reply),
}

impl Wire for ToSidecar {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            ToSidecar::Hello(value) => {
                out.push(0);
                value.encode(out);
            }
            ToSidecar::Start(value) => {
                out.push(1);
                value.encode(out);
            }
            ToSidecar::Stop(value) => {
                out.push(2);
                value.encode(out);
            }
            ToSidecar::Reply(value) => {
                out.push(3);
                value.encode(out);
            }
        }
    }

    fn decode(input: &mut Reader) -> Result<Self, DecodeError> {
        match u8::decode(input)? {
            0 => Ok(ToSidecar::Hello(Wire::decode(input)?)),
            1 => Ok(ToSidecar::Start(Wire::decode(input)?)),
            2 => Ok(ToSidecar::Stop(Wire::decode(input)?)),
            3 => Ok(ToSidecar::Reply(Wire::decode(input)?)),
            _ => Err(DecodeError("unknown to-sidecar")),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PluginCall {
    /// Filled in by the sidecar. A plugin can't say who it is.
    pub plugin: u32,
    pub call: u32,
    /// The part and the function, such as `requests.block`.
    pub name: String,
    pub arguments: Vec<u8>,
}

impl Wire for PluginCall {
    fn encode(&self, out: &mut Vec<u8>) {
        self.plugin.encode(out);
        self.call.encode(out);
        self.name.encode(out);
        self.arguments.encode(out);
    }

    fn decode(input: &mut Reader) -> Result<Self, DecodeError> {
        Ok(PluginCall {
            plugin: Wire::decode(input)?,
            call: Wire::decode(input)?,
            name: Wire::decode(input)?,
            arguments: Wire::decode(input)?,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Log {
    pub plugin: u32,
    pub text: String,
}

impl Wire for Log {
    fn encode(&self, out: &mut Vec<u8>) {
        self.plugin.encode(out);
        self.text.encode(out);
    }

    fn decode(input: &mut Reader) -> Result<Self, DecodeError> {
        Ok(Log {
            plugin: Wire::decode(input)?,
            text: Wire::decode(input)?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    /// It ran to the end with nothing left to wait for. Its rules stay in force.
    Finished = 0,
    /// It threw an error that it didn't catch.
    Threw = 1,
    TooSlow = 2,
    OutOfMemory = 3,
    Crashed = 4,
}

impl StopReason {
    /// The names in `paisley.wit`, in the same order.
    pub const NAMES: &'static [&'static str] = &["finished", "threw", "too-slow", "out-of-memory", "crashed"];
}

impl Wire for StopReason {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(*self as u8);
    }

    fn decode(input: &mut Reader) -> Result<Self, DecodeError> {
        match u8::decode(input)? {
            0 => Ok(StopReason::Finished),
            1 => Ok(StopReason::Threw),
            2 => Ok(StopReason::TooSlow),
            3 => Ok(StopReason::OutOfMemory),
            4 => Ok(StopReason::Crashed),
            _ => Err(DecodeError("unknown stop-reason")),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stopped {
    pub plugin: u32,
    pub reason: StopReason,
    pub message: String,
    /// The sidecar is starting it again by itself, which it does once.
    pub will_restart: bool,
}

impl Wire for Stopped {
    fn encode(&self, out: &mut Vec<u8>) {
        self.plugin.encode(out);
        self.reason.encode(out);
        self.message.encode(out);
        self.will_restart.encode(out);
    }

    fn decode(input: &mut Reader) -> Result<Self, DecodeError> {
        Ok(Stopped {
            plugin: Wire::decode(input)?,
            reason: Wire::decode(input)?,
            message: Wire::decode(input)?,
            will_restart: Wire::decode(input)?,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ToBrowser {
    /// The sidecar is ready. Carries its version of this file.
    Hello(u32),
    /// The sidecar crashed and came back empty. Send `hello` again, then `start` for each running plugin.
    Restarted,
    Call(PluginCall),
    Log(Log),
    Stopped(Stopped),
}

impl Wire for ToBrowser {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            ToBrowser::Hello(value) => {
                out.push(0);
                value.encode(out);
            }
            ToBrowser::Restarted => out.push(1),
            ToBrowser::Call(value) => {
                out.push(2);
                value.encode(out);
            }
            ToBrowser::Log(value) => {
                out.push(3);
                value.encode(out);
            }
            ToBrowser::Stopped(value) => {
                out.push(4);
                value.encode(out);
            }
        }
    }

    fn decode(input: &mut Reader) -> Result<Self, DecodeError> {
        match u8::decode(input)? {
            0 => Ok(ToBrowser::Hello(Wire::decode(input)?)),
            1 => Ok(ToBrowser::Restarted),
            2 => Ok(ToBrowser::Call(Wire::decode(input)?)),
            3 => Ok(ToBrowser::Log(Wire::decode(input)?)),
            4 => Ok(ToBrowser::Stopped(Wire::decode(input)?)),
            _ => Err(DecodeError("unknown to-browser")),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub file_name: String,
    pub source: Vec<u8>,
    pub limits: Limits,
}

impl Wire for Run {
    fn encode(&self, out: &mut Vec<u8>) {
        self.file_name.encode(out);
        self.source.encode(out);
        self.limits.encode(out);
    }

    fn decode(input: &mut Reader) -> Result<Self, DecodeError> {
        Ok(Run {
            file_name: Wire::decode(input)?,
            source: Wire::decode(input)?,
            limits: Wire::decode(input)?,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub call: u32,
    pub outcome: Result<Vec<u8>, Error>,
}

impl Wire for Answer {
    fn encode(&self, out: &mut Vec<u8>) {
        self.call.encode(out);
        self.outcome.encode(out);
    }

    fn decode(input: &mut Reader) -> Result<Self, DecodeError> {
        Ok(Answer {
            call: Wire::decode(input)?,
            outcome: Wire::decode(input)?,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ToPlugin {
    Run(Run),
    Answer(Answer),
}

impl Wire for ToPlugin {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            ToPlugin::Run(value) => {
                out.push(0);
                value.encode(out);
            }
            ToPlugin::Answer(value) => {
                out.push(1);
                value.encode(out);
            }
        }
    }

    fn decode(input: &mut Reader) -> Result<Self, DecodeError> {
        match u8::decode(input)? {
            0 => Ok(ToPlugin::Run(Wire::decode(input)?)),
            1 => Ok(ToPlugin::Answer(Wire::decode(input)?)),
            _ => Err(DecodeError("unknown to-plugin")),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LocalCall {
    pub call: u32,
    pub name: String,
    pub arguments: Vec<u8>,
}

impl Wire for LocalCall {
    fn encode(&self, out: &mut Vec<u8>) {
        self.call.encode(out);
        self.name.encode(out);
        self.arguments.encode(out);
    }

    fn decode(input: &mut Reader) -> Result<Self, DecodeError> {
        Ok(LocalCall {
            call: Wire::decode(input)?,
            name: Wire::decode(input)?,
            arguments: Wire::decode(input)?,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum FromPlugin {
    Call(LocalCall),
    Log(String),
    /// It gave up control and is waiting for an answer.
    Waiting,
    Finished,
    Threw(String),
    TooSlow,
}

impl Wire for FromPlugin {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            FromPlugin::Call(value) => {
                out.push(0);
                value.encode(out);
            }
            FromPlugin::Log(value) => {
                out.push(1);
                value.encode(out);
            }
            FromPlugin::Waiting => out.push(2),
            FromPlugin::Finished => out.push(3),
            FromPlugin::Threw(value) => {
                out.push(4);
                value.encode(out);
            }
            FromPlugin::TooSlow => out.push(5),
        }
    }

    fn decode(input: &mut Reader) -> Result<Self, DecodeError> {
        match u8::decode(input)? {
            0 => Ok(FromPlugin::Call(Wire::decode(input)?)),
            1 => Ok(FromPlugin::Log(Wire::decode(input)?)),
            2 => Ok(FromPlugin::Waiting),
            3 => Ok(FromPlugin::Finished),
            4 => Ok(FromPlugin::Threw(Wire::decode(input)?)),
            5 => Ok(FromPlugin::TooSlow),
            _ => Err(DecodeError("unknown from-plugin")),
        }
    }
}

/// Every permission a plugin can ask for.
pub static PERMISSIONS: &[&str] = &["requests:block"];

/// Every call, with what the plugin process needs to convert its arguments.
pub static CALLS: &[Function] = &[
    Function {
        part: "requests",
        name: "block",
        full_name: "requests.block",
        needs: "requests:block",
        params: &[Param { name: "patterns", ty: Ty::List(&Ty::String) }],
        result: None,
    },
];

/// A call with its arguments decoded.
#[derive(Clone, Debug, PartialEq)]
pub enum Call {
    /// Refuse every request whose address matches one of these patterns.
    ///
    /// Patterns look like `*://*.example.com/*`. The browser keeps the rules and checks them itself, so they
    /// stay in force after the plugin has finished. Either every pattern is accepted or none is.
    ///
    /// Needs: requests:block
    RequestsBlock {
        patterns: Vec<String>,
    },
}

impl Call {
    /// `None` when this version doesn't have a call with that name.
    pub fn decode(name: &str, arguments: &[u8]) -> Result<Option<Call>, DecodeError> {
        let input = &mut Reader::new(arguments);
        let call = match name {
            "requests.block" => Call::RequestsBlock {
                patterns: Wire::decode(input)?,
            },
            _ => return Ok(None),
        };
        input.finish()?;
        Ok(Some(call))
    }
}

//! Paisley's messages and how they become bytes. `spec/SPEC.md` describes the format for other languages.
//!
//! INDEX (find a section with `grep tag:NAME`)
//!   tag:WIRE    the `Wire` trait: numbers are little-endian, lists and strings start with a u32 count
//!   tag:FRAMES  one message on a pipe: a u32 length, then that many bytes
//!   tag:TYPES   descriptions of the calls, used to convert JavaScript values

#[rustfmt::skip]
mod generated;
pub use generated::*;

use std::{
    fmt,
    io::{self, Read, Write},
};

/// Sent in `hello`. Raised when a change to `paisley.wit` would confuse the other side.
pub const VERSION: u32 = 1;

/// The one argument that the sidecar gives an engine program. A browser that sees it runs one plugin instead of opening
/// a window, so a browser can be its own engine.
pub const ENGINE_FLAG: &str = "--paisley-engine";

/// How an engine program exits when a plugin reaches its memory limit, so the sidecar can say why it stopped.
pub const OUT_OF_MEMORY: i32 = 77;

/// The largest message either side accepts.
pub const MAX_FRAME: usize = 16 << 20;

// ==========================================================================================
// --- WIRE --- tag:WIRE
// ==========================================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodeError(pub &'static str);

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for DecodeError {}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

pub struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Reader { rest: bytes }
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], DecodeError> {
        let (taken, rest) = self.rest.split_at_checked(count).ok_or(DecodeError("message is cut short"))?;
        self.rest = rest;
        Ok(taken)
    }

    /// Bytes left over mean the two sides disagree about the format.
    pub fn finish(&self) -> Result<(), DecodeError> {
        if self.rest.is_empty() {
            Ok(())
        } else {
            Err(DecodeError("message has extra bytes"))
        }
    }
}

pub trait Wire: Sized {
    fn encode(&self, out: &mut Vec<u8>);
    fn decode(input: &mut Reader) -> Result<Self, DecodeError>;

    fn encode_list(items: &[Self], out: &mut Vec<u8>) {
        for item in items {
            item.encode(out);
        }
    }

    fn decode_list(count: usize, input: &mut Reader) -> Result<Vec<Self>, DecodeError> {
        // No reservation: `count` comes from the other side and may be a lie.
        (0..count).map(|_| Self::decode(input)).collect()
    }
}

pub fn to_bytes(value: &impl Wire) -> Vec<u8> {
    let mut out = Vec::new();
    value.encode(&mut out);
    out
}

pub fn from_bytes<T: Wire>(bytes: &[u8]) -> Result<T, DecodeError> {
    let input = &mut Reader::new(bytes);
    let value = T::decode(input)?;
    input.finish()?;
    Ok(value)
}

macro_rules! numbers {
    ($($ty:ty),*) => {$(
        impl Wire for $ty {
            fn encode(&self, out: &mut Vec<u8>) {
                out.extend_from_slice(&self.to_le_bytes());
            }

            fn decode(input: &mut Reader) -> Result<Self, DecodeError> {
                let bytes = input.take(size_of::<$ty>())?;
                Ok(<$ty>::from_le_bytes(bytes.try_into().expect("take returns the size asked for")))
            }
        }
    )*};
}
numbers!(u32, u64, f64);

impl Wire for u8 {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(*self);
    }

    fn decode(input: &mut Reader) -> Result<Self, DecodeError> {
        Ok(input.take(1)?[0])
    }

    fn encode_list(items: &[Self], out: &mut Vec<u8>) {
        out.extend_from_slice(items);
    }

    fn decode_list(count: usize, input: &mut Reader) -> Result<Vec<Self>, DecodeError> {
        input.take(count).map(<[u8]>::to_vec)
    }
}

impl Wire for bool {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(*self as u8);
    }

    fn decode(input: &mut Reader) -> Result<Self, DecodeError> {
        match u8::decode(input)? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(DecodeError("a bool is neither 0 nor 1")),
        }
    }
}

impl Wire for () {
    fn encode(&self, _: &mut Vec<u8>) {}

    fn decode(_: &mut Reader) -> Result<Self, DecodeError> {
        Ok(())
    }
}

impl Wire for String {
    fn encode(&self, out: &mut Vec<u8>) {
        (self.len() as u32).encode(out);
        out.extend_from_slice(self.as_bytes());
    }

    fn decode(input: &mut Reader) -> Result<Self, DecodeError> {
        String::from_utf8(Wire::decode(input)?).map_err(|_| DecodeError("a string is not UTF-8"))
    }
}

impl<T: Wire> Wire for Vec<T> {
    fn encode(&self, out: &mut Vec<u8>) {
        (self.len() as u32).encode(out);
        T::encode_list(self, out);
    }

    fn decode(input: &mut Reader) -> Result<Self, DecodeError> {
        let count = u32::decode(input)? as usize;
        T::decode_list(count, input)
    }
}

impl<T: Wire> Wire for Option<T> {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(self.is_some() as u8);
        if let Some(value) = self {
            value.encode(out);
        }
    }

    fn decode(input: &mut Reader) -> Result<Self, DecodeError> {
        bool::decode(input)?.then(|| T::decode(input)).transpose()
    }
}

/// Success is 0 and failure is 1, the order WIT lists them in.
impl<T: Wire, E: Wire> Wire for Result<T, E> {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(self.is_err() as u8);
        match self {
            Ok(value) => value.encode(out),
            Err(error) => error.encode(out),
        }
    }

    fn decode(input: &mut Reader) -> Result<Self, DecodeError> {
        if bool::decode(input)? {
            E::decode(input).map(Err)
        } else {
            T::decode(input).map(Ok)
        }
    }
}

// ==========================================================================================
// --- FRAMES --- tag:FRAMES
// ==========================================================================================

/// Written with one call, so a reader never sees half of a small message from a process that died.
pub fn write_frame(pipe: &mut impl Write, body: &[u8]) -> io::Result<()> {
    if body.len() > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "message is too large"));
    }
    let mut frame = Vec::with_capacity(4 + body.len());
    (body.len() as u32).encode(&mut frame);
    frame.extend_from_slice(body);
    pipe.write_all(&frame)?;
    pipe.flush()
}

pub fn send(pipe: &mut impl Write, message: &impl Wire) -> io::Result<()> {
    write_frame(pipe, &to_bytes(message))
}

/// `None` when the other side has closed the pipe between messages.
pub fn read_frame(pipe: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut length = [0; 4];
    let mut filled = 0;
    while filled < 4 {
        match pipe.read(&mut length[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(count) => filled += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    let length = u32::from_le_bytes(length) as usize;
    if length > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "message is too large"));
    }
    let mut body = Vec::new();
    pipe.take(length as u64).read_to_end(&mut body)?;
    if body.len() < length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(Some(body))
}

/// `None` at the end of the pipe. A message that doesn't decode is an error.
pub fn receive<T: Wire>(pipe: &mut impl Read) -> io::Result<Option<T>> {
    read_frame(pipe)?
        .map(|body| from_bytes(&body).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error)))
        .transpose()
}

// ==========================================================================================
// --- TYPES --- tag:TYPES
// ==========================================================================================

/// One call, as the plugin process sees it.
pub struct Function {
    pub part: &'static str,
    pub name: &'static str,
    /// `part.name`, which is what `call.name` carries.
    pub full_name: &'static str,
    pub needs: &'static str,
    pub params: &'static [Param],
    pub result: Option<Ty>,
}

pub struct Param {
    pub name: &'static str,
    pub ty: Ty,
}

pub enum Ty {
    Bool,
    U32,
    F64,
    String,
    List(&'static Ty),
    Option(&'static Ty),
    Record(&'static [Param]),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> ToBrowser {
        ToBrowser::Call(PluginCall {
            plugin: 7,
            call: 9,
            name: "requests.block".into(),
            arguments: to_bytes(&vec!["é".to_string(), String::new()]),
        })
    }

    #[test]
    fn messages_survive_a_round_trip() {
        let refused = Error { code: ErrorCode::NotAllowed, message: "no".into() };
        let reply = ToSidecar::Reply(Reply { plugin: 1, call: 2, outcome: Err(refused) });
        assert_eq!(from_bytes::<ToSidecar>(&to_bytes(&reply)), Ok(reply));
        assert_eq!(from_bytes::<ToBrowser>(&to_bytes(&sample())), Ok(sample()));
    }

    #[test]
    fn the_bytes_match_the_spec() {
        let hello = ToSidecar::Hello(Hello { version: 1, limits: Limits { memory_bytes: 2, turn_millis: 3 } });
        assert_eq!(to_bytes(&hello), [0, 1, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0]);
        assert_eq!(to_bytes(&"hé".to_string()), [3, 0, 0, 0, b'h', 0xc3, 0xa9]);
        assert_eq!(to_bytes(&ToBrowser::Restarted), [1]);
    }

    #[test]
    fn broken_messages_are_errors_not_panics() {
        let bytes = to_bytes(&sample());
        for end in 0..bytes.len() {
            assert!(from_bytes::<ToBrowser>(&bytes[..end]).is_err(), "cut at {end}");
        }
        for index in 0..bytes.len() {
            for value in [0, 1, 0x7f, 0xff] {
                let mut changed = bytes.clone();
                changed[index] = value;
                let _ = from_bytes::<ToBrowser>(&changed);
            }
        }
        let mut longer = bytes;
        longer.push(0);
        assert!(from_bytes::<ToBrowser>(&longer).is_err());
    }

    #[test]
    fn frames_end_cleanly_or_fail() {
        let mut pipe = Vec::new();
        write_frame(&mut pipe, b"one").unwrap();
        write_frame(&mut pipe, b"").unwrap();
        let mut reader = &pipe[..];
        assert_eq!(read_frame(&mut reader).unwrap().unwrap(), b"one");
        assert_eq!(read_frame(&mut reader).unwrap().unwrap(), b"");
        assert!(read_frame(&mut reader).unwrap().is_none());
        assert!(read_frame(&mut &pipe[..5]).is_err());
        assert!(read_frame(&mut &u32::MAX.to_le_bytes()[..]).is_err());
    }
}

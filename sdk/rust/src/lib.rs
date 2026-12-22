//! Write a Paisley plugin in Rust. It becomes one `.wasm` file that runs in every browser with Paisley.
//!
//! ```ignore
//! use paisley_plugin::{plugin, requests, Error};
//!
//! plugin!({ name: "No ads", needs: ["requests:block"] }, main);
//!
//! async fn main() -> Result<(), Error> {
//!     requests::block(&["*://*.ads.example/*"]).await
//! }
//! ```
//!
//! INDEX (find a section with `grep tag:NAME`)
//!   tag:PLUGIN  the macro that names the plugin and starts it
//!   tag:CALLS   a call and its answer
//!   tag:HOST    the functions the browser provides, and the ones it calls

#[rustfmt::skip]
mod generated;
pub use generated::*;
pub use paisley_wire::{Error, ErrorCode};

use paisley_wire::{from_bytes, Wire};
use std::{
    cell::RefCell,
    collections::HashMap,
    fmt,
    future::Future,
    marker::PhantomData,
    pin::Pin,
    task::{Context, Poll, Waker},
};

// ==========================================================================================
// --- PLUGIN --- tag:PLUGIN
// ==========================================================================================

/// Says what the plugin is, and which async function to run. Only plain values are allowed in the first part.
#[macro_export]
macro_rules! plugin {
    ({ $($about:tt)* }, $main:path) => {
        const _: () = {
            const TEXT: &[u8] = stringify!({ $($about)* }).as_bytes();
            /// Browsers read this without running the plugin.
            #[used]
            #[cfg_attr(target_arch = "wasm32", link_section = "paisley")]
            static ABOUT: [u8; TEXT.len()] = {
                let mut bytes = [0; TEXT.len()];
                let mut index = 0;
                while index < bytes.len() {
                    bytes[index] = TEXT[index];
                    index += 1;
                }
                bytes
            };

            #[no_mangle]
            extern "C" fn paisley_start() {
                $crate::start(async { $main().await.map_err(|error| error.to_string()) });
            }
        };
    };
}

/// Print a line to the browser's log for this plugin.
#[macro_export]
macro_rules! log {
    ($($text:tt)*) => { $crate::print(&format!($($text)*)) };
}

type Task = Pin<Box<dyn Future<Output = Result<(), String>>>>;

thread_local! {
    static TASK: RefCell<Option<Task>> = const { RefCell::new(None) };
    static ANSWERS: RefCell<HashMap<u32, Vec<u8>>> = RefCell::default();
}

#[doc(hidden)]
pub fn start(task: impl Future<Output = Result<(), String>> + 'static) {
    std::panic::set_hook(Box::new(|panic| host::fail(&panic.to_string())));
    TASK.set(Some(Box::pin(task)));
    resume();
}

/// Run until the plugin has to wait for an answer.
fn resume() {
    let Some(mut task) = TASK.take() else {
        return;
    };
    match task.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Pending => TASK.set(Some(task)),
        Poll::Ready(Ok(())) => {}
        Poll::Ready(Err(message)) => host::fail(&message),
    }
}

// ==========================================================================================
// --- CALLS --- tag:CALLS
// ==========================================================================================

/// The answer to a call. The call is made right away, and `.await` waits for what the browser says.
#[must_use = "without `.await`, nobody notices when the browser refuses"]
pub struct Answer<T> {
    call: u32,
    result: PhantomData<fn() -> T>,
}

fn call<T>(name: &str, arguments: &[u8]) -> Answer<T> {
    Answer { call: host::call(name, arguments), result: PhantomData }
}

impl<T: Wire> Future for Answer<T> {
    type Output = Result<T, Error>;

    fn poll(self: Pin<&mut Self>, _: &mut Context) -> Poll<Self::Output> {
        let Some(outcome) = ANSWERS.with_borrow_mut(|answers| answers.remove(&self.call)) else {
            return Poll::Pending;
        };
        let broken = |error: paisley_wire::DecodeError| Error { code: ErrorCode::Failed, message: error.to_string() };
        Poll::Ready(match from_bytes::<Result<Vec<u8>, Error>>(&outcome) {
            Ok(Ok(result)) => from_bytes(&result).map_err(broken),
            Ok(Err(error)) => Err(error),
            Err(error) => Err(broken(error)),
        })
    }
}

/// Print a line to the browser's log for this plugin. [`log!`] formats one first.
pub fn print(line: &str) {
    host::print(line);
}

impl<T> fmt::Debug for Answer<T> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Answer({})", self.call)
    }
}

// ==========================================================================================
// --- HOST --- tag:HOST
// ==========================================================================================

#[cfg(target_arch = "wasm32")]
mod host {
    #[link(wasm_import_module = "paisley")]
    extern "C" {
        #[link_name = "call"]
        fn paisley_call(name: *const u8, name_length: usize, arguments: *const u8, length: usize) -> u32;
        #[link_name = "print"]
        fn paisley_print(line: *const u8, length: usize);
        #[link_name = "fail"]
        fn paisley_fail(message: *const u8, length: usize) -> !;
    }

    // SAFETY, for all three: the browser only reads the bytes, and only during the call.
    pub fn call(name: &str, arguments: &[u8]) -> u32 {
        unsafe { paisley_call(name.as_ptr(), name.len(), arguments.as_ptr(), arguments.len()) }
    }

    pub fn print(line: &str) {
        unsafe { paisley_print(line.as_ptr(), line.len()) }
    }

    /// Ends the plugin with this message.
    pub fn fail(message: &str) -> ! {
        unsafe { paisley_fail(message.as_ptr(), message.len()) }
    }

    /// Room for an answer of this many bytes. `paisley_answer` takes it back.
    #[no_mangle]
    extern "C" fn paisley_buffer(length: usize) -> *mut u8 {
        Box::into_raw(vec![0_u8; length].into_boxed_slice()).cast()
    }

    #[no_mangle]
    extern "C" fn paisley_answer(call: u32, outcome: *mut u8, length: usize) {
        // SAFETY: this is the buffer that `paisley_buffer` made for this answer, with the same length.
        let outcome = unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(outcome, length)) };
        super::ANSWERS.with_borrow_mut(|answers| answers.insert(call, outcome.into()));
        super::resume();
    }
}

/// Outside a browser there is nobody to call. This lets a plugin's own unit tests compile.
#[cfg(not(target_arch = "wasm32"))]
mod host {
    pub fn call(name: &str, _: &[u8]) -> u32 {
        panic!("{name} only works in a browser. Try `paisley test`.")
    }

    pub fn print(line: &str) {
        println!("{line}");
    }

    pub fn fail(message: &str) {
        eprintln!("{message}");
    }
}

//! The memory limit. An engine program counts what it allocates and stops at the limit, because macOS doesn't
//! enforce the operating system's own one.
//!
//! Only with the `count-memory` feature, because it becomes the allocator of the whole program. It counts nothing until a
//! plugin sets a limit.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::{AtomicIsize, Ordering::Relaxed},
};

const NONE: isize = isize::MAX;

static LIMIT: AtomicIsize = AtomicIsize::new(NONE);
static USED: AtomicIsize = AtomicIsize::new(0);

pub fn set_memory_limit(bytes: u64) {
    LIMIT.store(bytes.try_into().unwrap_or(NONE), Relaxed);
}

struct Counting;

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[inline]
fn count(bytes: isize) {
    let limit = LIMIT.load(Relaxed);
    if limit != NONE && USED.fetch_add(bytes, Relaxed) + bytes > limit && bytes > 0 {
        extern "C" {
            fn _exit(code: i32) -> !;
        }
        // SAFETY: `_exit` takes any code, never returns and runs no other code, so it can't allocate again.
        unsafe { _exit(paisley_wire::OUT_OF_MEMORY) }
    }
}

// SAFETY: every request goes to the system allocator unchanged. This only adds up the sizes, which always fit in an
// `isize` because `Layout` makes sure of it.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size() as isize);
        System.alloc(layout)
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count(layout.size() as isize);
        System.alloc_zeroed(layout)
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count(size as isize - layout.size() as isize);
        System.realloc(block, layout, size)
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        count(-(layout.size() as isize));
        System.dealloc(block, layout)
    }
}

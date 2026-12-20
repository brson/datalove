//! Local runtime state.
//!
//! Contains the runtime state for single-threaded local execution,
//! including the allocator and any other runtime-specific state.

use datalove_rti::{LocalRtHandle, RtHeader};
use datalove_rtdt as rtdt;

use crate::c::impls::alloc::AllocLocal;
use crate::c::impls::instantiate::TyDescCache;
use crate::c::impls::shadow::ShadowStack;

// Crosses the ABI as an argument to `dtlv_rti_set_debug_mode`, so it is
// declared with the rest of the interface.
pub use datalove_rti::DebugOutputMode;

/// A runtime call that failed, having said why on the runtime
/// (`RtLocal::fail`): what a call that can fail returns inside the runtime,
/// and `RtStatus::Error` at its edge (`status`).
#[derive(Debug, PartialEq, Eq)]
#[must_use = "a failed call has to stop the program"]
pub struct Failed;

/// What a runtime call that can fail returns inside the runtime.
pub type RtResult<T = ()> = Result<T, Failed>;

/// A runtime call's result as the status an export returns.
#[inline(always)]
pub fn status(result: RtResult) -> crate::c::RtStatus {
    match result {
        Ok(()) => crate::c::RtStatus::Ok,
        Err(Failed) => crate::c::RtStatus::Error,
    }
}

/// Local runtime state.
///
/// Contains the allocator and other runtime-specific state needed
/// for single-threaded local execution.
/// `repr(C)` for the first field's sake: a handle points here, and what
/// outside this crate may assume about it is the `RtHeader` it starts with.
#[repr(C)]
pub struct RtLocal {
    /// The table riders call this runtime through, and what compiled code
    /// reads and writes in place. First, and it has to stay first.
    pub header: RtHeader,
    /// Local allocator.
    pub alloc: AllocLocal,
    /// Debug output mode.
    pub debug_output_mode: DebugOutputMode,
    /// Debug output buffer (when mode is Buffer).
    ///
    /// Each debuglog entry is appended with a newline.
    pub debug_buffer: String,
    /// Descriptors built from templates; see `instantiate`.
    pub tydesc_cache: TyDescCache,
    /// The chunks behind the shadow stack; its top and limit are in `header`.
    pub shadow: ShadowStack,
    /// Why the last call that failed did, if it said; see `dtlv_rti_fail`.
    pub failure: Option<String>,
}

impl RtLocal {
    /// Create a new local runtime.
    pub fn new() -> Box<RtLocal> {
        let mut header = RtHeader {
            table: &crate::abi_table::TABLE,
            abandoning: 0,
            stack_limit: native_stack_limit(),
            shadow_top: std::ptr::null_mut(),
            shadow_limit: std::ptr::null_mut(),
        };
        let shadow = ShadowStack::new(&mut header);
        Box::new(RtLocal {
            header,
            alloc: AllocLocal::new_raw(),
            debug_output_mode: DebugOutputMode::default(),
            debug_buffer: String::new(),
            tydesc_cache: TyDescCache::new(),
            shadow,
            failure: None,
        })
    }

    /// Free everything allocated, live or not, and start again: what a
    /// datalove error unwinds through is not destroyed a value at a time, so
    /// this is how it is freed. The shadow stack is emptied with it, since
    /// what unwound did not give its space back. Everything but the memory --
    /// the table, the debug mode and buffer, the stack limit -- is kept, and
    /// so are the descriptors built at run time, which describe types rather
    /// than values.
    ///
    /// # Safety
    ///
    /// Nothing may use a value this runtime allocated again.
    pub unsafe fn reset(&mut self) {
        unsafe { self.alloc.discard_all() };
        self.shadow.reset(&mut self.header);
        self.header.abandoning = 0;
        self.failure = None;
    }

    /// Fail the call under way for `message`: keep it for whoever reports the
    /// failure, and give the error to return; see `dtlv_rti_fail`.
    pub fn fail(&mut self, message: impl Into<String>) -> Failed {
        self.failure = Some(message.into());
        Failed
    }

    /// Allocate as `AllocLocal::alloc` does, failing the call under way if
    /// the memory cannot be had.
    #[inline(always)]
    #[cfg_attr(feature = "alloc-census", track_caller)]
    pub unsafe fn try_alloc(&mut self, size: u32, align: u32, count: rtdt::IndexRepr) -> RtResult<*mut u8> {
        let ptr = unsafe { self.alloc.alloc(size, align, count) };
        match ptr.is_null() {
            true => Err(self.out_of_memory()),
            false => Ok(ptr),
        }
    }

    /// Fail the call under way as out of memory.
    ///
    /// Also what a collection or an int that would grow past what its size
    /// counts fails with: it is treated as though the memory for it had been
    /// asked for and refused, so that the one failure a program is not told
    /// of in its types is running out of room. Under index-64 every such
    /// limit is past what an address space holds, and the two cannot be told
    /// apart.
    #[cold]
    #[inline(never)]
    pub fn out_of_memory(&mut self) -> Failed {
        self.fail("out of memory")
    }

    /// Shutdown the runtime.
    pub unsafe fn shutdown(self: Box<Self>) {
        unsafe {
            self.alloc.shutdown();
        }
    }
}

/// The runtime behind a handle, for an entry point of the C API.
///
/// The one place a handle becomes a reference. An entry point takes the
/// opaque handle, makes it a `&mut RtLocal` here, and everything inside the
/// runtime is handed that reference and reborrows it; nothing turns it back
/// into a handle. That is sound because the runtime calls out to nothing
/// that could call back in, so nothing else reaches the runtime while an
/// entry point runs.
///
/// Only the entry points in `c` call this, and tests standing in for them.
///
/// # Safety
///
/// `rt` is a live runtime, and nothing else uses it until the borrow ends.
pub(crate) unsafe fn from_handle<'a>(rt: LocalRtHandle) -> &'a mut RtLocal {
    unsafe { &mut *(rt as *mut RtLocal) }
}

// fixme leaks
/*impl Drop for RtLocal {
    fn drop(&mut self) {
        unsafe {
            let alloc = std::mem::replace(
                &mut self.alloc,
                AllocLocal::new_raw_with_leak_check_mode(crate::c::impls::alloc::LeakCheckMode::Ignore)
            );
            alloc.shutdown();
        }
    }
}*/

/// The calling thread's stack limit; see `dtlv_rti_native_stack_limit`.
///
/// The margin is 1 MiB, or a quarter of a smaller stack, so that a small
/// thread keeps most of its stack rather than none of it.
pub fn native_stack_limit() -> usize {
    const MARGIN: usize = 1 << 20;
    thread_local! {
        static LIMIT: usize = thread_stack().map_or(0, |(bottom, size)| bottom + MARGIN.min(size / 4));
    }
    LIMIT.with(|limit| *limit)
}

/// The lowest address of this thread's stack, and its size. Asking is slow
/// for the main thread, whose bounds glibc reads out of `/proc`, so
/// `native_stack_limit` asks once a thread.
///
/// Miri cannot ask, so under it there is no limit, as on other platforms.
#[cfg(all(target_os = "linux", not(miri)))]
fn thread_stack() -> Option<(usize, usize)> {
    use rmx::libc;
    unsafe {
        let mut attr: libc::pthread_attr_t = std::mem::zeroed();
        if libc::pthread_getattr_np(libc::pthread_self(), &mut attr) != 0 {
            return None;
        }
        let mut addr: *mut libc::c_void = std::ptr::null_mut();
        let mut size: libc::size_t = 0;
        let got = libc::pthread_attr_getstack(&attr, &mut addr, &mut size);
        libc::pthread_attr_destroy(&mut attr);
        (got == 0).then_some((addr.addr(), size))
    }
}

#[cfg(not(all(target_os = "linux", not(miri))))]
fn thread_stack() -> Option<(usize, usize)> {
    None
}

#[cfg(all(test, target_os = "linux", not(miri)))]
mod tests {
    use rmx::prelude::*;
    use super::*;

    /// A thread smaller than the margin still runs: the limit is below where
    /// it stands, with most of its stack left above it.
    #[test]
    fn a_small_thread_keeps_most_of_its_stack() {
        const SIZE: usize = 512 * 1024;
        std::thread::Builder::new().stack_size(SIZE).spawn(|| {
            let here = 0u8;
            let here = (&raw const here).addr();
            let (bottom, size) = thread_stack().expect("a thread's stack is found");
            let limit = native_stack_limit();
            assert!(limit < here, "the limit {limit:#x} is above the stack in use {here:#x}");
            assert!(limit - bottom <= size / 4, "the margin takes more than a quarter");
        }).X().join().unwrap();
    }
}

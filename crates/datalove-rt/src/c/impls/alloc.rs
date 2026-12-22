//! Simple segregated free list allocator for the Datalove runtime.
//!
//! On Unix platforms: Single-threaded allocator using mmap for page allocation.
//! On wasm32: Uses Rust's global allocator.
//!
//! On Unix, sizes up to 128 KiB are served from free lists of power-of-two
//! size classes, and freed blocks are kept for reuse rather than given back.
//! Larger sizes are each mapped on their own, with the last few freed mappings
//! kept for reuse.

// The runtime does not depend on bcts, which brings salsa, so it cannot use
// `LookupMap`. Its maps are looked up in, and the walks over them free every
// page or list leaks sorted by address.
#![allow(clippy::disallowed_types)]

use datalove_rtdt::IndexRepr;

// Unix-only imports and constants (used by unix_impl and tests).
#[cfg(not(target_arch = "wasm32"))]
use std::ptr;
#[cfg(not(target_arch = "wasm32"))]
use rmx::rustc_hash::FxHashMap;

#[cfg(not(target_arch = "wasm32"))]
const PAGE_SIZE: usize = datalove_rtdt::layout::ALLOC_PAGE_SIZE as usize;
/// The size classes: the powers of two from 8 bytes to 128 KiB.
///
/// The top class is where mainstream allocators stop using size classes:
/// glibc's malloc maps anything larger on its own by default
/// (`M_MMAP_THRESHOLD`), mimalloc's medium objects end there, and tcmalloc's
/// classes stop at 256 KiB. Before the classes went past a page, a list or
/// string of more than 4 KiB was mapped and unmapped every time it was made,
/// and the page faults were 11% of a parser's time.
#[cfg(not(target_arch = "wasm32"))]
const SIZE_CLASSES: &[usize] = &[
    8, 16, 32, 64, 128, 256, 512, 1024, 2048, 4096,
    8192, 16384, 32768, 65536, 131072,
];
/// The largest of the classes, which the layouts fit their nodes to
/// (`rtdt::layout::alloc_block_size`).
#[cfg(not(target_arch = "wasm32"))]
const MAX_SMALL_SIZE: usize = datalove_rtdt::layout::ALLOC_MAX_CLASS as usize;
#[cfg(not(target_arch = "wasm32"))]
const NUM_SIZE_CLASSES: usize = SIZE_CLASSES.len();
/// How many bytes of freed large mappings are kept for reuse.
#[cfg(not(target_arch = "wasm32"))]
const LARGE_CACHE_BYTES: usize = 32 * 1024 * 1024;
/// How many freed large mappings are kept for reuse.
#[cfg(not(target_arch = "wasm32"))]
const LARGE_CACHE_LEN: usize = 4;

/// Whether the allocator keeps a record of every live allocation, and what it
/// does with what is left at shutdown.
///
/// This is one switch rather than two, because everything it turns on is built
/// on the same record. `Ignore` does not merely stop reporting leaks -- it stops
/// maintaining `active_allocations`, and so also gives up the checks `free`
/// makes against it: a double free, a free of a pointer that was never
/// allocated, and a size, align or count that disagrees with the allocation.
///
/// Those checks are worth having and they are not worth 13% of every program, so
/// they live here rather than in the production path. Datalove is a safe
/// language: a program cannot reach `free` with the wrong arguments by being
/// written badly, only by the compiler lowering it wrongly, and that is what the
/// test suite is for. See the `DATALOVE_LEAK_CHECK` in the justfile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeakCheckMode {
    /// No record kept: no leak detection, and no checking of `free`'s arguments.
    Ignore,
    /// Print leak warnings to stderr.
    Warn,
    /// Panic on detected leaks.
    Panic,
    /// Panic on detected leaks with backtraces.
    PanicWithBacktrace,
}

impl LeakCheckMode {
    /// Read leak check mode from environment variable.
    pub(crate) fn from_env() -> Self {
        match std::env::var("DATALOVE_LEAK_CHECK").as_deref() {
            Ok("warn") => LeakCheckMode::Warn,
            Ok("panic") => LeakCheckMode::Panic,
            Ok("panic-backtrace") => LeakCheckMode::PanicWithBacktrace,
            Ok("ignore") => LeakCheckMode::Ignore,
            // Off unless asked for. Keeping the record costs 13% of an
            // allocation-heavy program, and a shipped binary should not pay it
            // to re-check what the compiler is tested for.
            _ => LeakCheckMode::Ignore,
        }
    }
}

// ============================================================================
// Unix (non-wasm32) implementation using mmap
// ============================================================================

#[cfg(not(target_arch = "wasm32"))]
mod unix_impl {
    use super::*;

    /// A node in the intrusive free list.
    #[repr(C)]
    struct FreeListNode {
        next: *mut FreeListNode,
    }

    /// A mapping made with mmap.
    struct Page {
        ptr: *mut u8,
        size: usize,
    }

    /// Information about an allocation for leak detection.
    struct AllocationInfo {
        size: u32,
        align: u32,
        count: u32,
        backtrace: Option<std::backtrace::Backtrace>,
    }

    /// Local allocator state for the Unix platform.
    pub struct AllocLocal {
        /// Free lists for each size class.
        free_lists: [*mut FreeListNode; NUM_SIZE_CLASSES],
        /// Mappings carved into blocks of the size classes.
        small_pages: Vec<Page>,
        /// Large allocations, each its own mapping, by the address given out.
        large_pages: FxHashMap<*mut u8, Page>,
        /// Mappings of freed large allocations kept for reuse, the most
        /// recently freed last.
        large_cache: Vec<Page>,
        /// Active allocations for leak detection.
        active_allocations: FxHashMap<*mut u8, AllocationInfo>,
        /// Leak detection mode.
        leak_check_mode: LeakCheckMode,
        /// A census of allocations by site, if asked for.
        #[cfg(feature = "alloc-census")]
        census: Option<crate::c::impls::census::Census>,
    }

    impl AllocLocal {
        /// Create a new allocator (not boxed).
        pub fn new_raw() -> AllocLocal {
            AllocLocal {
                free_lists: [ptr::null_mut(); NUM_SIZE_CLASSES],
                small_pages: Vec::new(),
                large_pages: FxHashMap::default(),
                large_cache: Vec::new(),
                active_allocations: FxHashMap::default(),
                leak_check_mode: LeakCheckMode::from_env(),
                #[cfg(feature = "alloc-census")]
                census: crate::c::impls::census::Census::from_env(),
            }
        }

        /// Create a new allocator with a specific leak check mode (not boxed).
        #[cfg(test)]
        pub fn new_raw_with_leak_check_mode(mode: LeakCheckMode) -> AllocLocal {
            AllocLocal {
                free_lists: [ptr::null_mut(); NUM_SIZE_CLASSES],
                small_pages: Vec::new(),
                large_pages: FxHashMap::default(),
                large_cache: Vec::new(),
                active_allocations: FxHashMap::default(),
                leak_check_mode: mode,
                #[cfg(feature = "alloc-census")]
                census: None,
            }
        }

        /// Whether a record of allocations is kept, against which `free`'s
        /// arguments are checked: whether the leak check is on.
        pub fn checks(&self) -> bool {
            self.leak_check_mode != LeakCheckMode::Ignore
        }

        /// Allocate room for `count` values of `size` bytes aligned to
        /// `align`, or null if the memory cannot be had: more than an address
        /// reaches, or more than the system will map.
        ///
        /// Inlined into every caller as far as popping a free list, which is
        /// nearly every allocation; the rest is `alloc_slow`. As one function
        /// out of line, a call cost more in saving and restoring the registers
        /// its slow paths needed than the allocation itself did.
        #[inline(always)]
        #[cfg_attr(feature = "alloc-census", track_caller)]
        pub unsafe fn alloc(&mut self, size: u32, align: u32, count: IndexRepr) -> *mut u8 {
            let ptr = unsafe { self.alloc_inner(size, align, count) };
            #[cfg(feature = "alloc-census")]
            if let Some(census) = &mut self.census {
                census.alloc(std::panic::Location::caller(), ptr, size, align, count as u64);
            }
            ptr
        }

        #[inline(always)]
        unsafe fn alloc_inner(&mut self, size: u32, align: u32, count: IndexRepr) -> *mut u8 {
            // `count` bounded first, so that the product cannot overflow.
            let block = ((size as usize) * (count as usize).min(MAX_SMALL_SIZE + 1)).max(align as usize);
            if block <= MAX_SMALL_SIZE && (align as usize) <= PAGE_SIZE && (count as usize) <= MAX_SMALL_SIZE
                && self.leak_check_mode == LeakCheckMode::Ignore
            {
                let class = size_to_class_index(block);
                let head = self.free_lists[class];
                if !head.is_null() {
                    self.free_lists[class] = unsafe { (*head).next };
                    return head as *mut u8;
                }
            }
            unsafe { self.alloc_slow(size, align, count) }
        }

        #[inline(never)]
        unsafe fn alloc_slow(&mut self, size: u32, align: u32, count: IndexRepr) -> *mut u8 {
            let Some(total_size) = (size as usize).checked_mul(count as usize) else {
                return ptr::null_mut();
            };

            let align = align.max(std::mem::align_of::<*mut u8>() as u32) as usize;

            unsafe {
                let ptr = if is_large(total_size, align) {
                    self.alloc_large(total_size, align)
                } else {
                    self.alloc_small(total_size, align)
                };

                // Ignore mode keeps no record, and pays only this test.
                if !ptr.is_null() && self.leak_check_mode != LeakCheckMode::Ignore {
                    self.track(ptr, size, align, count);
                }

                ptr
            }
        }

        /// Record an allocation for leak detection.
        ///
        /// Out of line, so that `alloc` stays small enough to inline.
        #[cold]
        fn track(&mut self, ptr: *mut u8, size: u32, align: usize, count: IndexRepr) {
            let backtrace = if self.leak_check_mode == LeakCheckMode::PanicWithBacktrace {
                Some(std::backtrace::Backtrace::capture())
            } else {
                None
            };

            self.active_allocations.insert(ptr, AllocationInfo {
                size,
                align: align as u32,
                count: count as u32, // Truncate for tracking (leak detection only)
                backtrace,
            });
        }

        /// Free what `alloc` gave for the same `size`, `align` and `count`.
        ///
        /// Inlined as far as pushing onto a free list; see `alloc`.
        #[inline(always)]
        pub unsafe fn free(&mut self, size: u32, align: u32, count: IndexRepr, ptr: *mut u8) {
            #[cfg(feature = "alloc-census")]
            if let Some(census) = &mut self.census {
                census.free(ptr);
            }
            let block = ((size as usize) * (count as usize).min(MAX_SMALL_SIZE + 1)).max(align as usize);
            if !ptr.is_null() && block <= MAX_SMALL_SIZE && (align as usize) <= PAGE_SIZE && (count as usize) <= MAX_SMALL_SIZE
                && self.leak_check_mode == LeakCheckMode::Ignore
            {
                unsafe { self.push_free_list(size_to_class_index(block), ptr) };
                return;
            }
            unsafe { self.free_slow(size, align, count, ptr) }
        }

        #[inline(never)]
        unsafe fn free_slow(&mut self, size: u32, align: u32, count: IndexRepr, ptr: *mut u8) {
            if ptr.is_null() {
                return;
            }

            let total_size = (size as usize)
                .checked_mul(count as usize)
                .expect("deallocation size overflow");

            let align = align.max(std::mem::align_of::<*mut u8>() as u32) as usize;

            // Nothing is recorded in Ignore mode, so there is nothing to
            // remove or check.
            if self.leak_check_mode != LeakCheckMode::Ignore {
                self.untrack(ptr, size, align, count);
            }

            unsafe {
                if is_large(total_size, align) {
                    self.free_large(ptr);
                } else {
                    self.free_small(total_size, align, ptr);
                }
            }
        }

        /// Remove an allocation from the leak record, checking `free`'s
        /// arguments against what it was allocated with.
        #[cold]
        fn untrack(&mut self, ptr: *mut u8, size: u32, align: usize, count: IndexRepr) {
            if let Some(info) = self.active_allocations.remove(&ptr) {
                if info.size != size || info.align != align as u32 || info.count != count as u32 {
                    let msg = format!(
                        "free() parameter mismatch: ptr={:p}, expected (size={}, align={}, count={}), got (size={}, align={}, count={})",
                        ptr, info.size, info.align, info.count, size, align, count
                    );
                    match self.leak_check_mode {
                        LeakCheckMode::Warn => eprintln!("WARNING: {}", msg),
                        LeakCheckMode::Panic | LeakCheckMode::PanicWithBacktrace => panic!("{}", msg),
                        LeakCheckMode::Ignore => unreachable!(),
                    }
                }
            } else {
                // Pointer not found in tracking - possible double-free or invalid pointer.
                let msg = format!("free() called on untracked pointer: {:p}", ptr);
                match self.leak_check_mode {
                    LeakCheckMode::Warn => eprintln!("WARNING: {}", msg),
                    LeakCheckMode::Panic | LeakCheckMode::PanicWithBacktrace => panic!("{}", msg),
                    LeakCheckMode::Ignore => unreachable!(),
                }
            }
        }

        #[inline]
        unsafe fn alloc_small(&mut self, size: usize, align: usize) -> *mut u8 {
            let size_class_idx = size_to_class_index(size.max(align));

            unsafe {
                if let Some(ptr) = self.pop_free_list(size_class_idx) {
                    return ptr;
                }

                if !self.allocate_page_for_size_class(size_class_idx) {
                    return ptr::null_mut();
                }

                self.pop_free_list(size_class_idx)
                    .expect("page allocation should have created free blocks")
            }
        }

        #[inline]
        unsafe fn free_small(&mut self, size: usize, align: usize, ptr: *mut u8) {
            let size_class_idx = size_to_class_index(size.max(align));
            unsafe {
                self.push_free_list(size_class_idx, ptr);
            }
        }

        /// A mapping of its own for an allocation too large for the size
        /// classes, or more aligned than a page, reusing a freed one if one
        /// fits.
        #[cold]
        #[inline(never)]
        unsafe fn alloc_large(&mut self, size: usize, align: usize) -> *mut u8 {
            // A mapping is page-aligned, so only a larger alignment needs
            // room to move up into.
            let slack = if align > PAGE_SIZE { align } else { 0 };
            let Some(map_size) = size.checked_add(slack).and_then(|n| n.checked_next_multiple_of(PAGE_SIZE)) else {
                return ptr::null_mut();
            };

            // Reuse a freed mapping no more than twice the size needed.
            let cached = self.large_cache.iter()
                .rposition(|page| page.size >= map_size && page.size / 2 <= map_size);
            let page = match cached {
                Some(idx) => self.large_cache.remove(idx),
                None => {
                    let ptr = unsafe { map(map_size) };
                    if ptr.is_null() {
                        return ptr::null_mut();
                    }
                    Page { ptr, size: map_size }
                }
            };

            let aligned_ptr = unsafe { align_up_ptr(page.ptr, align) };
            self.large_pages.insert(aligned_ptr, page);
            aligned_ptr
        }

        /// Keep a large allocation's mapping for reuse, unmapping the oldest
        /// kept to stay within the cache's bounds.
        #[cold]
        #[inline(never)]
        unsafe fn free_large(&mut self, ptr: *mut u8) {
            let page = self.large_pages.remove(&ptr)
                .expect("attempted to free invalid large allocation");
            if page.size > LARGE_CACHE_BYTES {
                unsafe { unmap(page) };
                return;
            }
            self.large_cache.push(page);
            while self.large_cache.len() > LARGE_CACHE_LEN
                || self.large_cache.iter().map(|page| page.size).sum::<usize>() > LARGE_CACHE_BYTES
            {
                unsafe { unmap(self.large_cache.remove(0)) };
            }
        }

        /// Map memory for a size class and put its blocks on the class's
        /// free list: a page of blocks for the classes up to a page, one
        /// block for the classes above. False if the system would not map it.
        #[cold]
        unsafe fn allocate_page_for_size_class(&mut self, size_class_idx: usize) -> bool {
            let block_size = SIZE_CLASSES[size_class_idx];
            let map_size = block_size.max(PAGE_SIZE);

            unsafe {
                let ptr = map(map_size);
                if ptr.is_null() {
                    return false;
                }
                self.small_pages.push(Page { ptr, size: map_size });

                for i in 0..map_size / block_size {
                    self.push_free_list(size_class_idx, ptr.add(i * block_size));
                }
            }
            true
        }

        #[cfg(test)]
        pub(super) fn large_cache_len(&self) -> usize {
            self.large_cache.len()
        }

        #[inline]
        unsafe fn pop_free_list(&mut self, size_class_idx: usize) -> Option<*mut u8> {
            let head = self.free_lists[size_class_idx];
            if head.is_null() {
                return None;
            }

            unsafe {
                let node = &*head;
                self.free_lists[size_class_idx] = node.next;
                Some(head as *mut u8)
            }
        }

        #[inline]
        unsafe fn push_free_list(&mut self, size_class_idx: usize, ptr: *mut u8) {
            let node = ptr as *mut FreeListNode;
            unsafe {
                (*node).next = self.free_lists[size_class_idx];
                self.free_lists[size_class_idx] = node;
            }
        }

        /// Free every allocation, live or not, at once, and forget them: the
        /// allocator is as new, keeping its leak check mode.
        ///
        /// # Safety
        ///
        /// Nothing may use a pointer this allocator gave out again.
        pub unsafe fn discard_all(&mut self) {
            let pages = self.small_pages.drain(..)
                .chain(self.large_pages.drain().map(|(_, page)| page))
                .chain(self.large_cache.drain(..));
            for page in pages {
                unsafe { unmap(page) };
            }
            self.free_lists = [ptr::null_mut(); NUM_SIZE_CLASSES];
            self.active_allocations.clear();
            #[cfg(feature = "alloc-census")]
            if let Some(census) = &mut self.census {
                census.discard();
            }
        }

        pub unsafe fn shutdown(mut self) {
            #[cfg(feature = "alloc-census")]
            if let Some(census) = &self.census {
                census.report();
            }
            // Capture leak information before cleanup.
            let leak_report = if !self.active_allocations.is_empty() && self.leak_check_mode != LeakCheckMode::Ignore {
                let leaked_count = self.active_allocations.len();
                let leaked_bytes: usize = self.active_allocations
                    .values()
                    .map(|info| (info.size as usize) * (info.count as usize))
                    .sum();

                let report = format!(
                    "\nDATALOVE RUNTIME LEAK DETECTED\n\
                     ==============================\n\
                     Leaked allocations: {}\n\
                     Total leaked bytes: {}\n\n\
                     Details:",
                    leaked_count, leaked_bytes
                );

                let mut details = String::new();
                let mut leaked: Vec<_> = self.active_allocations.iter().collect();
                leaked.sort_unstable_by_key(|(ptr, _)| **ptr);
                for (ptr, info) in leaked.into_iter().take(10) {
                    let bytes = (info.size as usize) * (info.count as usize);
                    details.push_str(&format!(
                        "\n  {:p} : size={}, align={}, count={} ({} bytes)",
                        ptr, info.size, info.align, info.count, bytes
                    ));

                    if let Some(ref bt) = info.backtrace {
                        details.push_str(&format!("\n    Backtrace:\n{}", bt));
                    }
                }

                if self.active_allocations.len() > 10 {
                    details.push_str(&format!("\n  ... and {} more", self.active_allocations.len() - 10));
                }

                Some(format!("{}{}\n", report, details))
            } else {
                None
            };

            // Clean up resources first.
            unsafe { self.discard_all() };

            // Report leaks after cleanup.
            // Not while a panic unwinds, which leaves whatever was live
            // undropped: a second panic would abort, and hide the first.
            if let Some(full_report) = leak_report {
                match self.leak_check_mode {
                    _ if std::thread::panicking() => {
                        eprintln!("leaks after a panic, as unwinding leaves them:{}", full_report);
                    }
                    LeakCheckMode::Warn => {
                        eprintln!("{}", full_report);
                    }
                    LeakCheckMode::Panic | LeakCheckMode::PanicWithBacktrace => {
                        panic!("{}", full_report);
                    }
                    LeakCheckMode::Ignore => unreachable!()
                }
            }
        }
    }

    /// The size class serving `size` bytes: the smallest whose blocks hold it.
    ///
    /// The classes are the powers of two from 8, so this is the bit width of
    /// `size - 1`, less three. It was a search of the classes in order, run on
    /// every allocation and every free.
    #[inline]
    pub(super) fn size_to_class_index(size: usize) -> usize {
        debug_assert!(size <= MAX_SMALL_SIZE, "size exceeds maximum small allocation size");
        let size = size.max(SIZE_CLASSES[0]);
        let index = (usize::BITS - (size - 1).leading_zeros()) as usize - 3;
        debug_assert!(size <= SIZE_CLASSES[index] && (index == 0 || size > SIZE_CLASSES[index - 1]));
        index
    }

    /// Whether an allocation is too large for the size classes.
    ///
    /// A block of a class above a page is aligned only to a page, so an
    /// alignment past that is large too.
    #[inline]
    fn is_large(size: usize, align: usize) -> bool {
        size.max(align) > MAX_SMALL_SIZE || align > PAGE_SIZE
    }

    unsafe fn map(size: usize) -> *mut u8 {
        let ptr = unsafe {
            rmx::libc::mmap(
                ptr::null_mut(),
                size,
                rmx::libc::PROT_READ | rmx::libc::PROT_WRITE,
                rmx::libc::MAP_PRIVATE | rmx::libc::MAP_ANONYMOUS,
                -1,
                0,
            )
        };
        match ptr == rmx::libc::MAP_FAILED {
            true => ptr::null_mut(),
            false => ptr as *mut u8,
        }
    }

    unsafe fn unmap(page: Page) {
        let result = unsafe { rmx::libc::munmap(page.ptr as *mut rmx::libc::c_void, page.size) };
        assert_eq!(result, 0, "munmap of a mapping the allocator made failed");
    }

    pub(super) unsafe fn align_up_ptr(ptr: *mut u8, align: usize) -> *mut u8 {
        ptr.map_addr(|addr| align_up_addr(addr, align))
    }

    /// Align an address up to a power of two.
    pub(super) fn align_up_addr(addr: usize, align: usize) -> usize {
        (addr + align - 1) & !(align - 1)
    }
}

// ============================================================================
// wasm32 implementation using Rust's global allocator
// ============================================================================

#[cfg(target_arch = "wasm32")]
mod wasm_impl {
    use super::*;
    use std::alloc::{alloc, dealloc, Layout};

    /// Tracks an allocation for cleanup.
    struct Allocation {
        ptr: *mut u8,
        layout: Layout,
    }

    /// Local allocator state for the wasm32 platform.
    pub struct AllocLocal {
        allocations: Vec<Allocation>,
        leak_check_mode: LeakCheckMode,
    }

    impl AllocLocal {
        /// Create a new allocator (not boxed).
        pub fn new_raw() -> AllocLocal {
            AllocLocal {
                allocations: Vec::new(),
                leak_check_mode: LeakCheckMode::from_env(),
            }
        }

        /// Create a new allocator with a specific leak check mode (not boxed).
        #[cfg(test)]
        pub fn new_raw_with_leak_check_mode(mode: LeakCheckMode) -> AllocLocal {
            AllocLocal {
                allocations: Vec::new(),
                leak_check_mode: mode,
            }
        }

        /// Whether a record of allocations is kept, against which `free`'s
        /// arguments are checked: whether the leak check is on.
        pub fn checks(&self) -> bool {
            self.leak_check_mode != LeakCheckMode::Ignore
        }

        /// Allocate room for `count` values of `size` bytes aligned to
        /// `align`, or null if the memory cannot be had.
        pub unsafe fn alloc(&mut self, size: u32, align: u32, count: IndexRepr) -> *mut u8 {
            let Some(total_size) = (size as usize).checked_mul(count as usize) else {
                return std::ptr::null_mut();
            };
            let Ok(layout) = Layout::from_size_align(total_size, align as usize) else {
                return std::ptr::null_mut();
            };

            unsafe {
                let ptr = alloc(layout);
                if !ptr.is_null() {
                    self.allocations.push(Allocation { ptr, layout });
                }
                ptr
            }
        }

        pub unsafe fn free(&mut self, size: u32, align: u32, count: IndexRepr, ptr: *mut u8) {
            if ptr.is_null() {
                return;
            }

            let total_size = (size as usize)
                .checked_mul(count as usize)
                .expect("deallocation size overflow");

            let layout = Layout::from_size_align(total_size, align as usize)
                .expect("invalid layout");

            unsafe {
                dealloc(ptr, layout);
            }

            // Remove from tracking.
            if let Some(idx) = self.allocations.iter().position(|a| a.ptr == ptr) {
                self.allocations.swap_remove(idx);
            }
        }

        /// Free every allocation, live or not, at once, and forget them: the
        /// allocator is as new, keeping its leak check mode.
        ///
        /// # Safety
        ///
        /// Nothing may use a pointer this allocator gave out again.
        pub unsafe fn discard_all(&mut self) {
            for alloc in self.allocations.drain(..) {
                unsafe { dealloc(alloc.ptr, alloc.layout) };
            }
        }

        pub unsafe fn shutdown(mut self) {
            // Capture leak information before cleanup.
            let leak_report = if !self.allocations.is_empty() && self.leak_check_mode != LeakCheckMode::Ignore {
                let leaked_count = self.allocations.len();
                let leaked_bytes: usize = self.allocations
                    .iter()
                    .map(|a| a.layout.size())
                    .sum();

                let report = format!(
                    "\nDATALOVE RUNTIME LEAK DETECTED\n\
                     ==============================\n\
                     Leaked allocations: {}\n\
                     Total leaked bytes: {}\n\n\
                     Details:",
                    leaked_count, leaked_bytes
                );

                let mut details = String::new();
                for alloc in self.allocations.iter().take(10) {
                    details.push_str(&format!(
                        "\n  {:p} : size={}, align={}",
                        alloc.ptr, alloc.layout.size(), alloc.layout.align()
                    ));
                }

                if self.allocations.len() > 10 {
                    details.push_str(&format!("\n  ... and {} more", self.allocations.len() - 10));
                }

                Some(format!("{}{}\n", report, details))
            } else {
                None
            };

            // Clean up resources first.
            unsafe { self.discard_all() };

            // Report leaks after cleanup.
            // Not while a panic unwinds, which leaves whatever was live
            // undropped: a second panic would abort, and hide the first.
            if let Some(full_report) = leak_report {
                match self.leak_check_mode {
                    _ if std::thread::panicking() => {
                        eprintln!("leaks after a panic, as unwinding leaves them:{}", full_report);
                    }
                    LeakCheckMode::Warn => {
                        eprintln!("{}", full_report);
                    }
                    LeakCheckMode::Panic | LeakCheckMode::PanicWithBacktrace => {
                        panic!("{}", full_report);
                    }
                    LeakCheckMode::Ignore => unreachable!()
                }
            }
        }
    }
}

// ============================================================================
// Public API (platform-independent)
// ============================================================================

#[cfg(not(target_arch = "wasm32"))]
pub use unix_impl::AllocLocal;

#[cfg(target_arch = "wasm32")]
pub use wasm_impl::AllocLocal;

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use rmx::prelude::*;
    use super::*;
    use rmx::proptest::prelude::*;

    fn is_aligned(ptr: *mut u8, align: usize) -> bool {
        ptr.addr() % align == 0
    }

    unsafe fn test_write_read(ptr: *mut u8, size: usize) {
        unsafe {
            for i in 0..size {
                *ptr.add(i) = (i % 256) as u8;
            }

            for i in 0..size {
                assert_eq!(*ptr.add(i), (i % 256) as u8);
            }
        }
    }

    #[test]
    fn test_small_alloc_each_size_class() {
        for &size in SIZE_CLASSES.iter() {
            let mut rt = AllocLocal::new_raw();
            unsafe {
                let ptr = rt.alloc(size as u32, 8, 1);
                assert!(!ptr.is_null());
                assert!(is_aligned(ptr, 8));

                test_write_read(ptr, size);

                rt.free(size as u32, 8, 1, ptr);
                rt.shutdown();
            }
        }
    }

    #[test]
    fn test_large_alloc() {
        let mut rt = AllocLocal::new_raw();
        unsafe {
            let sizes = [4097, 8192, 16384, 65536, 131073, 262144, 1 << 20];
            for size in sizes {
                let ptr = rt.alloc(size, 8, 1);
                assert!(!ptr.is_null());
                assert!(is_aligned(ptr, 8));

                test_write_read(ptr, size as usize);

                rt.free(size, 8, 1, ptr);
            }
            rt.shutdown();
        }
    }

    /// A mapping freed is kept, and serves the next large allocation it fits.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn test_large_mapping_reused() {
        let mut rt = AllocLocal::new_raw();
        unsafe {
            let ptr1 = rt.alloc(300_000, 8, 1);
            test_write_read(ptr1, 300_000);
            rt.free(300_000, 8, 1, ptr1);

            let ptr2 = rt.alloc(290_000, 8, 1);
            assert_eq!(ptr1, ptr2);
            rt.free(290_000, 8, 1, ptr2);

            // More than twice what is asked for is not reused.
            let ptr3 = rt.alloc(140_000, 8, 1);
            assert_ne!(ptr1, ptr3);
            rt.free(140_000, 8, 1, ptr3);
            rt.shutdown();
        }
    }

    /// The freed mappings kept are bounded in number and in bytes.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn test_large_cache_bounded() {
        let mut rt = AllocLocal::new_raw();
        unsafe {
            let ptrs: Vec<_> = (0..LARGE_CACHE_LEN + 2).map(|_| rt.alloc(1 << 20, 8, 1)).collect();
            for ptr in ptrs {
                rt.free(1 << 20, 8, 1, ptr);
            }
            assert_eq!(rt.large_cache_len(), LARGE_CACHE_LEN);

            let huge = (LARGE_CACHE_BYTES + 1) as u32;
            let ptr = rt.alloc(huge, 8, 1);
            rt.free(huge, 8, 1, ptr);
            assert_eq!(rt.large_cache_len(), LARGE_CACHE_LEN);

            let big = (LARGE_CACHE_BYTES - (1 << 20)) as u32;
            let ptr = rt.alloc(big, 8, 1);
            rt.free(big, 8, 1, ptr);
            assert!(rt.large_cache_len() < LARGE_CACHE_LEN);
            rt.shutdown();
        }
    }

    /// Alignments past a page are met, by mapping, at every size.
    #[test]
    fn test_alignment_larger_than_page() {
        let mut rt = AllocLocal::new_raw();
        unsafe {
            for (size, align) in [(64, 8192), (10_000, 16384), (200_000, 65536)] {
                let ptr = rt.alloc(size, align, 1);
                assert!(is_aligned(ptr, align as usize));
                test_write_read(ptr, size as usize);
                rt.free(size, align, 1, ptr);
            }
            rt.shutdown();
        }
    }

    #[test]
    fn test_free_null_pointer() {
        let mut rt = AllocLocal::new_raw();
        unsafe {
            rt.free(16, 8, 1, std::ptr::null_mut());
            rt.shutdown();
        }
    }

    #[test]
    fn test_free_list_reuse() {
        let mut rt = AllocLocal::new_raw();
        unsafe {
            let ptr1 = rt.alloc(32, 8, 1);
            assert!(!ptr1.is_null());

            rt.free(32, 8, 1, ptr1);

            let ptr2 = rt.alloc(32, 8, 1);
            #[cfg(not(target_arch = "wasm32"))]
            assert_eq!(ptr1, ptr2);

            rt.free(32, 8, 1, ptr2);
            rt.shutdown();
        }
    }

    #[test]
    fn test_multiple_small_allocs() {
        let mut rt = AllocLocal::new_raw();
        unsafe {
            let mut ptrs = Vec::new();
            for _ in 0..100 {
                let ptr = rt.alloc(64, 8, 1);
                assert!(!ptr.is_null());
                assert!(is_aligned(ptr, 8));
                ptrs.push(ptr);
            }

            for i in 0..ptrs.len() {
                for j in (i + 1)..ptrs.len() {
                    assert_ne!(ptrs[i], ptrs[j]);
                }
            }

            for ptr in ptrs {
                rt.free(64, 8, 1, ptr);
            }

            rt.shutdown();
        }
    }

    #[test]
    fn test_multiple_large_allocs() {
        let mut rt = AllocLocal::new_raw();
        unsafe {
            let mut ptrs = Vec::new();
            for _ in 0..10 {
                let ptr = rt.alloc(8192, 16, 1);
                assert!(!ptr.is_null());
                assert!(is_aligned(ptr, 16));
                ptrs.push(ptr);
            }

            for ptr in ptrs {
                rt.free(8192, 16, 1, ptr);
            }

            rt.shutdown();
        }
    }

    #[test]
    fn test_mixed_small_large() {
        let mut rt = AllocLocal::new_raw();
        unsafe {
            let small1 = rt.alloc(128, 8, 1);
            let large1 = rt.alloc(16384, 16, 1);
            let small2 = rt.alloc(256, 8, 1);
            let large2 = rt.alloc(32768, 32, 1);

            assert!(!small1.is_null());
            assert!(!large1.is_null());
            assert!(!small2.is_null());
            assert!(!large2.is_null());

            assert!(is_aligned(small1, 8));
            assert!(is_aligned(large1, 16));
            assert!(is_aligned(small2, 8));
            assert!(is_aligned(large2, 32));

            rt.free(128, 8, 1, small1);
            rt.free(16384, 16, 1, large1);
            rt.free(256, 8, 1, small2);
            rt.free(32768, 32, 1, large2);

            rt.shutdown();
        }
    }

    #[test]
    fn test_alignment_requirements() {
        let mut rt = AllocLocal::new_raw();
        let alignments = [1, 2, 4, 8, 16, 32, 64, 128];

        unsafe {
            for &align in &alignments {
                let ptr = rt.alloc(256, align, 1);
                assert!(!ptr.is_null());
                assert!(is_aligned(ptr, align as usize));
                rt.free(256, align, 1, ptr);
            }

            rt.shutdown();
        }
    }

    #[test]
    fn test_write_read_small() {
        let mut rt = AllocLocal::new_raw();
        unsafe {
            let ptr = rt.alloc(512, 8, 1);
            assert!(!ptr.is_null());

            test_write_read(ptr, 512);

            rt.free(512, 8, 1, ptr);
            rt.shutdown();
        }
    }

    #[test]
    fn test_write_read_large() {
        let mut rt = AllocLocal::new_raw();
        unsafe {
            let ptr = rt.alloc(65536, 16, 1);
            assert!(!ptr.is_null());

            test_write_read(ptr, 65536);

            rt.free(65536, 16, 1, ptr);
            rt.shutdown();
        }
    }

    /// Every small size gets the smallest class that holds it.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn test_size_class_index_is_smallest_fit() {
        for size in 1..=MAX_SMALL_SIZE {
            let expected = SIZE_CLASSES.iter().position(|&class| size <= class).X();
            assert_eq!(unix_impl::size_to_class_index(size), expected, "size {size}");
        }
    }

    /// The layouts fit map and set nodes to the blocks the classes give.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn test_layouts_know_the_classes() {
        assert_eq!(*SIZE_CLASSES.last().X(), MAX_SMALL_SIZE);
        for size in 0..=MAX_SMALL_SIZE + 2 * PAGE_SIZE {
            let expected = match SIZE_CLASSES.iter().find(|&&class| size <= class) {
                Some(&class) => class,
                None => size.next_multiple_of(PAGE_SIZE),
            };
            let got = datalove_rtdt::layout::alloc_block_size(size as u32, 8);
            assert_eq!(got, expected as u64, "size {size}");
        }
    }

    #[test]
    fn test_size_class_boundaries() {
        let mut rt = AllocLocal::new_raw();
        let test_sizes = [7, 8, 9, 15, 16, 17, 31, 32, 33, 4095, 4096, 4097, 131071, 131072, 131073];

        unsafe {
            for size in test_sizes {
                let ptr = rt.alloc(size, 8, 1);
                assert!(!ptr.is_null());
                assert!(is_aligned(ptr, 8));
                rt.free(size, 8, 1, ptr);
            }

            rt.shutdown();
        }
    }

    #[test]
    fn test_max_alignment() {
        let mut rt = AllocLocal::new_raw();
        unsafe {
            let ptr = rt.alloc(1024, 256, 1);
            assert!(!ptr.is_null());
            assert!(is_aligned(ptr, 256));

            rt.free(1024, 256, 1, ptr);
            rt.shutdown();
        }
    }

    #[test]
    fn test_page_exhaustion() {
        let mut rt = AllocLocal::new_raw();
        unsafe {
            let mut ptrs = Vec::new();
            for _ in 0..200 {
                let ptr = rt.alloc(64, 8, 1);
                assert!(!ptr.is_null());
                ptrs.push(ptr);
            }

            for ptr in ptrs {
                rt.free(64, 8, 1, ptr);
            }

            rt.shutdown();
        }
    }

    #[test]
    fn test_shutdown_cleanup() {
        // This test intentionally leaks to verify shutdown cleanup.
        let mut rt = AllocLocal::new_raw_with_leak_check_mode(LeakCheckMode::Ignore);
        unsafe {
            let _small1 = rt.alloc(128, 8, 1);
            let _small2 = rt.alloc(256, 8, 1);
            let _large1 = rt.alloc(8192, 16, 1);
            let _large2 = rt.alloc(16384, 32, 1);

            rt.shutdown();
        }
    }

    #[test]
    fn test_count_parameter() {
        let mut rt = AllocLocal::new_raw();
        unsafe {
            let ptr = rt.alloc(4, 4, 10);
            assert!(!ptr.is_null());
            assert!(is_aligned(ptr, 4));

            test_write_read(ptr, 40);

            rt.free(4, 4, 10, ptr);
            rt.shutdown();
        }
    }

    #[test]
    fn test_alignment_larger_than_size() {
        let mut rt = AllocLocal::new_raw();
        unsafe {
            let ptr = rt.alloc(4, 64, 1);
            assert!(!ptr.is_null());
            assert!(is_aligned(ptr, 64));

            rt.free(4, 64, 1, ptr);
            rt.shutdown();
        }
    }

    proptest! {
        #[test]
        fn proptest_random_alloc_free(size in 1u32..10000, align in prop::sample::select(vec![1u32, 2, 4, 8, 16, 32, 64]), count in 1u32..10) {
            let mut rt = AllocLocal::new_raw();
            unsafe {
                let ptr = rt.alloc(size, align, count.into());
                prop_assert!(!ptr.is_null());
                prop_assert!(is_aligned(ptr, align as usize));

                rt.free(size, align, count.into(), ptr);
                rt.shutdown();
            }
        }
    }

    #[cfg(feature = "slow_tests")]
    proptest! {
        #[test]
        fn proptest_write_read_random_data(size in 1usize..8192, data in prop::collection::vec(any::<u8>(), 1..8192)) {
            let size = size.min(data.len());
            let mut rt = AllocLocal::new_raw();
            unsafe {
                let ptr = rt.alloc(size as u32, 8, 1u32.into());
                prop_assert!(!ptr.is_null());

                for i in 0..size {
                    *ptr.add(i) = data[i];
                }

                for i in 0..size {
                    prop_assert_eq!(*ptr.add(i), data[i]);
                }

                rt.free(size as u32, 8, 1u32.into(), ptr);
                rt.shutdown();
            }
        }
    }

    proptest! {
        #[test]
        fn proptest_alignment_correctness(
            size in 1u32..4096,
            align_pow in 0usize..7,
        ) {
            let align = 1u32 << align_pow;
            let mut rt = AllocLocal::new_raw();
            unsafe {
                let ptr = rt.alloc(size, align, 1u32.into());
                prop_assert!(!ptr.is_null());
                prop_assert!(is_aligned(ptr, align as usize));

                rt.free(size, align, 1u32.into(), ptr);
                rt.shutdown();
            }
        }
    }

    proptest! {
        #[test]
        fn proptest_alloc_free_patterns(ops in prop::collection::vec((1u32..256, 1u32..5), 1..50)) {
            let mut rt = AllocLocal::new_raw();
            let mut allocations = Vec::new();

            unsafe {
                for (size, count) in &ops {
                    let ptr = rt.alloc(*size, 8, (*count).into());
                    prop_assert!(!ptr.is_null());
                    allocations.push((*size, *count, ptr));
                }

                for (size, count, ptr) in allocations.iter().rev() {
                    rt.free(*size, 8, (*count).into(), *ptr);
                }

                rt.shutdown();
            }
        }
    }

    proptest! {
        /// Allocations interleaved with frees with leak checking off, which
        /// is the only mode `alloc` and `free` take their inlined fast paths
        /// in, and the test suite runs with it on. Every live block is
        /// filled with its own byte and checked before it is freed, so two
        /// blocks given out over each other show.
        #[test]
        fn proptest_fast_paths_keep_blocks_apart(
            ops in prop::collection::vec(
                (1u32..3000, prop::sample::select(vec![1u32, 8, 16, 64, 4096, 8192]), 1u32..4, any::<bool>()),
                1..200,
            )
        ) {
            let mut rt = AllocLocal::new_raw_with_leak_check_mode(LeakCheckMode::Ignore);
            let mut live: Vec<(u32, u32, u32, *mut u8, u8)> = Vec::new();
            let check = |&(size, _, count, ptr, fill): &(u32, u32, u32, *mut u8, u8)| unsafe {
                std::slice::from_raw_parts(ptr, (size * count) as usize).iter().all(|&b| b == fill)
            };
            unsafe {
                for (i, (size, align, count, free_one)) in ops.into_iter().enumerate() {
                    if free_one && !live.is_empty() {
                        let block = live.swap_remove(i % live.len());
                        prop_assert!(check(&block));
                        rt.free(block.0, block.1, block.2.into(), block.3);
                        continue;
                    }
                    let ptr = rt.alloc(size, align, count.into());
                    prop_assert!(!ptr.is_null());
                    prop_assert!(is_aligned(ptr, align as usize));
                    let fill = i as u8;
                    std::ptr::write_bytes(ptr, fill, (size * count) as usize);
                    live.push((size, align, count, ptr, fill));
                }
                for block in &live {
                    prop_assert!(check(block));
                    rt.free(block.0, block.1, block.2.into(), block.3);
                }
                rt.shutdown();
            }
        }
    }

    proptest! {
        #[test]
        fn proptest_stress_test(
            ops in prop::collection::vec((1u32..1024, prop::sample::select(vec![1u32, 2, 4, 8])), 1..100)
        ) {
            let mut rt = AllocLocal::new_raw();

            unsafe {
                for (size, align) in ops {
                    let ptr = rt.alloc(size, align, 1u32.into());
                    prop_assert!(!ptr.is_null());
                    prop_assert!(is_aligned(ptr, align as usize));
                    rt.free(size, align, 1u32.into(), ptr);
                }

                rt.shutdown();
            }
        }
    }

    proptest! {
        #[test]
        fn proptest_size_boundaries(offset in 0i32..10) {
            let mut rt = AllocLocal::new_raw();

            unsafe {
                for &base in SIZE_CLASSES {
                    let size = (base as i32 + offset).max(1) as u32;
                    let ptr = rt.alloc(size, 8, 1u32.into());
                    prop_assert!(!ptr.is_null());
                    rt.free(size, 8, 1u32.into(), ptr);
                }

                rt.shutdown();
            }
        }
    }

    proptest! {
        #[test]
        fn proptest_count_variations(size in 1u32..256, count in 1u32..100) {
            let mut rt = AllocLocal::new_raw();
            unsafe {
                let ptr = rt.alloc(size, 8, count.into());
                prop_assert!(!ptr.is_null());

                let total_size = (size as usize) * (count as usize);
                if total_size <= 8192 {
                    test_write_read(ptr, total_size);
                }

                rt.free(size, 8, count.into(), ptr);
                rt.shutdown();
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    proptest! {
        #[test]
        fn proptest_reuse_freed_blocks(size in prop::sample::select(SIZE_CLASSES.to_vec())) {
            let mut rt = AllocLocal::new_raw();
            unsafe {
                let mut prev_ptr = std::ptr::null_mut();
                for i in 0..10 {
                    let ptr = rt.alloc(size as u32, 8, 1);
                    prop_assert!(!ptr.is_null());

                    if i > 0 {
                        prop_assert_eq!(ptr, prev_ptr);
                    }

                    prev_ptr = ptr;
                    rt.free(size as u32, 8, 1, ptr);
                }

                rt.shutdown();
            }
        }
    }

    // Leak detection tests.

    /// Nothing is tracked unless the environment asks, so a shipped binary pays
    /// neither the leak bookkeeping nor the `free` checks built on it.
    #[test]
    fn test_default_leak_check_mode_is_ignore() {
        // The suite sets the variable, so this reads the fallback arm rather
        // than whatever the suite chose.
        if std::env::var("DATALOVE_LEAK_CHECK").is_err() {
            assert_eq!(LeakCheckMode::from_env(), LeakCheckMode::Ignore);
        }
    }

    #[test]
    fn test_leak_detection_ignore_mode() {
        let mut rt = AllocLocal::new_raw_with_leak_check_mode(LeakCheckMode::Ignore);
        unsafe {
            let _leak1 = rt.alloc(128, 8, 1);
            let _leak2 = rt.alloc(256, 8, 1);

            // Should not panic in Ignore mode.
            rt.shutdown();
        }
    }

    #[test]
    #[should_panic(expected = "DATALOVE RUNTIME LEAK DETECTED")]
    fn test_leak_detection_panic_mode_small() {
        let mut rt = AllocLocal::new_raw_with_leak_check_mode(LeakCheckMode::Panic);
        unsafe {
            let _leak = rt.alloc(128, 8, 1);
            rt.shutdown(); // Should panic.
        }
    }

    #[test]
    #[should_panic(expected = "DATALOVE RUNTIME LEAK DETECTED")]
    fn test_leak_detection_panic_mode_large() {
        let mut rt = AllocLocal::new_raw_with_leak_check_mode(LeakCheckMode::Panic);
        unsafe {
            let _leak = rt.alloc(8192, 16, 1);
            rt.shutdown(); // Should panic.
        }
    }

    #[test]
    #[should_panic(expected = "DATALOVE RUNTIME LEAK DETECTED")]
    fn test_leak_detection_panic_mode_multiple() {
        let mut rt = AllocLocal::new_raw_with_leak_check_mode(LeakCheckMode::Panic);
        unsafe {
            let _leak1 = rt.alloc(128, 8, 1);
            let _leak2 = rt.alloc(256, 8, 1);
            let _leak3 = rt.alloc(8192, 16, 1);
            rt.shutdown(); // Should panic with 3 leaks.
        }
    }

    /// Discarding frees what is live without calling it leaked, and the
    /// allocator carries on as new, checking leaks again.
    #[test]
    fn discarding_frees_everything_and_starts_again() {
        let mut rt = AllocLocal::new_raw_with_leak_check_mode(LeakCheckMode::Panic);
        unsafe {
            let _small = rt.alloc(128, 8, 1);
            let _large = rt.alloc(8192, 16, 1);
            rt.discard_all();
            let again = rt.alloc(128, 8, 1);
            assert!(!again.is_null());
            rt.free(128, 8, 1, again);
            rt.shutdown();
        }
    }

    #[test]
    #[should_panic(expected = "DATALOVE RUNTIME LEAK DETECTED")]
    fn a_leak_after_discarding_is_still_reported() {
        let mut rt = AllocLocal::new_raw_with_leak_check_mode(LeakCheckMode::Panic);
        unsafe {
            let _discarded = rt.alloc(128, 8, 1);
            rt.discard_all();
            let _leak = rt.alloc(256, 8, 1);
            rt.shutdown();
        }
    }

    #[test]
    fn test_no_leak_no_panic() {
        let mut rt = AllocLocal::new_raw_with_leak_check_mode(LeakCheckMode::Panic);
        unsafe {
            let ptr1 = rt.alloc(128, 8, 1);
            let ptr2 = rt.alloc(256, 8, 1);
            let ptr3 = rt.alloc(8192, 16, 1);

            rt.free(128, 8, 1, ptr1);
            rt.free(256, 8, 1, ptr2);
            rt.free(8192, 16, 1, ptr3);

            // Should not panic - all allocations freed.
            rt.shutdown();
        }
    }

    #[test]
    fn test_leak_detection_counts_bytes_correctly() {
        let mut rt = AllocLocal::new_raw_with_leak_check_mode(LeakCheckMode::Panic);
        unsafe {
            let _leak1 = rt.alloc(100, 8, 1);  // 100 bytes.
            let _leak2 = rt.alloc(50, 8, 2);   // 100 bytes.
            let _leak3 = rt.alloc(25, 8, 4);   // 100 bytes.

            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                rt.shutdown();
            }));

            assert!(result.is_err());
            if let Err(e) = result {
                let msg = e.downcast_ref::<String>().X();
                assert!(msg.contains("Total leaked bytes: 300"));
                assert!(msg.contains("Leaked allocations: 3"));
            }
        }
    }

    #[test]
    #[cfg(feature = "slow_tests")]
    #[should_panic(expected = "DATALOVE RUNTIME LEAK DETECTED")]
    fn test_leak_detection_panic_with_backtrace_mode() {
        let mut rt = AllocLocal::new_raw_with_leak_check_mode(LeakCheckMode::PanicWithBacktrace);
        unsafe {
            let _leak = rt.alloc(128, 8, 1);
            rt.shutdown(); // Should panic with backtrace.
        }
    }

    #[test]
    #[cfg(feature = "slow_tests")]
    fn test_leak_detection_panic_with_backtrace_includes_backtrace() {
        let mut rt = AllocLocal::new_raw_with_leak_check_mode(LeakCheckMode::PanicWithBacktrace);
        unsafe {
            let _leak = rt.alloc(128, 8, 1);

            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                rt.shutdown();
            }));

            assert!(result.is_err());
            if let Err(e) = result {
                let msg = e.downcast_ref::<String>().X();
                assert!(msg.contains("DATALOVE RUNTIME LEAK DETECTED"));
                assert!(msg.contains("Backtrace:"));
            }
        }
    }

    #[test]
    #[should_panic(expected = "free() parameter mismatch")]
    fn test_free_size_mismatch_panic() {
        let mut rt = AllocLocal::new_raw_with_leak_check_mode(LeakCheckMode::Panic);
        unsafe {
            let ptr = rt.alloc(128, 8, 1);
            // Free with wrong size.
            rt.free(64, 8, 1, ptr);
        }
    }

    #[test]
    #[should_panic(expected = "free() parameter mismatch")]
    fn test_free_align_mismatch_panic() {
        let mut rt = AllocLocal::new_raw_with_leak_check_mode(LeakCheckMode::Panic);
        unsafe {
            let ptr = rt.alloc(128, 8, 1);
            // Free with wrong alignment.
            rt.free(128, 16, 1, ptr);
        }
    }

    #[test]
    #[should_panic(expected = "free() parameter mismatch")]
    fn test_free_count_mismatch_panic() {
        let mut rt = AllocLocal::new_raw_with_leak_check_mode(LeakCheckMode::Panic);
        unsafe {
            let ptr = rt.alloc(128, 8, 1);
            // Free with wrong count.
            rt.free(128, 8, 2, ptr);
        }
    }

    #[test]
    #[should_panic(expected = "free() called on untracked pointer")]
    fn test_free_untracked_pointer_panic() {
        let mut rt = AllocLocal::new_raw_with_leak_check_mode(LeakCheckMode::Panic);
        unsafe {
            // Allocate and free properly.
            let ptr = rt.alloc(128, 8, 1);
            rt.free(128, 8, 1, ptr);
            // Double free - pointer no longer tracked.
            rt.free(128, 8, 1, ptr);
        }
    }

    #[test]
    fn test_free_mismatch_warn_mode_does_not_panic() {
        let mut rt = AllocLocal::new_raw_with_leak_check_mode(LeakCheckMode::Warn);
        unsafe {
            let ptr = rt.alloc(128, 8, 1);
            // Free with wrong size - should warn but not panic.
            rt.free(64, 8, 1, ptr);
            rt.shutdown();
        }
    }

    #[test]
    fn test_free_untracked_warn_mode_does_not_panic() {
        let mut rt = AllocLocal::new_raw_with_leak_check_mode(LeakCheckMode::Warn);
        unsafe {
            let ptr = rt.alloc(128, 8, 1);
            rt.free(128, 8, 1, ptr);
            // Double free - should warn but not panic.
            rt.free(128, 8, 1, ptr);
            rt.shutdown();
        }
    }

    #[test]
    fn test_leak_warn_mode_does_not_panic() {
        let mut rt = AllocLocal::new_raw_with_leak_check_mode(LeakCheckMode::Warn);
        unsafe {
            let _leak = rt.alloc(128, 8, 1);
            // Should print warning but not panic.
            rt.shutdown();
        }
    }

    #[test]
    fn test_free_mismatch_ignore_mode_silent() {
        let mut rt = AllocLocal::new_raw_with_leak_check_mode(LeakCheckMode::Ignore);
        unsafe {
            let ptr = rt.alloc(128, 8, 1);
            // Free with wrong size - should be silently ignored.
            rt.free(64, 8, 1, ptr);
            rt.shutdown();
        }
    }

    #[test]
    fn test_free_untracked_ignore_mode_silent() {
        let mut rt = AllocLocal::new_raw_with_leak_check_mode(LeakCheckMode::Ignore);
        unsafe {
            let ptr = rt.alloc(128, 8, 1);
            rt.free(128, 8, 1, ptr);
            // Double free - should be silently ignored.
            rt.free(128, 8, 1, ptr);
            rt.shutdown();
        }
    }

    #[test]
    fn test_leak_many_allocations_truncates_output() {
        let mut rt = AllocLocal::new_raw_with_leak_check_mode(LeakCheckMode::Panic);
        unsafe {
            // Create 15 leaks - output should be truncated to 10 plus "... and N more".
            for _ in 0..15 {
                let _leak = rt.alloc(32, 8, 1);
            }

            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                rt.shutdown();
            }));

            assert!(result.is_err());
            if let Err(e) = result {
                let msg = e.downcast_ref::<String>().X();
                assert!(msg.contains("Leaked allocations: 15"));
                assert!(msg.contains("... and 5 more"));
            }
        }
    }
}

#[cfg(all(kani, not(target_arch = "wasm32")))]
mod kani_proofs {
    //! Bounded proofs of the allocator's arithmetic; see botdocs/kani.md.

    use super::unix_impl::{align_up_addr, align_up_ptr, size_to_class_index};
    use super::*;

    /// Every small size goes to the smallest class that holds it.
    ///
    /// The function's own debug assertions say the same, on the sizes a
    /// test happens to allocate; this is every size.
    #[kani::proof]
    fn size_class_is_the_smallest_that_fits() {
        let size: usize = kani::any();
        kani::assume(size <= MAX_SMALL_SIZE);
        let index = size_to_class_index(size);
        assert!(index < NUM_SIZE_CLASSES);
        assert!(size <= SIZE_CLASSES[index]);
        assert!(index == 0 || size > SIZE_CLASSES[index - 1]);
    }

    /// Aligning an address up moves it less than the alignment, to a
    /// multiple of it, for every alignment a large allocation can ask for.
    ///
    /// The bound on the address is where `addr + align - 1` would overflow,
    /// which no mapping's address comes near.
    #[kani::proof]
    fn align_up_addr_moves_less_than_the_alignment() {
        let addr: usize = kani::any();
        let align: usize = kani::any();
        kani::assume(align.is_power_of_two() && align <= 1 << 20);
        kani::assume(addr <= usize::MAX - align);
        let aligned = align_up_addr(addr, align);
        assert!(aligned >= addr);
        assert!(aligned & (align - 1) == 0);
        assert!(aligned - addr < align);
    }

    /// Aligning a pointer up gives it the aligned address.
    ///
    /// Bounded to addresses below 2^47, the top of user space on x86-64 and
    /// AArch64 with 4-level page tables. Kani's pointer model keeps 48 bits
    /// of offset, so an address that `map_addr` moves to 2^48 or past fails
    /// in the model though not on hardware; the unbounded arithmetic is the
    /// harness above.
    #[kani::proof]
    fn align_up_ptr_aligns_the_address() {
        let addr: usize = kani::any();
        let align: usize = kani::any();
        kani::assume(align.is_power_of_two() && align <= 1 << 20);
        kani::assume(addr < 1 << 47);
        let aligned = unsafe { align_up_ptr(std::ptr::without_provenance_mut(addr), align) }.addr();
        assert!(aligned == align_up_addr(addr, align));
    }
}

//! The runtime's B-trees, under each kind of key they search differently.
//!
//! The keys are `u32`, `i32` and `u64`, which a node compares in line, and
//! `string`, which a node compares by prefixes and then by bytes on the heap.
//! A string key owns a heap buffer, so a key cloned or destroyed inside the
//! tree is an allocation or a free, and what the tree does with its keys as it
//! splits, merges and rebalances shows there, where an integer key hides it.
//!
//! Two shapes of run, each against a map of `u32` values and a set, calling
//! the runtime's exports directly, as compiled code does:
//!
//! - **insert_remove** inserts `n` keys in a shuffled order into an empty
//!   tree, then removes them all in another.
//! - **get** and **contains** probe a tree of `n` keys built beforehand with
//!   `2n` keys in a shuffled order, half of them present, as `benchvs/maps`
//!   mostly does.
//!
//! Making the keys and building the probed trees are outside the timing.

use datalove_rt::c as rt;
use datalove_rtdt as rtdt;

fn main() {
    divan::main();
}

const SIZES: &[usize] = &[1_000, 10_000, 100_000];

/// A key type the benchmarks run under.
trait Key: Sized {
    const TAG: rtdt::TyTag;

    /// The `i`th key in order: `key(i) < key(j)` where `i < j`.
    unsafe fn make(handle: rt::LocalRtHandle, ty: &rtdt::TyDesc, i: usize) -> Self;

    /// Free what the key owns.
    unsafe fn destroy(&mut self, handle: rt::LocalRtHandle, ty: &rtdt::TyDesc);
}

impl Key for u32 {
    const TAG: rtdt::TyTag = rtdt::TyTag::U32;

    unsafe fn make(_: rt::LocalRtHandle, _: &rtdt::TyDesc, i: usize) -> u32 {
        i as u32
    }

    unsafe fn destroy(&mut self, _: rt::LocalRtHandle, _: &rtdt::TyDesc) {}
}

/// Half the keys below zero, so that a signed comparison is the one tested.
impl Key for i32 {
    const TAG: rtdt::TyTag = rtdt::TyTag::I32;

    unsafe fn make(_: rt::LocalRtHandle, _: &rtdt::TyDesc, i: usize) -> i32 {
        i as i32 - 1_000_000
    }

    unsafe fn destroy(&mut self, _: rt::LocalRtHandle, _: &rtdt::TyDesc) {}
}

/// Keys that differ in both halves, so that neither decides alone.
impl Key for u64 {
    const TAG: rtdt::TyTag = rtdt::TyTag::U64;

    unsafe fn make(_: rt::LocalRtHandle, _: &rtdt::TyDesc, i: usize) -> u64 {
        (i as u64) << 32 | (i as u64 * 7919) & 0xffff_ffff
    }

    unsafe fn destroy(&mut self, _: rt::LocalRtHandle, _: &rtdt::TyDesc) {}
}

/// Keys that share their first eleven bytes and differ in the rest.
impl Key for rtdt::String {
    const TAG: rtdt::TyTag = rtdt::TyTag::String;

    unsafe fn make(handle: rt::LocalRtHandle, ty: &rtdt::TyDesc, i: usize) -> rtdt::String {
        let s = format!("key number {i:010}");
        unsafe {
            let mut out = std::mem::MaybeUninit::<rtdt::String>::uninit();
            rt::dtlv_rti_string_create_local(handle, rtdt::AnyOut::new(out.as_mut_ptr() as *mut u8), ty);
            let mut string = out.assume_init();
            assert_eq!(rt::dtlv_rti_string_push_bytes_local(
                handle, rtdt::AnyMut::from_mut(&mut string), ty, s.as_ptr(), (s.len() as u32).into()), rt::RtStatus::Ok);
            string
        }
    }

    unsafe fn destroy(&mut self, handle: rt::LocalRtHandle, ty: &rtdt::TyDesc) {
        unsafe {
            rt::dtlv_rti_string_destroy_local(handle, rtdt::AnyOwned::new(self as *mut rtdt::String as *mut u8), ty);
        }
    }
}

/// Descriptors for the key, a `u32`, an `Option<u32>`, a map of the key to
/// `u32` and a set of the key, leaked: a benchmark process makes few.
struct Types {
    key: &'static rtdt::TyDesc,
    u32: &'static rtdt::TyDesc,
    option: &'static rtdt::TyDesc,
    option_payload: usize,
    map: &'static rtdt::TyDesc,
    set: &'static rtdt::TyDesc,
}

fn leak(type_tag: rtdt::TyTag, size: usize, align: usize, type_info: rtdt::TyInfo) -> &'static rtdt::TyDesc {
    Box::leak(Box::new(rtdt::TyDesc { type_tag, flags: 0, size: size as u32, align: align as u32, type_info }))
}

fn plain(type_tag: rtdt::TyTag, size: usize, align: usize) -> &'static rtdt::TyDesc {
    leak(type_tag, size, align, rtdt::TyInfo { nothing: rtdt::TyInfoNothing { unused: 0 } })
}

fn types<K: Key>() -> Types {
    let key = plain(K::TAG, size_of::<K>(), align_of::<K>());
    let u32 = plain(rtdt::TyTag::U32, 4, 4);
    let option = Box::leak(Box::new(rtdt::TyDesc {
        type_tag: rtdt::TyTag::Option,
        flags: 0,
        size: 0,
        align: 0,
        type_info: rtdt::TyInfo { option: rtdt::TyInfoOption { inner_tydesc: u32 } },
    }));
    let layout = rtdt::layout::compute_option_layout(rtdt::TyDescRef::from_ref(option));
    option.size = layout.size;
    option.align = layout.align;
    let map = leak(rtdt::TyTag::Map, size_of::<rtdt::Map>(), align_of::<rtdt::Map>(),
        rtdt::TyInfo { map: unsafe { rtdt::TyInfoMap::new(key, u32) } });
    let set = leak(rtdt::TyTag::Set, size_of::<rtdt::Set>(), align_of::<rtdt::Set>(),
        rtdt::TyInfo { set: unsafe { rtdt::TyInfoSet::new(key) } });
    Types { key, u32, option, option_payload: layout.payload_offset as usize, map, set }
}

/// A deterministic shuffle of `0..n`.
fn shuffled(n: usize, mut seed: u64) -> Vec<usize> {
    let mut v: Vec<usize> = (0..n).collect();
    for i in (1..n).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        v.swap(i, (seed % (i as u64 + 1)) as usize);
    }
    v
}

/// A runtime, and keys made in it.
struct Input<K: Key> {
    ty: &'static Types,
    handle: rt::LocalRtHandle,
    first: Vec<K>,
    second: Vec<K>,
}

impl<K: Key> Input<K> {
    fn new(ty: &'static Types, first: Vec<usize>, second: Vec<usize>) -> Input<K> {
        let handle = rt::dtlv_rti_init();
        let make = |order: Vec<usize>| order.into_iter().map(|i| unsafe { K::make(handle, ty.key, i) }).collect();
        Input { ty, handle, first: make(first), second: make(second) }
    }
}

/// The keys left are those a run borrowed rather than moved into a tree.
impl<K: Key> Drop for Input<K> {
    fn drop(&mut self) {
        unsafe {
            for key in self.first.iter_mut().chain(self.second.iter_mut()) {
                key.destroy(self.handle, self.ty.key);
            }
            rt::dtlv_rti_shutdown(self.handle);
        }
    }
}

/// Keys `0..n` to insert, and the same to remove, each in its own order.
fn insert_remove_input<K: Key>(ty: &'static Types, n: usize) -> Input<K> {
    Input::new(ty, shuffled(n, 0x9e3779b97f4a7c15), shuffled(n, 0xd1b54a32d192ed03))
}

/// The even keys below `2n` to build from, and every key below `2n` to probe.
fn probe_input<K: Key>(ty: &'static Types, n: usize) -> Input<K> {
    let evens = shuffled(n, 0x9e3779b97f4a7c15).into_iter().map(|i| 2 * i).collect();
    Input::new(ty, evens, shuffled(2 * n, 0xd1b54a32d192ed03))
}

unsafe fn map_create(ty: &Types, handle: rt::LocalRtHandle) -> rtdt::Map {
    let mut map = std::mem::MaybeUninit::<rtdt::Map>::uninit();
    unsafe {
        rt::dtlv_rti_btreemap_create_local(handle, rtdt::AnyOut::new(map.as_mut_ptr() as *mut u8), ty.map);
        map.assume_init()
    }
}

/// Insert the keys in `first`, moving them into the map.
unsafe fn map_fill<K: Key>(input: &mut Input<K>, map: &mut rtdt::Map) {
    let ty = input.ty;
    for (i, mut key) in std::mem::take(&mut input.first).into_iter().enumerate() {
        let mut value = i as u32;
        unsafe {
            assert_eq!(rt::dtlv_rti_btreemap_insert_local(
                input.handle, rtdt::AnyMut::from_mut(map), ty.map,
                rtdt::AnyOwned::new((&mut key) as *mut K as *mut u8), ty.key,
                rtdt::AnyOwned::new((&mut value) as *mut u32 as *mut u8), ty.u32), rt::RtStatus::Ok);
        }
        std::mem::forget(key);
    }
}

unsafe fn map_destroy(ty: &Types, handle: rt::LocalRtHandle, mut map: rtdt::Map) {
    unsafe {
        rt::dtlv_rti_btreemap_destroy_local(handle, rtdt::AnyOwned::new((&mut map) as *mut rtdt::Map as *mut u8), ty.map);
    }
}

unsafe fn set_create(ty: &Types, handle: rt::LocalRtHandle) -> rtdt::Set {
    let mut set = std::mem::MaybeUninit::<rtdt::Set>::uninit();
    unsafe {
        rt::dtlv_rti_btreeset_create_local(handle, rtdt::AnyOut::new(set.as_mut_ptr() as *mut u8), ty.set);
        set.assume_init()
    }
}

/// Insert the keys in `first`, moving them into the set.
unsafe fn set_fill<K: Key>(input: &mut Input<K>, set: &mut rtdt::Set) {
    let ty = input.ty;
    let mut added = false;
    for mut key in std::mem::take(&mut input.first) {
        unsafe {
            assert_eq!(rt::dtlv_rti_btreeset_insert_local(
                input.handle, rtdt::AnyMut::from_mut(set), ty.set,
                rtdt::AnyOwned::new((&mut key) as *mut K as *mut u8), ty.key,
                rtdt::AnyOut::new(&mut added as *mut bool as *mut u8)), rt::RtStatus::Ok);
        }
        std::mem::forget(key);
    }
}

unsafe fn set_destroy(ty: &Types, handle: rt::LocalRtHandle, mut set: rtdt::Set) {
    unsafe {
        rt::dtlv_rti_btreeset_destroy_local(handle, rtdt::AnyOwned::new((&mut set) as *mut rtdt::Set as *mut u8), ty.set);
    }
}

#[divan::bench(types = [u32, i32, u64, rtdt::String], args = SIZES)]
fn map_insert_remove<K: Key>(bencher: divan::Bencher, n: usize) {
    let ty: &'static Types = Box::leak(Box::new(types::<K>()));
    bencher.with_inputs(|| insert_remove_input::<K>(ty, n)).bench_local_values(|mut input| unsafe {
        let mut map = map_create(ty, input.handle);
        map_fill(&mut input, &mut map);
        for key in &input.second {
            assert_eq!(rt::dtlv_rti_btreemap_remove_local(
                input.handle, rtdt::AnyMut::from_mut(&mut map), ty.map, rtdt::AnyRef::from_ref(key), ty.key), rt::RtStatus::Ok);
        }
        assert_eq!(map.len, rtdt::Index::ZERO);
        map_destroy(ty, input.handle, map);
        input
    });
}

#[divan::bench(types = [u32, i32, u64, rtdt::String], args = SIZES)]
fn set_insert_remove<K: Key>(bencher: divan::Bencher, n: usize) {
    let ty: &'static Types = Box::leak(Box::new(types::<K>()));
    bencher.with_inputs(|| insert_remove_input::<K>(ty, n)).bench_local_values(|mut input| unsafe {
        let mut set = set_create(ty, input.handle);
        set_fill(&mut input, &mut set);
        let mut removed = false;
        for key in &input.second {
            assert_eq!(rt::dtlv_rti_btreeset_remove_local(
                input.handle, rtdt::AnyMut::from_mut(&mut set), ty.set, rtdt::AnyRef::from_ref(key), ty.key,
                rtdt::AnyOut::new(&mut removed as *mut bool as *mut u8)), rt::RtStatus::Ok);
            assert!(removed);
        }
        set_destroy(ty, input.handle, set);
        input
    });
}

/// A map of `n` keys, built, and `2n` keys to probe it with.
struct MapProbe<K: Key> {
    input: Input<K>,
    map: Option<rtdt::Map>,
}

impl<K: Key> Drop for MapProbe<K> {
    fn drop(&mut self) {
        if let Some(map) = self.map.take() {
            unsafe { map_destroy(self.input.ty, self.input.handle, map) };
        }
    }
}

#[divan::bench(types = [u32, i32, u64, rtdt::String], args = SIZES)]
fn map_get<K: Key>(bencher: divan::Bencher, n: usize) {
    let ty: &'static Types = Box::leak(Box::new(types::<K>()));
    let build = || unsafe {
        let mut input = probe_input::<K>(ty, n);
        let mut map = map_create(ty, input.handle);
        map_fill(&mut input, &mut map);
        MapProbe { input, map: Some(map) }
    };
    bencher.with_inputs(build).bench_local_refs(|probe| unsafe {
        let map = probe.map.as_ref().expect("the map is destroyed only on drop");
        let mut out = vec![0u8; ty.option.size as usize];
        let mut found = 0usize;
        for key in &probe.input.second {
            assert_eq!(rt::dtlv_rti_btreemap_get_local(
                probe.input.handle, rtdt::AnyRef::from_ref(map), ty.map, rtdt::AnyRef::from_ref(key), ty.key,
                rtdt::AnyOut::new(out.as_mut_ptr()), ty.option), rt::RtStatus::Ok);
            if out[0] == rtdt::OptionTag::Some as u8 {
                found += 1;
                divan::black_box(out[ty.option_payload]);
            }
        }
        assert_eq!(found, n);
    });
}

/// A set of `n` keys, built, and `2n` keys to probe it with.
struct SetProbe<K: Key> {
    input: Input<K>,
    set: Option<rtdt::Set>,
}

impl<K: Key> Drop for SetProbe<K> {
    fn drop(&mut self) {
        if let Some(set) = self.set.take() {
            unsafe { set_destroy(self.input.ty, self.input.handle, set) };
        }
    }
}

#[divan::bench(types = [u32, i32, u64, rtdt::String], args = SIZES)]
fn set_contains<K: Key>(bencher: divan::Bencher, n: usize) {
    let ty: &'static Types = Box::leak(Box::new(types::<K>()));
    let build = || unsafe {
        let mut input = probe_input::<K>(ty, n);
        let mut set = set_create(ty, input.handle);
        set_fill(&mut input, &mut set);
        SetProbe { input, set: Some(set) }
    };
    bencher.with_inputs(build).bench_local_refs(|probe| unsafe {
        let set = probe.set.as_ref().expect("the set is destroyed only on drop");
        let mut found = 0usize;
        for key in &probe.input.second {
            let mut contains = false;
            rt::dtlv_rti_btreeset_contains_local(
                probe.input.handle, rtdt::AnyRef::from_ref(set), ty.set, rtdt::AnyRef::from_ref(key), ty.key,
                rtdt::AnyOut::new(&mut contains as *mut bool as *mut u8));
            found += usize::from(contains);
        }
        assert_eq!(found, n);
    });
}

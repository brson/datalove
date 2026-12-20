//! Tests for table runtime functions.

use rmx::prelude::*;
use datalove_rtdt as rtdt;
use std::cell::RefCell;
use std::ptr;

// ============================================================================
// Type Descriptor Arena
// ============================================================================

/// Arena for allocating type descriptors in tests.
struct TyDescArena {
    ptrs: RefCell<Vec<*mut rtdt::TyDesc>>,
    // Keep column info arrays alive.
    col_arrays: RefCell<Vec<Vec<rtdt::TyInfoTableColumn>>>,
    // Keep column name strings alive.
    col_names: RefCell<Vec<String>>,
    // Keep tuple field arrays alive.
    field_arrays: RefCell<Vec<Vec<rtdt::TyInfoTupleField>>>,
}

impl TyDescArena {
    fn new() -> Self {
        Self {
            ptrs: RefCell::new(Vec::new()),
            col_arrays: RefCell::new(Vec::new()),
            col_names: RefCell::new(Vec::new()),
            field_arrays: RefCell::new(Vec::new()),
        }
    }

    fn alloc(&self, td: rtdt::TyDesc) -> *const rtdt::TyDesc {
        let ptr = Box::into_raw(Box::new(td));
        self.ptrs.borrow_mut().push(ptr);
        ptr
    }

    fn alloc_col_name(&self, name: &str) -> (*const u8, u32) {
        let s = name.S();
        let ptr = s.as_ptr();
        let len = s.len() as u32;
        self.col_names.borrow_mut().push(s);
        (ptr, len)
    }

    fn alloc_col_array(&self, cols: Vec<rtdt::TyInfoTableColumn>) -> *const rtdt::TyInfoTableColumn {
        let ptr = cols.as_ptr();
        self.col_arrays.borrow_mut().push(cols);
        ptr
    }

    fn alloc_field_array(&self, fields: Vec<rtdt::TyInfoTupleField>) -> *const rtdt::TyInfoTupleField {
        let ptr = fields.as_ptr();
        self.field_arrays.borrow_mut().push(fields);
        ptr
    }
}

impl Drop for TyDescArena {
    fn drop(&mut self) {
        for &ptr in self.ptrs.borrow().iter() {
            unsafe { drop(Box::from_raw(ptr)); }
        }
    }
}

// ============================================================================
// Test Helper Functions
// ============================================================================

fn create_u32_tydesc(arena: &TyDescArena) -> *const rtdt::TyDesc {
    arena.alloc(rtdt::TyDesc {
        type_tag: rtdt::TyTag::U32,
        flags: 0,
        size: 4,
        align: 4,
        type_info: rtdt::TyInfo {
            nothing: rtdt::TyInfoNothing { unused: 0 },
        },
    })
}

fn create_u64_tydesc(arena: &TyDescArena) -> *const rtdt::TyDesc {
    arena.alloc(rtdt::TyDesc {
        type_tag: rtdt::TyTag::U64,
        flags: 0,
        size: 8,
        align: 8,
        type_info: rtdt::TyInfo {
            nothing: rtdt::TyInfoNothing { unused: 0 },
        },
    })
}

/// Create a Table<u32> type descriptor (single column named "x").
fn create_table_u32_tydesc(arena: &TyDescArena) -> *const rtdt::TyDesc {
    let col_tydesc = create_u32_tydesc(arena);
    let (name_ptr, name_len) = arena.alloc_col_name("x");
    let columns = arena.alloc_col_array(vec![
        rtdt::TyInfoTableColumn {
            name: name_ptr,
            name_len,
            tydesc: col_tydesc,
        },
    ]);

    arena.alloc(rtdt::TyDesc {
        type_tag: rtdt::TyTag::Table,
        flags: 0,
        size: std::mem::size_of::<rtdt::Table>() as u32,
        align: std::mem::align_of::<rtdt::Table>() as u32,
        type_info: rtdt::TyInfo {
            table: rtdt::TyInfoTable {
                num_columns: 1,
                columns,
            },
        },
    })
}

/// Create a Table<u32, u64> type descriptor (two columns named "a", "b").
fn create_table_u32_u64_tydesc(arena: &TyDescArena) -> *const rtdt::TyDesc {
    let col0_tydesc = create_u32_tydesc(arena);
    let col1_tydesc = create_u64_tydesc(arena);
    let (name0_ptr, name0_len) = arena.alloc_col_name("a");
    let (name1_ptr, name1_len) = arena.alloc_col_name("b");
    let columns = arena.alloc_col_array(vec![
        rtdt::TyInfoTableColumn {
            name: name0_ptr,
            name_len: name0_len,
            tydesc: col0_tydesc,
        },
        rtdt::TyInfoTableColumn {
            name: name1_ptr,
            name_len: name1_len,
            tydesc: col1_tydesc,
        },
    ]);

    arena.alloc(rtdt::TyDesc {
        type_tag: rtdt::TyTag::Table,
        flags: 0,
        size: std::mem::size_of::<rtdt::Table>() as u32,
        align: std::mem::align_of::<rtdt::Table>() as u32,
        type_info: rtdt::TyInfo {
            table: rtdt::TyInfoTable {
                num_columns: 2,
                columns,
            },
        },
    })
}

/// Create a tuple (u32,) type descriptor for pushing single-column rows.
fn create_tuple_u32_tydesc(arena: &TyDescArena) -> *const rtdt::TyDesc {
    let u32_tydesc = create_u32_tydesc(arena);

    // Allocate fields array.
    let fields_ptr = arena.alloc_field_array(vec![
        rtdt::TyInfoTupleField {
            offset: 0,
            tydesc: u32_tydesc,
        },
    ]);

    arena.alloc(rtdt::TyDesc {
        type_tag: rtdt::TyTag::Tuple,
        flags: 0,
        size: 4,
        align: 4,
        type_info: rtdt::TyInfo {
            tuple: rtdt::TyInfoTuple {
                num_fields: 1,
                fields: fields_ptr,
            },
        },
    })
}

/// Create a tuple (u32, u64) type descriptor for pushing two-column rows.
fn create_tuple_u32_u64_tydesc(arena: &TyDescArena) -> *const rtdt::TyDesc {
    let u32_tydesc = create_u32_tydesc(arena);
    let u64_tydesc = create_u64_tydesc(arena);

    // Layout: u32 at offset 0, padding, u64 at offset 8.
    let fields_ptr = arena.alloc_field_array(vec![
        rtdt::TyInfoTupleField {
            offset: 0,
            tydesc: u32_tydesc,
        },
        rtdt::TyInfoTupleField {
            offset: 8,
            tydesc: u64_tydesc,
        },
    ]);

    arena.alloc(rtdt::TyDesc {
        type_tag: rtdt::TyTag::Tuple,
        flags: 0,
        size: 16,
        align: 8,
        type_info: rtdt::TyInfo {
            tuple: rtdt::TyInfoTuple {
                num_fields: 2,
                fields: fields_ptr,
            },
        },
    })
}

// ============================================================================
// Basic Tests
// ============================================================================

#[test]
fn test_table_create_empty() {
    let rt = datalove_rt::c::dtlv_rti_init();
    let arena = TyDescArena::new();
    assert!(!rt.is_null());

    let table_tydesc = create_table_u32_tydesc(&arena);

    let mut table = rtdt::Table {
        len: rtdt::Index::ZERO,
        capacity: rtdt::Index::ZERO,
        data: ptr::null(),
    };
    let table_ptr = &mut table as *mut rtdt::Table as *mut u8;

    unsafe {
        datalove_rt::c::dtlv_rti_table_create_local(rt, rtdt::AnyOut::new(table_ptr), &*table_tydesc)
    };

    assert_eq!(table.len, rtdt::Index::ZERO);
    assert_eq!(table.capacity, rtdt::Index::ZERO);
    assert!(table.data.is_null());

    // Destroy.
    unsafe {
        datalove_rt::c::dtlv_rti_table_destroy_local(rt, rtdt::AnyOwned::new(table_ptr), &*table_tydesc)
    };

    unsafe { datalove_rt::c::dtlv_rti_shutdown(rt) };
}

#[test]
fn test_table_push_and_len() {
    let rt = datalove_rt::c::dtlv_rti_init();
    let arena = TyDescArena::new();
    assert!(!rt.is_null());

    let table_tydesc = create_table_u32_tydesc(&arena);
    let row_tydesc = create_tuple_u32_tydesc(&arena);

    let mut table = rtdt::Table {
        len: rtdt::Index::ZERO,
        capacity: rtdt::Index::ZERO,
        data: ptr::null(),
    };
    let table_ptr = &mut table as *mut rtdt::Table as *mut u8;

    // Create table.
    unsafe {
        datalove_rt::c::dtlv_rti_table_create_local(rt, rtdt::AnyOut::new(table_ptr), &*table_tydesc)
    };

    // Push three rows.
    for i in 0u32..3 {
        #[repr(C)]
        struct Row { val: u32 }
        let row = Row { val: i * 10 };

        let status = unsafe {
            datalove_rt::c::dtlv_rti_table_push_row_local(
                rt,
                rtdt::AnyMut::new(table_ptr),
                &*table_tydesc,
                rtdt::AnyRef::from_ref(&row),
                &*row_tydesc,
            )
        };
        assert_eq!(status, datalove_rt::c::RtStatus::Ok);
    }

    // Check length.
    let len = unsafe { datalove_rt::c::dtlv_rti_table_len(rt, rtdt::AnyRef::new(table_ptr as *const u8), &*table_tydesc) };
    assert_eq!(len, 3);
    assert_eq!(table.len, rtdt::Index(3));

    // Verify elements via get.
    for i in 0u32..3 {
        let elem_ptr = unsafe {
            datalove_rt::c::dtlv_rti_table_get_local(
                rt,
                rtdt::AnyRef::new(table_ptr as *const u8),
                &*table_tydesc,
                i.into(),
                0,
            )
        };
        assert!(!elem_ptr.is_null());
        let val = unsafe { *(elem_ptr as *const u32) };
        assert_eq!(val, i * 10);
    }

    // Destroy.
    unsafe {
        datalove_rt::c::dtlv_rti_table_destroy_local(rt, rtdt::AnyOwned::new(table_ptr), &*table_tydesc)
    };

    unsafe { datalove_rt::c::dtlv_rti_shutdown(rt) };
}

#[test]
fn test_table_two_columns() {
    let rt = datalove_rt::c::dtlv_rti_init();
    let arena = TyDescArena::new();
    assert!(!rt.is_null());

    let table_tydesc = create_table_u32_u64_tydesc(&arena);
    let row_tydesc = create_tuple_u32_u64_tydesc(&arena);

    let mut table = rtdt::Table {
        len: rtdt::Index::ZERO,
        capacity: rtdt::Index::ZERO,
        data: ptr::null(),
    };
    let table_ptr = &mut table as *mut rtdt::Table as *mut u8;

    // Create table.
    unsafe {
        datalove_rt::c::dtlv_rti_table_create_local(rt, rtdt::AnyOut::new(table_ptr), &*table_tydesc)
    };

    // Push rows.
    #[repr(C)]
    struct Row { col0: u32, _pad: u32, col1: u64 }

    for i in 0u32..5 {
        let row = Row { col0: i, _pad: 0, col1: (i as u64) * 100 };

        let status = unsafe {
            datalove_rt::c::dtlv_rti_table_push_row_local(
                rt,
                rtdt::AnyMut::new(table_ptr),
                &*table_tydesc,
                rtdt::AnyRef::from_ref(&row),
                &*row_tydesc,
            )
        };
        assert_eq!(status, datalove_rt::c::RtStatus::Ok);
    }

    assert_eq!(table.len, rtdt::Index(5));

    // Verify elements.
    for i in 0u32..5 {
        let col0_ptr = unsafe {
            datalove_rt::c::dtlv_rti_table_get_local(rt, rtdt::AnyRef::new(table_ptr as *const u8), &*table_tydesc, i.into(), 0)
        };
        let col1_ptr = unsafe {
            datalove_rt::c::dtlv_rti_table_get_local(rt, rtdt::AnyRef::new(table_ptr as *const u8), &*table_tydesc, i.into(), 1)
        };
        assert!(!col0_ptr.is_null());
        assert!(!col1_ptr.is_null());

        let col0_val = unsafe { *(col0_ptr as *const u32) };
        let col1_val = unsafe { *(col1_ptr as *const u64) };
        assert_eq!(col0_val, i);
        assert_eq!(col1_val, (i as u64) * 100);
    }

    // Destroy.
    unsafe {
        datalove_rt::c::dtlv_rti_table_destroy_local(rt, rtdt::AnyOwned::new(table_ptr), &*table_tydesc)
    };

    unsafe { datalove_rt::c::dtlv_rti_shutdown(rt) };
}

#[test]
fn test_table_get_out_of_bounds() {
    let rt = datalove_rt::c::dtlv_rti_init();
    let arena = TyDescArena::new();
    assert!(!rt.is_null());

    let table_tydesc = create_table_u32_tydesc(&arena);
    let row_tydesc = create_tuple_u32_tydesc(&arena);

    let mut table = rtdt::Table {
        len: rtdt::Index::ZERO,
        capacity: rtdt::Index::ZERO,
        data: ptr::null(),
    };
    let table_ptr = &mut table as *mut rtdt::Table as *mut u8;

    unsafe { datalove_rt::c::dtlv_rti_table_create_local(rt, rtdt::AnyOut::new(table_ptr), &*table_tydesc) };

    // Push one row.
    #[repr(C)]
    struct Row { val: u32 }
    let row = Row { val: 42 };
    unsafe {
        assert_eq!(datalove_rt::c::dtlv_rti_table_push_row_local(
            rt,
            rtdt::AnyMut::new(table_ptr),
            &*table_tydesc,
            rtdt::AnyRef::from_ref(&row),
            &*row_tydesc,
        ), datalove_rt::c::RtStatus::Ok)
    };

    // Valid access.
    let ptr = unsafe {
        datalove_rt::c::dtlv_rti_table_get_local(rt, rtdt::AnyRef::new(table_ptr as *const u8), &*table_tydesc, 0, 0)
    };
    assert!(!ptr.is_null());

    // Out of bounds row.
    let ptr = unsafe {
        datalove_rt::c::dtlv_rti_table_get_local(rt, rtdt::AnyRef::new(table_ptr as *const u8), &*table_tydesc, 1, 0)
    };
    assert!(ptr.is_null());

    // Out of bounds column.
    let ptr = unsafe {
        datalove_rt::c::dtlv_rti_table_get_local(rt, rtdt::AnyRef::new(table_ptr as *const u8), &*table_tydesc, 0, 1)
    };
    assert!(ptr.is_null());

    unsafe { datalove_rt::c::dtlv_rti_table_destroy_local(rt, rtdt::AnyOwned::new(table_ptr), &*table_tydesc) };
    unsafe { datalove_rt::c::dtlv_rti_shutdown(rt) };
}

#[test]
fn test_table_clear() {
    let rt = datalove_rt::c::dtlv_rti_init();
    let arena = TyDescArena::new();
    assert!(!rt.is_null());

    let table_tydesc = create_table_u32_tydesc(&arena);
    let row_tydesc = create_tuple_u32_tydesc(&arena);

    let mut table = rtdt::Table {
        len: rtdt::Index::ZERO,
        capacity: rtdt::Index::ZERO,
        data: ptr::null(),
    };
    let table_ptr = &mut table as *mut rtdt::Table as *mut u8;

    unsafe { datalove_rt::c::dtlv_rti_table_create_local(rt, rtdt::AnyOut::new(table_ptr), &*table_tydesc) };

    // Push rows.
    #[repr(C)]
    struct Row { val: u32 }
    for i in 0..5 {
        let row = Row { val: i };
        unsafe {
            assert_eq!(datalove_rt::c::dtlv_rti_table_push_row_local(
                rt, rtdt::AnyMut::new(table_ptr), &*table_tydesc,
                rtdt::AnyRef::from_ref(&row), &*row_tydesc,
            ), datalove_rt::c::RtStatus::Ok)
        };
    }
    assert_eq!(table.len, rtdt::Index(5));
    let old_capacity = table.capacity;

    // Clear.
    unsafe {
        datalove_rt::c::dtlv_rti_table_clear_local(rt, rtdt::AnyMut::new(table_ptr), &*table_tydesc)
    };

    // Length is 0 but capacity preserved.
    assert_eq!(table.len, rtdt::Index::ZERO);
    assert_eq!(table.capacity, old_capacity);

    unsafe { datalove_rt::c::dtlv_rti_table_destroy_local(rt, rtdt::AnyOwned::new(table_ptr), &*table_tydesc) };
    unsafe { datalove_rt::c::dtlv_rti_shutdown(rt) };
}

#[test]
fn test_table_clone() {
    let rt = datalove_rt::c::dtlv_rti_init();
    let arena = TyDescArena::new();
    assert!(!rt.is_null());

    let table_tydesc = create_table_u32_tydesc(&arena);
    let row_tydesc = create_tuple_u32_tydesc(&arena);

    let mut table = rtdt::Table {
        len: rtdt::Index::ZERO,
        capacity: rtdt::Index::ZERO,
        data: ptr::null(),
    };
    let table_ptr = &mut table as *mut rtdt::Table as *mut u8;

    unsafe { datalove_rt::c::dtlv_rti_table_create_local(rt, rtdt::AnyOut::new(table_ptr), &*table_tydesc) };

    // Push rows.
    #[repr(C)]
    struct Row { val: u32 }
    for i in 0..3 {
        let row = Row { val: i * 10 };
        unsafe {
            assert_eq!(datalove_rt::c::dtlv_rti_table_push_row_local(
                rt, rtdt::AnyMut::new(table_ptr), &*table_tydesc,
                rtdt::AnyRef::from_ref(&row), &*row_tydesc,
            ), datalove_rt::c::RtStatus::Ok)
        };
    }

    // Clone.
    let mut cloned = rtdt::Table {
        len: rtdt::Index::ZERO,
        capacity: rtdt::Index::ZERO,
        data: ptr::null(),
    };
    let cloned_ptr = &mut cloned as *mut rtdt::Table as *mut u8;

    unsafe {
        assert_eq!(datalove_rt::c::dtlv_rti_clone_local(
            rt,
            rtdt::AnyRef::new(table_ptr as *const u8),
            &*table_tydesc,
            rtdt::AnyOut::new(cloned_ptr),
            &*table_tydesc,
        ), datalove_rt::c::RtStatus::Ok)
    };

    // Verify clone has same data.
    assert_eq!(cloned.len, table.len);
    assert_ne!(cloned.data, table.data); // Different allocation.

    for i in 0u32..3 {
        let elem_ptr = unsafe {
            datalove_rt::c::dtlv_rti_table_get_local(rt, rtdt::AnyRef::new(cloned_ptr as *const u8), &*table_tydesc, i.into(), 0)
        };
        let val = unsafe { *(elem_ptr as *const u32) };
        assert_eq!(val, i * 10);
    }

    // Destroy both.
    unsafe { datalove_rt::c::dtlv_rti_table_destroy_local(rt, rtdt::AnyOwned::new(table_ptr), &*table_tydesc) };
    unsafe { datalove_rt::c::dtlv_rti_table_destroy_local(rt, rtdt::AnyOwned::new(cloned_ptr), &*table_tydesc) };
    unsafe { datalove_rt::c::dtlv_rti_shutdown(rt) };
}

#[test]
fn test_table_eq() {
    let rt = datalove_rt::c::dtlv_rti_init();
    let arena = TyDescArena::new();
    assert!(!rt.is_null());

    let table_tydesc = create_table_u32_tydesc(&arena);
    let row_tydesc = create_tuple_u32_tydesc(&arena);

    // Create two tables with same data.
    let mut table1 = rtdt::Table { len: rtdt::Index::ZERO, capacity: rtdt::Index::ZERO, data: ptr::null() };
    let mut table2 = rtdt::Table { len: rtdt::Index::ZERO, capacity: rtdt::Index::ZERO, data: ptr::null() };
    let table1_ptr = &mut table1 as *mut rtdt::Table as *mut u8;
    let table2_ptr = &mut table2 as *mut rtdt::Table as *mut u8;

    unsafe { datalove_rt::c::dtlv_rti_table_create_local(rt, rtdt::AnyOut::new(table1_ptr), &*table_tydesc) };
    unsafe { datalove_rt::c::dtlv_rti_table_create_local(rt, rtdt::AnyOut::new(table2_ptr), &*table_tydesc) };

    #[repr(C)]
    struct Row { val: u32 }
    for i in 0..3 {
        let row = Row { val: i };
        unsafe {
            assert_eq!(datalove_rt::c::dtlv_rti_table_push_row_local(
                rt, rtdt::AnyMut::new(table1_ptr), &*table_tydesc,
                rtdt::AnyRef::from_ref(&row), &*row_tydesc,
            ), datalove_rt::c::RtStatus::Ok);
            assert_eq!(datalove_rt::c::dtlv_rti_table_push_row_local(
                rt, rtdt::AnyMut::new(table2_ptr), &*table_tydesc,
                rtdt::AnyRef::from_ref(&row), &*row_tydesc,
            ), datalove_rt::c::RtStatus::Ok);
        };
    }

    // Should be equal.
    let eq = unsafe {
        datalove_rt::c::dtlv_rti_eq_local(
            rt,
            rtdt::AnyRef::new(table1_ptr as *const u8), &*table_tydesc,
            rtdt::AnyRef::new(table2_ptr as *const u8), &*table_tydesc,
        )
    };
    assert_eq!(eq, datalove_rt::c::RtEq::Equals);

    // Push another row to table2, now not equal.
    let row = Row { val: 99 };
    unsafe {
        assert_eq!(datalove_rt::c::dtlv_rti_table_push_row_local(
            rt, rtdt::AnyMut::new(table2_ptr), &*table_tydesc,
            rtdt::AnyRef::from_ref(&row), &*row_tydesc,
        ), datalove_rt::c::RtStatus::Ok)
    };

    let eq = unsafe {
        datalove_rt::c::dtlv_rti_eq_local(
            rt,
            rtdt::AnyRef::new(table1_ptr as *const u8), &*table_tydesc,
            rtdt::AnyRef::new(table2_ptr as *const u8), &*table_tydesc,
        )
    };
    assert_eq!(eq, datalove_rt::c::RtEq::NotEquals);

    unsafe { datalove_rt::c::dtlv_rti_table_destroy_local(rt, rtdt::AnyOwned::new(table1_ptr), &*table_tydesc) };
    unsafe { datalove_rt::c::dtlv_rti_table_destroy_local(rt, rtdt::AnyOwned::new(table2_ptr), &*table_tydesc) };
    unsafe { datalove_rt::c::dtlv_rti_shutdown(rt) };
}

#[test]
fn test_table_cmp() {
    let rt = datalove_rt::c::dtlv_rti_init();
    let arena = TyDescArena::new();
    assert!(!rt.is_null());

    let table_tydesc = create_table_u32_tydesc(&arena);
    let row_tydesc = create_tuple_u32_tydesc(&arena);

    let mut table1 = rtdt::Table { len: rtdt::Index::ZERO, capacity: rtdt::Index::ZERO, data: ptr::null() };
    let mut table2 = rtdt::Table { len: rtdt::Index::ZERO, capacity: rtdt::Index::ZERO, data: ptr::null() };
    let table1_ptr = &mut table1 as *mut rtdt::Table as *mut u8;
    let table2_ptr = &mut table2 as *mut rtdt::Table as *mut u8;

    unsafe { datalove_rt::c::dtlv_rti_table_create_local(rt, rtdt::AnyOut::new(table1_ptr), &*table_tydesc) };
    unsafe { datalove_rt::c::dtlv_rti_table_create_local(rt, rtdt::AnyOut::new(table2_ptr), &*table_tydesc) };

    #[repr(C)]
    struct Row { val: u32 }

    // table1: [1, 2]
    // table2: [1, 3]
    for &v in &[1u32, 2] {
        let row = Row { val: v };
        unsafe {
            assert_eq!(datalove_rt::c::dtlv_rti_table_push_row_local(
                rt, rtdt::AnyMut::new(table1_ptr), &*table_tydesc,
                rtdt::AnyRef::from_ref(&row), &*row_tydesc,
            ), datalove_rt::c::RtStatus::Ok)
        };
    }
    for &v in &[1u32, 3] {
        let row = Row { val: v };
        unsafe {
            assert_eq!(datalove_rt::c::dtlv_rti_table_push_row_local(
                rt, rtdt::AnyMut::new(table2_ptr), &*table_tydesc,
                rtdt::AnyRef::from_ref(&row), &*row_tydesc,
            ), datalove_rt::c::RtStatus::Ok)
        };
    }

    // table1 < table2 (because 2 < 3 at row 1).
    let ord = unsafe {
        datalove_rt::c::dtlv_rti_cmp_local(
            rt,
            rtdt::AnyRef::new(table1_ptr as *const u8), &*table_tydesc,
            rtdt::AnyRef::new(table2_ptr as *const u8), &*table_tydesc,
        )
    };
    assert_eq!(ord, datalove_rt::c::RtOrdering::Less);

    unsafe { datalove_rt::c::dtlv_rti_table_destroy_local(rt, rtdt::AnyOwned::new(table1_ptr), &*table_tydesc) };
    unsafe { datalove_rt::c::dtlv_rti_table_destroy_local(rt, rtdt::AnyOwned::new(table2_ptr), &*table_tydesc) };
    unsafe { datalove_rt::c::dtlv_rti_shutdown(rt) };
}

/// Test that a table as long as an index counts refuses another row.
///
/// The table is faked full, over a buffer that isn't there: the push should
/// fail before touching it.
#[test]
fn test_table_full_index_refuses_row() {
    let rt = datalove_rt::c::dtlv_rti_init();
    let arena = TyDescArena::new();
    let table_tydesc = create_table_u32_tydesc(&arena);
    let row_tydesc = create_tuple_u32_tydesc(&arena);

    let mut table = rtdt::Table {
        len: rtdt::Index(rtdt::IndexRepr::MAX),
        capacity: rtdt::Index(rtdt::IndexRepr::MAX),
        data: ptr::NonNull::<u32>::dangling().as_ptr() as *const u8,
    };

    #[repr(C)]
    struct Row { val: u32 }
    let row = Row { val: 42 };
    let status = unsafe {
        datalove_rt::c::dtlv_rti_table_push_row_local(
            rt,
            rtdt::AnyMut::from_mut(&mut table),
            &*table_tydesc,
            rtdt::AnyRef::from_ref(&row),
            &*row_tydesc,
        )
    };
    assert_eq!(status, datalove_rt::c::RtStatus::Error);
    assert_eq!(table.len, rtdt::Index(rtdt::IndexRepr::MAX));

    unsafe { datalove_rt::c::dtlv_rti_shutdown(rt) };
}

// ============================================================================
// Setting Elements
// ============================================================================

fn create_string_tydesc(arena: &TyDescArena) -> *const rtdt::TyDesc {
    arena.alloc(rtdt::TyDesc {
        type_tag: rtdt::TyTag::String,
        flags: 0,
        size: std::mem::size_of::<rtdt::String>() as u32,
        align: std::mem::align_of::<rtdt::String>() as u32,
        type_info: rtdt::TyInfo { nothing: rtdt::TyInfoNothing { unused: 0 } },
    })
}

/// A table of one `string` column named "s", and the tuple of a row of it.
fn create_table_string_tydescs(arena: &TyDescArena) -> (*const rtdt::TyDesc, *const rtdt::TyDesc, *const rtdt::TyDesc) {
    let string_tydesc = create_string_tydesc(arena);
    let (name_ptr, name_len) = arena.alloc_col_name("s");
    let columns = arena.alloc_col_array(vec![
        rtdt::TyInfoTableColumn { name: name_ptr, name_len, tydesc: string_tydesc },
    ]);
    let table_tydesc = arena.alloc(rtdt::TyDesc {
        type_tag: rtdt::TyTag::Table,
        flags: 0,
        size: std::mem::size_of::<rtdt::Table>() as u32,
        align: std::mem::align_of::<rtdt::Table>() as u32,
        type_info: rtdt::TyInfo { table: rtdt::TyInfoTable { num_columns: 1, columns } },
    });
    let fields = arena.alloc_field_array(vec![rtdt::TyInfoTupleField { offset: 0, tydesc: string_tydesc }]);
    let row_tydesc = arena.alloc(rtdt::TyDesc {
        type_tag: rtdt::TyTag::Tuple,
        flags: 0,
        size: std::mem::size_of::<rtdt::String>() as u32,
        align: std::mem::align_of::<rtdt::String>() as u32,
        type_info: rtdt::TyInfo { tuple: rtdt::TyInfoTuple { num_fields: 1, fields } },
    });
    (table_tydesc, row_tydesc, string_tydesc)
}

unsafe fn make_string(rt: datalove_rt::c::LocalRtHandle, tydesc: *const rtdt::TyDesc, s: &str) -> rtdt::String {
    unsafe {
        let mut out = std::mem::MaybeUninit::<rtdt::String>::uninit();
        datalove_rt::c::dtlv_rti_string_create_local(rt, rtdt::AnyOut::new(out.as_mut_ptr() as *mut u8), &*tydesc);
        let mut string = out.assume_init();
        assert_eq!(datalove_rt::c::dtlv_rti_string_push_bytes_local(
            rt, rtdt::AnyMut::from_mut(&mut string), &*tydesc, s.as_ptr(), (s.len() as u32).into()), datalove_rt::c::RtStatus::Ok);
        string
    }
}

/// Setting an element moves the new value in and destroys the old one; past
/// the end it destroys the new value, which is taken either way. The leak
/// check sees a value cloned in, as one used to be, or left behind.
#[test]
fn test_table_set_moves_the_value_in() {
    let rt = datalove_rt::c::dtlv_rti_init();
    let arena = TyDescArena::new();
    let (table_tydesc, row_tydesc, string_tydesc) = create_table_string_tydescs(&arena);

    let mut table = rtdt::Table { len: rtdt::Index::ZERO, capacity: rtdt::Index::ZERO, data: ptr::null() };
    let table_ptr = &mut table as *mut rtdt::Table as *mut u8;
    unsafe { datalove_rt::c::dtlv_rti_table_create_local(rt, rtdt::AnyOut::new(table_ptr), &*table_tydesc) };

    // A pushed row is consumed.
    for text in ["first", "second"] {
        let row = unsafe { make_string(rt, string_tydesc, text) };
        unsafe {
            assert_eq!(datalove_rt::c::dtlv_rti_table_push_row_local(
                rt, rtdt::AnyMut::new(table_ptr), &*table_tydesc, rtdt::AnyRef::from_ref(&row), &*row_tydesc), datalove_rt::c::RtStatus::Ok);
        }
        std::mem::forget(row);
    }

    // Whether the row was in bounds.
    let set = |row: u32, col: u32, text: &str| unsafe {
        let mut value = make_string(rt, string_tydesc, text);
        let mut in_bounds = false;
        datalove_rt::c::dtlv_rti_table_set_local(
            rt, rtdt::AnyMut::new(table_ptr), &*table_tydesc, row.into(), col,
            rtdt::AnyOwned::new(&mut value as *mut rtdt::String as *mut u8), &*string_tydesc,
            &mut in_bounds);
        std::mem::forget(value);
        in_bounds
    };
    let get = |row: u32| unsafe {
        let ptr = datalove_rt::c::dtlv_rti_table_get_local(
            rt, rtdt::AnyRef::new(table_ptr as *const u8), &*table_tydesc, row.into(), 0);
        (*(ptr as *const rtdt::String)).as_str().S()
    };

    assert!(set(1, 0, "replaced"));
    assert_eq!(get(0), "first");
    assert_eq!(get(1), "replaced");
    assert!(!set(2, 0, "past the last row"));
    assert_eq!(get(0), "first");
    assert_eq!(get(1), "replaced");

    unsafe { datalove_rt::c::dtlv_rti_table_destroy_local(rt, rtdt::AnyOwned::new(table_ptr), &*table_tydesc) };
    unsafe { datalove_rt::c::dtlv_rti_shutdown(rt) };
}

// ============================================================================
// Tables of No Columns
// ============================================================================

/// A table type with no columns, `{||}`.
fn create_table_no_columns_tydesc(arena: &TyDescArena) -> *const rtdt::TyDesc {
    let columns = arena.alloc_col_array(Vec::new());
    arena.alloc(rtdt::TyDesc {
        type_tag: rtdt::TyTag::Table,
        flags: 0,
        size: std::mem::size_of::<rtdt::Table>() as u32,
        align: std::mem::align_of::<rtdt::Table>() as u32,
        type_info: rtdt::TyInfo {
            table: rtdt::TyInfoTable { num_columns: 0, columns },
        },
    })
}

/// The empty tuple, a row of a table with no columns.
fn create_tuple_empty_tydesc(arena: &TyDescArena) -> *const rtdt::TyDesc {
    let fields = arena.alloc_field_array(Vec::new());
    arena.alloc(rtdt::TyDesc {
        type_tag: rtdt::TyTag::Tuple,
        flags: 0,
        size: 0,
        align: 1,
        type_info: rtdt::TyInfo {
            tuple: rtdt::TyInfoTuple { num_fields: 0, fields },
        },
    })
}

/// A table of no columns still counts its rows, and holds a buffer, of no
/// bytes, once it has any: a null buffer is the empty table's alone.
#[test]
fn test_table_no_columns_builds_with_its_rows() {
    let rt = datalove_rt::c::dtlv_rti_init();
    let arena = TyDescArena::new();
    let table_tydesc = create_table_no_columns_tydesc(&arena);
    let row_tydesc = create_tuple_empty_tydesc(&arena);

    let mut table = rtdt::Table { len: rtdt::Index::ZERO, capacity: rtdt::Index::ZERO, data: ptr::null() };
    let table_ptr = &mut table as *mut rtdt::Table as *mut u8;
    let mut rows = [(); 3];
    unsafe {
        assert_eq!(datalove_rt::c::dtlv_rti_table_build_from_rows_local(
            rt, rtdt::AnyOut::new(table_ptr), &*table_tydesc,
            rows.as_mut_ptr() as *mut u8, &*row_tydesc, 3,
        ), datalove_rt::c::RtStatus::Ok);
    }
    assert_eq!(table.len, rtdt::Index(3));
    assert!(!table.data.is_null());

    unsafe { datalove_rt::c::dtlv_rti_table_destroy_local(rt, rtdt::AnyOwned::new(table_ptr), &*table_tydesc) };
    unsafe { datalove_rt::c::dtlv_rti_shutdown(rt) };
}

/// Rows pushed onto a table of no columns survive a clone.
#[test]
fn test_table_no_columns_clones_its_rows() {
    let rt = datalove_rt::c::dtlv_rti_init();
    let arena = TyDescArena::new();
    let table_tydesc = create_table_no_columns_tydesc(&arena);
    let row_tydesc = create_tuple_empty_tydesc(&arena);

    let mut table = rtdt::Table { len: rtdt::Index::ZERO, capacity: rtdt::Index::ZERO, data: ptr::null() };
    let table_ptr = &mut table as *mut rtdt::Table as *mut u8;
    unsafe { datalove_rt::c::dtlv_rti_table_create_local(rt, rtdt::AnyOut::new(table_ptr), &*table_tydesc) };
    for _ in 0..3 {
        unsafe {
            assert_eq!(datalove_rt::c::dtlv_rti_table_push_row_local(
                rt, rtdt::AnyMut::new(table_ptr), &*table_tydesc,
                rtdt::AnyRef::from_ref(&()), &*row_tydesc,
            ), datalove_rt::c::RtStatus::Ok);
        }
    }
    assert_eq!(table.len, rtdt::Index(3));
    assert!(!table.data.is_null());

    let mut cloned = rtdt::Table { len: rtdt::Index::ZERO, capacity: rtdt::Index::ZERO, data: ptr::null() };
    let cloned_ptr = &mut cloned as *mut rtdt::Table as *mut u8;
    unsafe {
        assert_eq!(datalove_rt::c::dtlv_rti_clone_local(
            rt, rtdt::AnyRef::new(table_ptr as *const u8), &*table_tydesc,
            rtdt::AnyOut::new(cloned_ptr), &*table_tydesc,
        ), datalove_rt::c::RtStatus::Ok);
    }
    assert_eq!(cloned.len, rtdt::Index(3));
    let eq = unsafe {
        datalove_rt::c::dtlv_rti_eq_local(
            rt,
            rtdt::AnyRef::new(table_ptr as *const u8), &*table_tydesc,
            rtdt::AnyRef::new(cloned_ptr as *const u8), &*table_tydesc,
        )
    };
    assert_eq!(eq, datalove_rt::c::RtEq::Equals);

    unsafe { datalove_rt::c::dtlv_rti_table_destroy_local(rt, rtdt::AnyOwned::new(table_ptr), &*table_tydesc) };
    unsafe { datalove_rt::c::dtlv_rti_table_destroy_local(rt, rtdt::AnyOwned::new(cloned_ptr), &*table_tydesc) };
    unsafe { datalove_rt::c::dtlv_rti_shutdown(rt) };
}

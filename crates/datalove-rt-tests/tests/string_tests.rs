//! Tests for string runtime functions.

use rmx::prelude::*;
use datalove_rtdt as rtdt;
use datalove_rt::c::RtStatus;

/// Create a String type descriptor.
fn create_string_tydesc() -> Box<rtdt::TyDesc> {
    Box::new(rtdt::TyDesc {
        type_tag: rtdt::TyTag::String,
        flags: 0,
        size: std::mem::size_of::<rtdt::String>() as u32,
        align: std::mem::align_of::<rtdt::String>() as u32,
        type_info: rtdt::TyInfo {
            nothing: rtdt::TyInfoNothing { unused: 0 },
        },
    })
}

/// Create a wrong (non-String) type descriptor for error testing.
fn create_wrong_tydesc() -> Box<rtdt::TyDesc> {
    Box::new(rtdt::TyDesc {
        type_tag: rtdt::TyTag::U32,
        flags: 0,
        size: 4,
        align: 4,
        type_info: rtdt::TyInfo {
            nothing: rtdt::TyInfoNothing { unused: 0 },
        },
    })
}

/// Helper to get string contents as bytes.
unsafe fn get_string_bytes(s: &rtdt::String) -> &[u8] {
    if s.data().is_null() || s.size() == rtdt::Index::ZERO {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(s.data(), s.size().as_usize()) }
    }
}

// ============================================================================
// Create Tests
// ============================================================================

/// Test creating an empty string.
#[test]
fn test_string_create_empty() -> AnyResult<()> {
    let rt = datalove_rt::c::dtlv_rti_init();
    assert!(!rt.is_null());

    let tydesc = create_string_tydesc();

    let mut string = std::mem::MaybeUninit::<rtdt::String>::uninit();
    unsafe {
        datalove_rt::c::dtlv_rti_string_create_local(
            rt,
            rtdt::AnyOut::new(string.as_mut_ptr() as *mut u8),
            &*tydesc,
        )
    };

    let string = unsafe { string.assume_init() };
    assert!(string.data().is_null());
    assert_eq!(string.size(), rtdt::Index::ZERO);
    assert_eq!(string.capacity(), rtdt::Index::ZERO);

    unsafe { datalove_rt::c::dtlv_rti_shutdown(rt) };
    Ok(())
}

/// Test create with wrong type tag.
#[test]
fn test_string_create_wrong_type() -> AnyResult<()> {
    let rt = datalove_rt::c::dtlv_rti_init();
    let wrong_tydesc = create_wrong_tydesc();

    let mut string = std::mem::MaybeUninit::<rtdt::String>::uninit();
    let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        datalove_rt::c::dtlv_rti_string_create_local(
            rt,
            rtdt::AnyOut::new(string.as_mut_ptr() as *mut u8),
            &*wrong_tydesc,
        )
    }));
    assert!(refused.is_err(), "refused, as only a bug would ask");

    unsafe { datalove_rt::c::dtlv_rti_shutdown(rt) };
    Ok(())
}

// ============================================================================
// Destroy Tests
// ============================================================================

/// Test destroying an empty string.
#[test]
fn test_string_destroy_empty() -> AnyResult<()> {
    let rt = datalove_rt::c::dtlv_rti_init();
    let tydesc = create_string_tydesc();

    let mut string = std::mem::MaybeUninit::<rtdt::String>::uninit();
    unsafe {
        datalove_rt::c::dtlv_rti_string_create_local(
            rt,
            rtdt::AnyOut::new(string.as_mut_ptr() as *mut u8),
            &*tydesc,
        );
    }
    let mut string = unsafe { string.assume_init() };

    unsafe {
        datalove_rt::c::dtlv_rti_string_destroy_local(
            rt,
            rtdt::AnyOwned::new(&mut string as *mut rtdt::String as *mut u8),
            &*tydesc,
        )
    };
    assert!(string.data().is_null());
    assert_eq!(string.size(), rtdt::Index::ZERO);
    assert_eq!(string.capacity(), rtdt::Index::ZERO);

    unsafe { datalove_rt::c::dtlv_rti_shutdown(rt) };
    Ok(())
}

/// Test destroying a string with data.
#[test]
fn test_string_destroy_with_data() -> AnyResult<()> {
    let rt = datalove_rt::c::dtlv_rti_init();
    let tydesc = create_string_tydesc();

    let mut string = std::mem::MaybeUninit::<rtdt::String>::uninit();
    unsafe {
        datalove_rt::c::dtlv_rti_string_create_local(
            rt,
            rtdt::AnyOut::new(string.as_mut_ptr() as *mut u8),
            &*tydesc,
        );
    }
    let mut string = unsafe { string.assume_init() };

    // Push some data.
    let data = b"hello world";
    unsafe {
        assert_eq!(datalove_rt::c::dtlv_rti_string_push_bytes_local(
            rt,
            rtdt::AnyMut::from_mut(&mut string),
            &*tydesc,
            data.as_ptr(),
            (data.len() as u32).into(),
        ), datalove_rt::c::RtStatus::Ok);
    }
    assert!(!string.data().is_null());

    // Destroy.
    unsafe {
        datalove_rt::c::dtlv_rti_string_destroy_local(
            rt,
            rtdt::AnyOwned::new(&mut string as *mut rtdt::String as *mut u8),
            &*tydesc,
        )
    };
    assert!(string.data().is_null());
    assert_eq!(string.size(), rtdt::Index::ZERO);
    assert_eq!(string.capacity(), rtdt::Index::ZERO);

    unsafe { datalove_rt::c::dtlv_rti_shutdown(rt) };
    Ok(())
}

/// Test destroy with wrong type tag.
#[test]
fn test_string_destroy_wrong_type() -> AnyResult<()> {
    let rt = datalove_rt::c::dtlv_rti_init();
    let wrong_tydesc = create_wrong_tydesc();

    let mut string = rtdt::String::new();

    let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        datalove_rt::c::dtlv_rti_string_destroy_local(
            rt,
            rtdt::AnyOwned::new(&mut string as *mut rtdt::String as *mut u8),
            &*wrong_tydesc,
        )
    }));
    assert!(refused.is_err(), "refused, as only a bug would ask");

    unsafe { datalove_rt::c::dtlv_rti_shutdown(rt) };
    Ok(())
}

// ============================================================================
// Push Bytes Tests
// ============================================================================

/// Test pushing bytes to an empty string.
#[test]
fn test_string_push_bytes_to_empty() -> AnyResult<()> {
    let rt = datalove_rt::c::dtlv_rti_init();
    let tydesc = create_string_tydesc();

    let mut string = std::mem::MaybeUninit::<rtdt::String>::uninit();
    unsafe {
        datalove_rt::c::dtlv_rti_string_create_local(
            rt,
            rtdt::AnyOut::new(string.as_mut_ptr() as *mut u8),
            &*tydesc,
        );
    }
    let mut string = unsafe { string.assume_init() };

    let data = b"hello";
    let status = unsafe {
        datalove_rt::c::dtlv_rti_string_push_bytes_local(
            rt,
            rtdt::AnyMut::from_mut(&mut string),
            &*tydesc,
            data.as_ptr(),
            (data.len() as u32).into(),
        )
    };
    assert_eq!(status, RtStatus::Ok);
    assert!(!string.data().is_null());
    assert_eq!(string.size(), rtdt::Index(5));
    assert!(string.capacity() >= rtdt::Index(5));
    assert_eq!(unsafe { get_string_bytes(&string) }, b"hello");

    // Clean up.
    unsafe {
        datalove_rt::c::dtlv_rti_string_destroy_local(
            rt,
            rtdt::AnyOwned::new(&mut string as *mut rtdt::String as *mut u8),
            &*tydesc,
        );
        datalove_rt::c::dtlv_rti_shutdown(rt);
    }
    Ok(())
}

/// Test pushing multiple times to trigger reallocation.
#[test]
fn test_string_push_bytes_multiple() -> AnyResult<()> {
    let rt = datalove_rt::c::dtlv_rti_init();
    let tydesc = create_string_tydesc();

    let mut string = std::mem::MaybeUninit::<rtdt::String>::uninit();
    unsafe {
        datalove_rt::c::dtlv_rti_string_create_local(
            rt,
            rtdt::AnyOut::new(string.as_mut_ptr() as *mut u8),
            &*tydesc,
        );
    }
    let mut string = unsafe { string.assume_init() };

    // Push "hello".
    unsafe {
        assert_eq!(datalove_rt::c::dtlv_rti_string_push_bytes_local(
            rt,
            rtdt::AnyMut::from_mut(&mut string),
            &*tydesc,
            b"hello".as_ptr(),
            5,
        ), datalove_rt::c::RtStatus::Ok);
    }

    // Push " ".
    unsafe {
        assert_eq!(datalove_rt::c::dtlv_rti_string_push_bytes_local(
            rt,
            rtdt::AnyMut::from_mut(&mut string),
            &*tydesc,
            b" ".as_ptr(),
            1,
        ), datalove_rt::c::RtStatus::Ok);
    }

    // Push "world".
    unsafe {
        assert_eq!(datalove_rt::c::dtlv_rti_string_push_bytes_local(
            rt,
            rtdt::AnyMut::from_mut(&mut string),
            &*tydesc,
            b"world".as_ptr(),
            5,
        ), datalove_rt::c::RtStatus::Ok);
    }

    assert_eq!(string.size(), rtdt::Index(11));
    assert_eq!(unsafe { get_string_bytes(&string) }, b"hello world");

    // Clean up.
    unsafe {
        datalove_rt::c::dtlv_rti_string_destroy_local(
            rt,
            rtdt::AnyOwned::new(&mut string as *mut rtdt::String as *mut u8),
            &*tydesc,
        );
        datalove_rt::c::dtlv_rti_shutdown(rt);
    }
    Ok(())
}

/// Test pushing empty bytes (zero length).
#[test]
fn test_string_push_bytes_empty() -> AnyResult<()> {
    let rt = datalove_rt::c::dtlv_rti_init();
    let tydesc = create_string_tydesc();

    let mut string = std::mem::MaybeUninit::<rtdt::String>::uninit();
    unsafe {
        datalove_rt::c::dtlv_rti_string_create_local(
            rt,
            rtdt::AnyOut::new(string.as_mut_ptr() as *mut u8),
            &*tydesc,
        );
    }
    let mut string = unsafe { string.assume_init() };

    // Push zero bytes - should succeed and do nothing.
    let status = unsafe {
        datalove_rt::c::dtlv_rti_string_push_bytes_local(
            rt,
            rtdt::AnyMut::from_mut(&mut string),
            &*tydesc,
            b"".as_ptr(),
            0,
        )
    };
    assert_eq!(status, RtStatus::Ok);
    assert!(string.data().is_null());
    assert_eq!(string.size(), rtdt::Index::ZERO);

    unsafe { datalove_rt::c::dtlv_rti_shutdown(rt) };
    Ok(())
}

/// Test pushing large data to trigger capacity growth.
#[test]
fn test_string_push_bytes_large() -> AnyResult<()> {
    let rt = datalove_rt::c::dtlv_rti_init();
    let tydesc = create_string_tydesc();

    let mut string = std::mem::MaybeUninit::<rtdt::String>::uninit();
    unsafe {
        datalove_rt::c::dtlv_rti_string_create_local(
            rt,
            rtdt::AnyOut::new(string.as_mut_ptr() as *mut u8),
            &*tydesc,
        );
    }
    let mut string = unsafe { string.assume_init() };

    // Push 1000 bytes, all ASCII.
    let large_data: Vec<u8> = (0..1000).map(|i| (i % 128) as u8).collect();
    let status = unsafe {
        datalove_rt::c::dtlv_rti_string_push_bytes_local(
            rt,
            rtdt::AnyMut::from_mut(&mut string),
            &*tydesc,
            large_data.as_ptr(),
            (large_data.len() as u32).into(),
        )
    };
    assert_eq!(status, RtStatus::Ok);
    assert_eq!(string.size(), rtdt::Index(1000));
    assert!(string.capacity() >= rtdt::Index(1000));
    assert_eq!(unsafe { get_string_bytes(&string) }, large_data.as_slice());

    // Clean up.
    unsafe {
        datalove_rt::c::dtlv_rti_string_destroy_local(
            rt,
            rtdt::AnyOwned::new(&mut string as *mut rtdt::String as *mut u8),
            &*tydesc,
        );
        datalove_rt::c::dtlv_rti_shutdown(rt);
    }
    Ok(())
}

/// Test push with wrong type tag.
#[test]
fn test_string_push_bytes_wrong_type() -> AnyResult<()> {
    let rt = datalove_rt::c::dtlv_rti_init();
    let wrong_tydesc = create_wrong_tydesc();

    let mut string = rtdt::String::new();

    let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        datalove_rt::c::dtlv_rti_string_push_bytes_local(
            rt,
            rtdt::AnyMut::from_mut(&mut string),
            &*wrong_tydesc,
            b"test".as_ptr(),
            4,
        )
    }));
    assert!(refused.is_err(), "pushing to a string through another type's descriptor");

    unsafe { datalove_rt::c::dtlv_rti_shutdown(rt) };
    Ok(())
}

// ============================================================================
// Clear Tests
// ============================================================================

/// Test clearing an empty string.
#[test]
fn test_string_clear_empty() -> AnyResult<()> {
    let rt = datalove_rt::c::dtlv_rti_init();
    let tydesc = create_string_tydesc();

    let mut string = std::mem::MaybeUninit::<rtdt::String>::uninit();
    unsafe {
        datalove_rt::c::dtlv_rti_string_create_local(
            rt,
            rtdt::AnyOut::new(string.as_mut_ptr() as *mut u8),
            &*tydesc,
        );
    }
    let mut string = unsafe { string.assume_init() };

    unsafe {
        datalove_rt::c::dtlv_rti_string_clear_local(
            rt,
            rtdt::AnyMut::from_mut(&mut string),
            &*tydesc,
        )
    };
    assert_eq!(string.size(), rtdt::Index::ZERO);

    unsafe { datalove_rt::c::dtlv_rti_shutdown(rt) };
    Ok(())
}

/// Test clearing a string with data (capacity retained).
#[test]
fn test_string_clear_with_data() -> AnyResult<()> {
    let rt = datalove_rt::c::dtlv_rti_init();
    let tydesc = create_string_tydesc();

    let mut string = std::mem::MaybeUninit::<rtdt::String>::uninit();
    unsafe {
        datalove_rt::c::dtlv_rti_string_create_local(
            rt,
            rtdt::AnyOut::new(string.as_mut_ptr() as *mut u8),
            &*tydesc,
        );
    }
    let mut string = unsafe { string.assume_init() };

    // Push data.
    unsafe {
        assert_eq!(datalove_rt::c::dtlv_rti_string_push_bytes_local(
            rt,
            rtdt::AnyMut::from_mut(&mut string),
            &*tydesc,
            b"hello world".as_ptr(),
            11,
        ), datalove_rt::c::RtStatus::Ok);
    }
    assert_eq!(string.size(), rtdt::Index(11));
    let old_capacity = string.capacity();
    let old_data = string.data();

    // Clear.
    unsafe {
        datalove_rt::c::dtlv_rti_string_clear_local(
            rt,
            rtdt::AnyMut::from_mut(&mut string),
            &*tydesc,
        )
    };
    assert_eq!(string.size(), rtdt::Index::ZERO);
    // Capacity and data pointer should be retained.
    assert_eq!(string.capacity(), old_capacity);
    assert_eq!(string.data(), old_data);

    // Clean up.
    unsafe {
        datalove_rt::c::dtlv_rti_string_destroy_local(
            rt,
            rtdt::AnyOwned::new(&mut string as *mut rtdt::String as *mut u8),
            &*tydesc,
        );
        datalove_rt::c::dtlv_rti_shutdown(rt);
    }
    Ok(())
}

/// Test clear then push (reuse buffer).
#[test]
fn test_string_clear_then_push() -> AnyResult<()> {
    let rt = datalove_rt::c::dtlv_rti_init();
    let tydesc = create_string_tydesc();

    let mut string = std::mem::MaybeUninit::<rtdt::String>::uninit();
    unsafe {
        datalove_rt::c::dtlv_rti_string_create_local(
            rt,
            rtdt::AnyOut::new(string.as_mut_ptr() as *mut u8),
            &*tydesc,
        );
    }
    let mut string = unsafe { string.assume_init() };

    // Push "hello".
    unsafe {
        assert_eq!(datalove_rt::c::dtlv_rti_string_push_bytes_local(
            rt,
            rtdt::AnyMut::from_mut(&mut string),
            &*tydesc,
            b"hello".as_ptr(),
            5,
        ), datalove_rt::c::RtStatus::Ok);
    }
    let old_data = string.data();

    // Clear.
    unsafe {
        datalove_rt::c::dtlv_rti_string_clear_local(
            rt,
            rtdt::AnyMut::from_mut(&mut string),
            &*tydesc,
        );
    }

    // Push "hi" - should reuse the buffer.
    unsafe {
        assert_eq!(datalove_rt::c::dtlv_rti_string_push_bytes_local(
            rt,
            rtdt::AnyMut::from_mut(&mut string),
            &*tydesc,
            b"hi".as_ptr(),
            2,
        ), datalove_rt::c::RtStatus::Ok);
    }
    assert_eq!(string.size(), rtdt::Index(2));
    assert_eq!(string.data(), old_data); // Same buffer.
    assert_eq!(unsafe { get_string_bytes(&string) }, b"hi");

    // Clean up.
    unsafe {
        datalove_rt::c::dtlv_rti_string_destroy_local(
            rt,
            rtdt::AnyOwned::new(&mut string as *mut rtdt::String as *mut u8),
            &*tydesc,
        );
        datalove_rt::c::dtlv_rti_shutdown(rt);
    }
    Ok(())
}

/// Test clear with wrong type tag.
#[test]
fn test_string_clear_wrong_type() -> AnyResult<()> {
    let rt = datalove_rt::c::dtlv_rti_init();
    let wrong_tydesc = create_wrong_tydesc();

    let mut string = rtdt::String::new();

    let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        datalove_rt::c::dtlv_rti_string_clear_local(
            rt,
            rtdt::AnyMut::from_mut(&mut string),
            &*wrong_tydesc,
        )
    }));
    assert!(refused.is_err(), "refused, as only a bug would ask");

    unsafe { datalove_rt::c::dtlv_rti_shutdown(rt) };
    Ok(())
}

// ============================================================================
// Edge Case Tests
// ============================================================================

/// Test UTF-8 data preservation.
#[test]
fn test_string_utf8_data() -> AnyResult<()> {
    let rt = datalove_rt::c::dtlv_rti_init();
    let tydesc = create_string_tydesc();

    let mut string = std::mem::MaybeUninit::<rtdt::String>::uninit();
    unsafe {
        datalove_rt::c::dtlv_rti_string_create_local(
            rt,
            rtdt::AnyOut::new(string.as_mut_ptr() as *mut u8),
            &*tydesc,
        );
    }
    let mut string = unsafe { string.assume_init() };

    // Push UTF-8 encoded data.
    let utf8_data = "hello \u{1F600} world"; // Contains emoji.
    let bytes = utf8_data.as_bytes();
    let status = unsafe {
        datalove_rt::c::dtlv_rti_string_push_bytes_local(
            rt,
            rtdt::AnyMut::from_mut(&mut string),
            &*tydesc,
            bytes.as_ptr(),
            (bytes.len() as u32).into(),
        )
    };
    assert_eq!(status, RtStatus::Ok);
    assert_eq!(unsafe { get_string_bytes(&string) }, bytes);

    // Verify it's valid UTF-8.
    let result = std::str::from_utf8(unsafe { get_string_bytes(&string) });
    assert!(result.is_ok());
    assert_eq!(result.X(), utf8_data);

    // Clean up.
    unsafe {
        datalove_rt::c::dtlv_rti_string_destroy_local(
            rt,
            rtdt::AnyOwned::new(&mut string as *mut rtdt::String as *mut u8),
            &*tydesc,
        );
        datalove_rt::c::dtlv_rti_shutdown(rt);
    }
    Ok(())
}

/// A string holds UTF-8: other bytes are a bug to push, nulls kept.
#[test]
fn test_string_refuses_bytes_not_utf8() -> AnyResult<()> {
    let rt = datalove_rt::c::dtlv_rti_init();
    let tydesc = create_string_tydesc();

    let mut string = std::mem::MaybeUninit::<rtdt::String>::uninit();
    unsafe {
        datalove_rt::c::dtlv_rti_string_create_local(
            rt,
            rtdt::AnyOut::new(string.as_mut_ptr() as *mut u8),
            &*tydesc,
        );
    }
    let mut string = unsafe { string.assume_init() };

    // Bytes that are not UTF-8 are refused, and the string left as it was.
    let binary_data: [u8; 8] = [0x00, 0xFF, 0x01, 0xFE, 0x00, 0x00, 0xAB, 0xCD];
    let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        datalove_rt::c::dtlv_rti_string_push_bytes_local(
            rt,
            rtdt::AnyMut::from_mut(&mut string),
            &*tydesc,
            binary_data.as_ptr(),
            (binary_data.len() as u32).into(),
        )
    }));
    assert!(refused.is_err(), "pushing bytes that are not UTF-8");
    assert_eq!(string.size(), rtdt::Index::ZERO);

    // Null bytes are UTF-8, and kept.
    let nulls = b"a\0b\0";
    let status = unsafe {
        datalove_rt::c::dtlv_rti_string_push_bytes_local(
            rt,
            rtdt::AnyMut::from_mut(&mut string),
            &*tydesc,
            nulls.as_ptr(),
            (nulls.len() as u32).into(),
        )
    };
    assert_eq!(status, RtStatus::Ok);
    assert_eq!(unsafe { get_string_bytes(&string) }, nulls);

    // Clean up.
    unsafe {
        datalove_rt::c::dtlv_rti_string_destroy_local(
            rt,
            rtdt::AnyOwned::new(&mut string as *mut rtdt::String as *mut u8),
            &*tydesc,
        );
        datalove_rt::c::dtlv_rti_shutdown(rt);
    }
    Ok(())
}

/// Test capacity doubling behavior.
#[test]
fn test_string_capacity_growth() -> AnyResult<()> {
    let rt = datalove_rt::c::dtlv_rti_init();
    let tydesc = create_string_tydesc();

    let mut string = std::mem::MaybeUninit::<rtdt::String>::uninit();
    unsafe {
        datalove_rt::c::dtlv_rti_string_create_local(
            rt,
            rtdt::AnyOut::new(string.as_mut_ptr() as *mut u8),
            &*tydesc,
        );
    }
    let mut string = unsafe { string.assume_init() };

    // Push small amount to get initial capacity.
    unsafe {
        assert_eq!(datalove_rt::c::dtlv_rti_string_push_bytes_local(
            rt,
            rtdt::AnyMut::from_mut(&mut string),
            &*tydesc,
            b"a".as_ptr(),
            1,
        ), datalove_rt::c::RtStatus::Ok);
    }
    let initial_capacity = string.capacity();
    assert!(initial_capacity >= rtdt::Index(8)); // Minimum capacity is 8.

    // Keep pushing until we exceed capacity.
    let chunk = b"12345678"; // 8 bytes.
    for _ in 0..10 {
        unsafe {
            assert_eq!(datalove_rt::c::dtlv_rti_string_push_bytes_local(
                rt,
                rtdt::AnyMut::from_mut(&mut string),
                &*tydesc,
                chunk.as_ptr(),
                (chunk.len() as u32).into(),
            ), datalove_rt::c::RtStatus::Ok);
        }
    }

    // Should have grown.
    assert!(string.capacity() > initial_capacity);
    assert_eq!(string.size(), rtdt::Index(1 + 80)); // 1 + 10*8.

    // Clean up.
    unsafe {
        datalove_rt::c::dtlv_rti_string_destroy_local(
            rt,
            rtdt::AnyOwned::new(&mut string as *mut rtdt::String as *mut u8),
            &*tydesc,
        );
        datalove_rt::c::dtlv_rti_shutdown(rt);
    }
    Ok(())
}

/// Test that a string as long as an index counts refuses more bytes.
///
/// The string is faked full, over a buffer that isn't there: the push should
/// fail before touching it.
#[test]
fn test_string_push_bytes_full_index() -> AnyResult<()> {
    let rt = datalove_rt::c::dtlv_rti_init();
    let tydesc = create_string_tydesc();

    // SAFETY: none -- this breaks the string invariant on purpose, with no
    // buffer behind it. The push has to fail on the length before it reads
    // or writes a byte, which is what is being tested.
    let mut string = unsafe {
        rtdt::String::from_raw_parts(
            std::ptr::NonNull::<u8>::dangling().as_ptr(),
            rtdt::Index(rtdt::IndexRepr::MAX),
            rtdt::Index(rtdt::IndexRepr::MAX),
        )
    };
    let bytes = b"x";

    let status = unsafe {
        datalove_rt::c::dtlv_rti_string_push_bytes_local(
            rt,
            rtdt::AnyMut::from_mut(&mut string),
            &*tydesc,
            bytes.as_ptr(),
            bytes.len() as rtdt::IndexRepr,
        )
    };
    assert_eq!(status, RtStatus::Error);
    assert_eq!(string.size(), rtdt::Index(rtdt::IndexRepr::MAX));

    unsafe { datalove_rt::c::dtlv_rti_shutdown(rt) };
    Ok(())
}

//! Calling convention bridge between interpreter and JIT code.
//!
//! Converts between interpreter's Value/Destination and JIT's raw pointer convention.
//! The bridge enters a function through its adapter, which takes every argument
//! by pointer and writes every result through sret, so it only needs void
//! dispatch; compiled functions call each other by a register convention of
//! their own (`codegen::build_signature_for_func`).

use datalove_datafun_interp::Destination;
use datalove_datafun_ir::IrCodeUnit;
use datalove_rt::c::LocalRtHandle;
use datalove_rtdt as rtdt;

/// Maximum number of function parameters supported by direct dispatch: all of
/// the entry words but the runtime handle and `sret`.
const MAX_DIRECT_ARGS: usize = datalove_datafun_interp::MAX_ENTRY_WORDS - 2;

/// How many words entering `func` takes, beside the runtime handle and `sret`.
///
/// One per parameter, then one descriptor per type parameter. This is
/// `build_signature`'s layout, counted.
fn entry_width(func: &IrCodeUnit) -> usize {
    match func.function_context() {
        Some(ctx) => ctx.param_types.len() + ctx.type_param_count as usize,
        None => 0,
    }
}

/// Whether `func` is narrow enough to be entered from outside compiled code.
///
/// `call_words` transmutes the entry point to one of a fixed set of `extern
/// "C"` function pointer types, one per arity, so a wider function has no type
/// to be called through. Asked before compiling rather than at the call, because
/// a function that cannot be entered is one there is no point compiling, and
/// finding out at the call meant a program that ran under the interpreter failed
/// under the jit.
pub fn enterable(func: &IrCodeUnit) -> bool {
    entry_width(func) <= MAX_DIRECT_ARGS
}

/// Call a JIT-compiled function from the interpreter.
///
/// JIT functions use this calling convention:
/// - First param: rt_handle (pointer to runtime)
/// - Second param (non-Unit returns): sret pointer for return value
/// - Next params: pointers to argument values
/// - Then one descriptor per type parameter
///
/// That is `build_signature`'s layout, in the cranelift codegen the jit
/// shares with the AOT backend.
///
/// All returns are written via sret pointer. No register returns.
pub unsafe fn call_jit(
    code_ptr: *const u8,
    uses_sret: bool,
    rt_handle: LocalRtHandle,
    args: &[*mut u8],
    ret_dest: Destination,
    type_params: &[*const rtdt::TyDesc],
) {
    assert!(
        args.len() + type_params.len() <= MAX_DIRECT_ARGS,
        "entering a function of {} words, which `enterable` should have refused before \
         it was compiled",
        args.len() + type_params.len(),
    );

    // Build argument array: [rt_handle, sret?, arg_ptrs...]
    let mut raw_args: [*mut u8; MAX_DIRECT_ARGS + 2] = [std::ptr::null_mut(); MAX_DIRECT_ARGS + 2];
    let mut arg_idx = 0;

    // rt_handle is always first.
    raw_args[arg_idx] = rt_handle;
    arg_idx += 1;

    // sret pointer for non-Unit returns.
    if uses_sret {
        raw_args[arg_idx] = ret_dest.ptr;
        arg_idx += 1;
    }

    // User arguments (all passed by pointer).
    for arg in args {
        raw_args[arg_idx] = *arg;
        arg_idx += 1;
    }

    // Then one descriptor per type parameter. No argument carries these, so
    // they arrive already worked out: from the call site when the interpreter
    // is calling, or forwarded out of the caller's own trailing arguments when
    // jit code is.
    for tydesc in type_params {
        raw_args[arg_idx] = *tydesc as *mut u8;
        arg_idx += 1;
    }

    // All functions return void (results written via sret pointer).
    unsafe { call_words(code_ptr, &raw_args[..arg_idx]) }
}

/// Enter compiled code with the words it takes, as `call_jit` lays them out.
///
/// # Safety
///
/// `code_ptr` is compiled code whose signature is `args`, one pointer-sized
/// word each.
///
/// The words are pointers, not integers: every one the code takes is a
/// pointer, and passing them as integers would drop their provenance.
pub unsafe fn call_words(code_ptr: *const u8, args: &[*mut u8]) {
    let arg_count = args.len();

    type Fn1 = unsafe extern "C-unwind" fn(*mut u8);
    type Fn2 = unsafe extern "C-unwind" fn(*mut u8, *mut u8);
    type Fn3 = unsafe extern "C-unwind" fn(*mut u8, *mut u8, *mut u8);
    type Fn4 = unsafe extern "C-unwind" fn(*mut u8, *mut u8, *mut u8, *mut u8);
    type Fn5 = unsafe extern "C-unwind" fn(*mut u8, *mut u8, *mut u8, *mut u8, *mut u8);
    type Fn6 = unsafe extern "C-unwind" fn(*mut u8, *mut u8, *mut u8, *mut u8, *mut u8, *mut u8);
    type Fn7 = unsafe extern "C-unwind" fn(*mut u8, *mut u8, *mut u8, *mut u8, *mut u8, *mut u8, *mut u8);
    type Fn8 = unsafe extern "C-unwind" fn(*mut u8, *mut u8, *mut u8, *mut u8, *mut u8, *mut u8, *mut u8, *mut u8);
    type Fn9 = unsafe extern "C-unwind" fn(*mut u8, *mut u8, *mut u8, *mut u8, *mut u8, *mut u8, *mut u8, *mut u8, *mut u8);
    type Fn10 = unsafe extern "C-unwind" fn(*mut u8, *mut u8, *mut u8, *mut u8, *mut u8, *mut u8, *mut u8, *mut u8, *mut u8, *mut u8);

    unsafe {
        match arg_count {
            1 => { let f: Fn1 = std::mem::transmute(code_ptr); f(args[0]); }
            2 => { let f: Fn2 = std::mem::transmute(code_ptr); f(args[0], args[1]); }
            3 => { let f: Fn3 = std::mem::transmute(code_ptr); f(args[0], args[1], args[2]); }
            4 => { let f: Fn4 = std::mem::transmute(code_ptr); f(args[0], args[1], args[2], args[3]); }
            5 => { let f: Fn5 = std::mem::transmute(code_ptr); f(args[0], args[1], args[2], args[3], args[4]); }
            6 => { let f: Fn6 = std::mem::transmute(code_ptr); f(args[0], args[1], args[2], args[3], args[4], args[5]); }
            7 => { let f: Fn7 = std::mem::transmute(code_ptr); f(args[0], args[1], args[2], args[3], args[4], args[5], args[6]); }
            8 => { let f: Fn8 = std::mem::transmute(code_ptr); f(args[0], args[1], args[2], args[3], args[4], args[5], args[6], args[7]); }
            9 => { let f: Fn9 = std::mem::transmute(code_ptr); f(args[0], args[1], args[2], args[3], args[4], args[5], args[6], args[7], args[8]); }
            10 => { let f: Fn10 = std::mem::transmute(code_ptr); f(args[0], args[1], args[2], args[3], args[4], args[5], args[6], args[7], args[8], args[9]); }
            // `enterable` caps the width at `MAX_DIRECT_ARGS`, and the runtime
            // handle and `sret` pointer are the only two on top of it.
            _ => panic!("entering a function of {} words, which has no arm here", arg_count),
        }
    };
}

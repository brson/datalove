//! Bigint arithmetic operations for the Datalove runtime.

use crate::c::impls::rt_local::RtResult;
use datalove_rtdt as rtdt;
use crate::c::impls::rt_local::RtLocal;

const MAX_LIMBS: usize = rtdt::Int::MAX_LIMBS;

/// Write zero for a result too large for an `Int`, and fail as out of memory.
///
/// An int with more limbs than its size counts is treated as though the
/// memory for it had been asked for and refused; see `RtLocal::out_of_memory`.
/// The zero is so that a caller that goes on to drop the result has a well
/// formed `Int` to drop.
fn too_large(rt: &mut RtLocal, result: &mut rtdt::Int) -> RtResult {
    result.data = std::ptr::null();
    result.size_and_sign = 0;
    result.capacity = rtdt::Index::ZERO;
    Err(rt.out_of_memory())
}

// ============================================================================
// Magnitude arithmetic
// ============================================================================
//
// The arithmetic on limbs, apart from the memory it goes into. A magnitude is
// its limbs least significant first with no leading zero limb, and zero has
// none. Each operation takes the limbs to write as a slice the caller
// allocated, of the capacity the matching `*_capacity` gives or the doc says,
// and returns how many it wrote.
//
// They are pure and generic over the limb, so that Kani proves them; see
// botdocs/kani.md. The runtime's limb is a `u32`. At that width a proof that
// a product or quotient has the right value asks the solver to show two
// 64-bit multipliers or dividers equivalent, which it does not finish; at a
// `u8` limb the same algorithm's values are 16 and 24 bits wide, and it does.

use std::ops::{Add, BitAnd, BitOr, Div, Mul, Rem, Shl, Shr, Sub};

/// A limb of a magnitude, with the double-width arithmetic its operations
/// carry in.
pub(crate) trait Limb: Copy + Ord + Default {
    /// The limb's width in bits.
    const BITS: u32;

    /// Twice the limb's width, unsigned: a sum or product of limbs with its
    /// carry.
    type Wide: Copy
        + Ord
        + Add<Output = Self::Wide>
        + Sub<Output = Self::Wide>
        + Mul<Output = Self::Wide>
        + Div<Output = Self::Wide>
        + Rem<Output = Self::Wide>
        + BitOr<Output = Self::Wide>
        + BitAnd<Output = Self::Wide>
        + Shl<u32, Output = Self::Wide>
        + Shr<u32, Output = Self::Wide>;

    /// Twice the limb's width, signed: a difference of limbs with its borrow.
    type Signed: Copy
        + Ord
        + Add<Output = Self::Signed>
        + Sub<Output = Self::Signed>
        + Shl<u32, Output = Self::Signed>
        + Shr<u32, Output = Self::Signed>;

    fn wide(self) -> Self::Wide;
    fn signed(self) -> Self::Signed;
    fn wide_from(value: u8) -> Self::Wide;
    fn signed_from(value: i8) -> Self::Signed;
    /// The low limb of a wide value.
    fn low(value: Self::Wide) -> Self;
    /// The low limb of a signed value, as two's complement.
    fn low_signed(value: Self::Signed) -> Self;
    /// A wide value, which must be under half its range, as signed.
    fn wide_as_signed(value: Self::Wide) -> Self::Signed;
    fn leading_zeros(self) -> u32;
    fn is_zero(self) -> bool {
        self == Self::default()
    }
}

macro_rules! impl_limb {
    ($limb:ty, $wide:ty, $signed:ty) => {
        impl Limb for $limb {
            const BITS: u32 = <$limb>::BITS;
            type Wide = $wide;
            type Signed = $signed;
            fn wide(self) -> $wide { self as $wide }
            fn signed(self) -> $signed { self as $signed }
            fn wide_from(value: u8) -> $wide { value as $wide }
            fn signed_from(value: i8) -> $signed { value as $signed }
            fn low(value: $wide) -> $limb { value as $limb }
            fn low_signed(value: $signed) -> $limb { value as $limb }
            fn wide_as_signed(value: $wide) -> $signed { value as $signed }
            fn leading_zeros(self) -> u32 { <$limb>::leading_zeros(self) }
        }
    };
}

impl_limb!(u32, u64, i64);

/// A four-bit limb, under Kani alone: the runtime's algorithms at a width
/// where a proof of their values finishes.
#[cfg(kani)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub(crate) struct Nibble(u8);

#[cfg(kani)]
impl Limb for Nibble {
    const BITS: u32 = 4;
    type Wide = u8;
    type Signed = i8;
    fn wide(self) -> u8 { self.0 }
    fn signed(self) -> i8 { self.0 as i8 }
    fn wide_from(value: u8) -> u8 { value }
    fn signed_from(value: i8) -> i8 { value }
    fn low(value: u8) -> Nibble { Nibble(value & 0xf) }
    fn low_signed(value: i8) -> Nibble { Nibble(value as u8 & 0xf) }
    fn wide_as_signed(value: u8) -> i8 { value as i8 }
    fn leading_zeros(self) -> u32 { self.0.leading_zeros() - 4 }
}

/// Compare two magnitudes: -1 if a < b, 0 if a == b, 1 if a > b.
fn compare_magnitude<L: Limb>(a_limbs: &[L], b_limbs: &[L]) -> i32 {
    if a_limbs.len() != b_limbs.len() {
        return if a_limbs.len() < b_limbs.len() { -1 } else { 1 };
    }

    for i in (0..a_limbs.len()).rev() {
        if a_limbs[i] < b_limbs[i] {
            return -1;
        } else if a_limbs[i] > b_limbs[i] {
            return 1;
        }
    }

    0
}

/// How many limbs a sum of magnitudes can take: one more than the longer, for
/// a carry out of the top, unless one is zero and there can be none.
fn sum_capacity(a_len: usize, b_len: usize) -> usize {
    let max_len = a_len.max(b_len);
    if a_len == 0 || b_len == 0 { max_len } else { max_len + 1 }
}

/// The limb at `i`, or zero past the end.
fn limb_at<L: Limb>(limbs: &[L], i: usize) -> L {
    limbs.get(i).copied().unwrap_or_default()
}

/// Write a + b into `out`, which holds `sum_capacity` limbs; the sum's length.
fn add_magnitude_into<L: Limb>(out: &mut [L], a_limbs: &[L], b_limbs: &[L]) -> usize {
    let max_len = a_limbs.len().max(b_limbs.len());
    let mut carry = L::wide_from(0);
    for i in 0..max_len {
        let sum = limb_at(a_limbs, i).wide() + limb_at(b_limbs, i).wide() + carry;
        out[i] = L::low(sum);
        carry = sum >> L::BITS;
    }
    let mut len = max_len;
    if carry > L::wide_from(0) {
        out[len] = L::low(carry);
        len += 1;
    }
    len
}

/// The difference of two limbs less a borrow, as the limb it leaves and the
/// borrow out.
fn sub_limbs<L: Limb>(a: L, b: L, borrow: L::Signed) -> (L, L::Signed) {
    let diff = a.signed() - b.signed() - borrow;
    let borrow = if diff < L::signed_from(0) { L::signed_from(1) } else { L::signed_from(0) };
    (L::low_signed(diff + (borrow << L::BITS)), borrow)
}

/// Write a - b into `out`, which holds as many limbs as `a`, for a > b; the
/// difference's length once its leading zeros are dropped, at least one.
fn sub_magnitude_into<L: Limb>(out: &mut [L], a_limbs: &[L], b_limbs: &[L]) -> usize {
    let mut borrow = L::signed_from(0);
    for i in 0..a_limbs.len() {
        (out[i], borrow) = sub_limbs(a_limbs[i], limb_at(b_limbs, i), borrow);
    }
    let mut len = a_limbs.len();
    while len > 1 && out[len - 1].is_zero() {
        len -= 1;
    }
    assert!(!(len == 1 && out[0].is_zero()), "sub_magnitude produced zero result");
    len
}

/// Write a * b into `out`, which holds as many limbs as both together, neither
/// being zero; the product's length.
fn mul_magnitude_into<L: Limb>(out: &mut [L], a_limbs: &[L], b_limbs: &[L]) -> usize {
    out.fill(L::default());
    for i in 0..a_limbs.len() {
        let mut carry = L::wide_from(0);
        for j in 0..b_limbs.len() {
            let product = a_limbs[i].wide() * b_limbs[j].wide() + out[i + j].wide() + carry;
            out[i + j] = L::low(product);
            carry = product >> L::BITS;
        }
        out[i + b_limbs.len()] = L::low(carry);
    }
    let mut len = out.len();
    while len > 1 && out[len - 1].is_zero() {
        len -= 1;
    }
    len
}

/// Add `b` into the magnitude of `a_len` limbs at the start of `buf`, which
/// has room for the sum; the sum's length.
fn add_assign_magnitude<L: Limb>(buf: &mut [L], a_len: usize, b_limbs: &[L]) -> usize {
    let max_len = a_len.max(b_limbs.len());
    let mut carry = L::wide_from(0);
    for i in 0..max_len {
        let a_limb = if i < a_len { buf[i] } else { L::default() };
        let sum = a_limb.wide() + limb_at(b_limbs, i).wide() + carry;
        buf[i] = L::low(sum);
        carry = sum >> L::BITS;
    }
    let mut len = max_len;
    if carry > L::wide_from(0) {
        buf[len] = L::low(carry);
        len += 1;
    }
    len
}

/// Subtract the smaller of two magnitudes from the larger, which
/// `a_is_larger` names: `a` is the `a_len` limbs at the start of `buf`, and
/// the difference goes there too, which has room for it. The difference's
/// length, at least one.
fn sub_assign_magnitude<L: Limb>(buf: &mut [L], a_len: usize, b_limbs: &[L], a_is_larger: bool) -> usize {
    let mut borrow = L::signed_from(0);
    let mut len = if a_is_larger {
        for i in 0..a_len {
            (buf[i], borrow) = sub_limbs(buf[i], limb_at(b_limbs, i), borrow);
        }
        a_len
    } else {
        for (i, &b_limb) in b_limbs.iter().enumerate() {
            let a_limb = if i < a_len { buf[i] } else { L::default() };
            (buf[i], borrow) = sub_limbs(b_limb, a_limb, borrow);
        }
        b_limbs.len()
    };
    while buf[len - 1].is_zero() {
        len -= 1;
    }
    len
}

/// How many limbs a quotient of magnitudes can take, the divisor not zero, or
/// `None` where the dividend is the smaller and the quotient zero.
fn quotient_capacity<L: Limb>(dividend_limbs: &[L], divisor_limbs: &[L]) -> Option<usize> {
    let (m, n) = (dividend_limbs.len(), divisor_limbs.len());
    if m < n || (m == n && compare_magnitude(dividend_limbs, divisor_limbs) < 0) {
        None
    } else {
        Some(m - n + 1)
    }
}

/// Shift `limbs` left by `shift` bits, less than a limb, into `out`, which
/// holds as many; the bits shifted out of the top.
fn shift_left_into<L: Limb>(out: &mut [L], limbs: &[L], shift: u32) -> L {
    if shift == 0 {
        out.copy_from_slice(limbs);
        return L::default();
    }
    let mut carry = L::wide_from(0);
    for i in 0..limbs.len() {
        let shifted = (limbs[i].wide() << shift) | carry;
        out[i] = L::low(shifted);
        carry = shifted >> L::BITS;
    }
    L::low(carry)
}

/// How many limbs of working space a division needs: none by a single limb,
/// and otherwise the dividend and the divisor normalized, the dividend with a
/// limb more.
fn division_scratch_len(dividend_len: usize, divisor_len: usize) -> usize {
    if divisor_len == 1 { 0 } else { dividend_len + 1 + divisor_len }
}

/// Write dividend / divisor into `out`, which holds `quotient_capacity`
/// limbs, using `scratch`, which holds `division_scratch_len`; the
/// quotient's length, at least one.
///
/// The working space is the caller's so that the function allocates
/// nothing: under Kani an allocation of a symbolic length ran the division
/// proof out of memory.
fn div_magnitude_into<L: Limb>(out: &mut [L], scratch: &mut [L], dividend_limbs: &[L], divisor_limbs: &[L]) -> usize {
    let m = dividend_limbs.len();
    let n = divisor_limbs.len();
    let zero = L::wide_from(0);
    let base = L::wide_from(1) << L::BITS;
    let mask = base - L::wide_from(1);

    if n == 1 {
        let divisor = divisor_limbs[0].wide();
        assert!(divisor != zero, "div_magnitude called with zero divisor");

        // From the top limb down.
        let mut remainder = zero;
        for i in (0..m).rev() {
            let current = (remainder << L::BITS) | dividend_limbs[i].wide();
            out[i] = L::low(current / divisor);
            remainder = current % divisor;
        }

        // Drop leading zeros.
        let mut q_len = m;
        while q_len > 1 && out[q_len - 1].is_zero() {
            q_len -= 1;
        }

        // Zero quotient is handled by the dividend < divisor check.
        assert!(!(q_len == 1 && out[0].is_zero()), "single-limb division produced zero quotient");

        q_len
    } else {
        // Multi-limb division using Knuth's Algorithm D.
        // Normalize: scale so divisor's MSB has high bit set.
        let shift = divisor_limbs[n - 1].leading_zeros();
        let (norm_dividend, norm_divisor) = scratch[..m + 1 + n].split_at_mut(m + 1);
        shift_left_into(norm_divisor, divisor_limbs, shift);
        norm_dividend[m] = shift_left_into(&mut norm_dividend[..m], dividend_limbs, shift);

        // The quotient goes to `out`; the normalized operands above are only
        // working space.
        let quotient = out;
        quotient.fill(L::default());
        let top = norm_divisor[n - 1].wide();
        let second = norm_divisor[n - 2].wide();

        // Main division loop.
        for j in (0..=m - n).rev() {
            // Estimate quotient digit.
            let dividend_high = (norm_dividend[j + n].wide() << L::BITS) | norm_dividend[j + n - 1].wide();
            let mut q_hat = dividend_high / top;
            let mut r_hat = dividend_high % top;

            // Refine estimate.
            while q_hat >= base
                || q_hat * second > ((r_hat << L::BITS) | norm_dividend[j + n - 2].wide())
            {
                #[cfg(kani)]
                kani::cover!(true, "algorithm D refines its estimate");
                q_hat = q_hat - L::wide_from(1);
                r_hat = r_hat + top;
                if r_hat >= base {
                    break;
                }
            }

            // Multiply and subtract.
            //
            // Each partial product is a full two limbs, so only its low half
            // belongs at this position and the high half is carried into the
            // next one. Subtracting the whole product from a single limb
            // would need a range no double-width integer has.
            //
            // The carry holds that high half plus whatever the subtraction
            // borrowed, which the arithmetic shift reads off the difference's
            // sign. Both stay within a few limbs' range of zero.
            let mut carry = L::signed_from(0);
            for i in 0..n {
                let product = q_hat * norm_divisor[i].wide();
                let difference = norm_dividend[j + i].signed() - carry - L::wide_as_signed(product & mask);
                norm_dividend[j + i] = L::low_signed(difference);
                carry = L::wide_as_signed(product >> L::BITS) - (difference >> L::BITS);
            }
            let difference = norm_dividend[j + n].signed() - carry;
            norm_dividend[j + n] = L::low_signed(difference);

            // Store quotient digit.
            quotient[j] = L::low(q_hat);

            // Add back if we subtracted too much.
            if difference < L::signed_from(0) {
                // Rare at a `u32` limb, about two in the limb's range, and
                // the case random tests reach least; the proof reports
                // whether it reached it.
                #[cfg(kani)]
                kani::cover!(true, "algorithm D adds back");
                quotient[j] = L::low(q_hat - L::wide_from(1));
                let mut carry = zero;
                for i in 0..n {
                    let sum = norm_dividend[j + i].wide() + norm_divisor[i].wide() + carry;
                    norm_dividend[j + i] = L::low(sum);
                    carry = sum >> L::BITS;
                }
                norm_dividend[j + n] = L::low(norm_dividend[j + n].wide() + carry);
            }
        }

        // Drop leading zeros.
        let mut q_len = quotient.len();
        while q_len > 1 && quotient[q_len - 1].is_zero() {
            q_len -= 1;
        }

        // Zero quotient is handled by the dividend < divisor check.
        assert!(!(q_len == 1 && quotient[0].is_zero()), "multi-limb division produced zero quotient");

        q_len
    }
}

// ============================================================================
// Magnitudes in the runtime's memory
// ============================================================================

/// A magnitude written into the runtime's memory: `capacity` limbs allocated
/// and filled by `write`, which says how many it used. Returns the limbs, how
/// many there are, and how many were allocated, which the `Int` keeps so as
/// to free them.
///
/// Written straight into the runtime's memory, where it was built in a `Vec`
/// first and copied, which allocated twice.
unsafe fn magnitude_in_runtime(
    rt: &mut RtLocal,
    capacity: usize,
    write: impl FnOnce(&mut [u32]) -> usize,
) -> RtResult<(*const u32, usize, usize)> {
    let ptr = unsafe { rt.try_alloc(4, 4, (capacity as u32).into())? as *mut u32 };
    let len = write(unsafe { std::slice::from_raw_parts_mut(ptr, capacity) });
    Ok((ptr as *const u32, len, capacity))
}

/// Add magnitudes: result = a + b (ignoring signs).
unsafe fn add_magnitude(
    rt: &mut RtLocal,
    a_limbs: &[u32],
    b_limbs: &[u32],
) -> RtResult<(*const u32, usize, usize)> {
    let capacity = sum_capacity(a_limbs.len(), b_limbs.len());
    unsafe { magnitude_in_runtime(rt, capacity, |out| add_magnitude_into(out, a_limbs, b_limbs)) }
}

/// Subtract magnitudes: result = a - b (assumes a > b, ignoring signs).
unsafe fn sub_magnitude(
    rt: &mut RtLocal,
    a_limbs: &[u32],
    b_limbs: &[u32],
) -> RtResult<(*const u32, usize, usize)> {
    unsafe { magnitude_in_runtime(rt, a_limbs.len(), |out| sub_magnitude_into(out, a_limbs, b_limbs)) }
}

/// Divide magnitudes: result = a / b, the divisor not zero. A zero quotient
/// is no limbs, allocated nowhere.
unsafe fn div_magnitude(
    rt: &mut RtLocal,
    dividend_limbs: &[u32],
    divisor_limbs: &[u32],
) -> RtResult<(*const u32, usize, usize)> {
    match quotient_capacity(dividend_limbs, divisor_limbs) {
        None => Ok((std::ptr::null(), 0, 0)),
        Some(capacity) => unsafe {
            let mut scratch = vec![0; division_scratch_len(dividend_limbs.len(), divisor_limbs.len())];
            magnitude_in_runtime(rt, capacity, |out| div_magnitude_into(out, &mut scratch, dividend_limbs, divisor_limbs))
        },
    }
}

/// Add two bigints: a + b.
pub(crate) unsafe fn int_add_impl(
    rt: &mut RtLocal,
    a_in: *const u8,
    b_in: *const u8,
    result_out: *mut u8,
) -> RtResult {
    unsafe {
        let a = &*(a_in as *const rtdt::Int);
        let b = &*(b_in as *const rtdt::Int);
        let result = &mut *(result_out as *mut rtdt::Int);

        let a_size = a.size_and_sign;
        let b_size = b.size_and_sign;
        let a_abs_size = a_size.abs() as usize;
        let b_abs_size = b_size.abs() as usize;
        let a_is_neg = a_size < 0;
        let b_is_neg = b_size < 0;

        // A carry can take the sum a limb past the larger operand.
        if a_abs_size.max(b_abs_size) >= MAX_LIMBS {
            return too_large(rt, result);
        }

        // Handle zero cases.
        if a_abs_size == 0 {
            // a is zero, return b.
            if b_abs_size == 0 {
                result.data = std::ptr::null();
                result.size_and_sign = 0;
                result.capacity = rtdt::Index::ZERO;
            } else {
                let b_limbs = std::slice::from_raw_parts(b.data, b_abs_size);
                let (ptr, len, capacity) = add_magnitude(rt, b_limbs, &[])?;
                result.data = ptr;
                result.size_and_sign = rtdt::Int::signed_size(len, b_is_neg);
                result.capacity = rtdt::Index(capacity as rtdt::IndexRepr);
            }
            return Ok(());
        }
        if b_abs_size == 0 {
            // b is zero, return a.
            let a_limbs = std::slice::from_raw_parts(a.data, a_abs_size);
            let (ptr, len, capacity) = add_magnitude(rt, a_limbs, &[])?;
            result.data = ptr;
            result.size_and_sign = rtdt::Int::signed_size(len, a_is_neg);
            result.capacity = rtdt::Index(capacity as rtdt::IndexRepr);
            return Ok(());
        }

        let a_limbs = std::slice::from_raw_parts(a.data, a_abs_size);
        let b_limbs = std::slice::from_raw_parts(b.data, b_abs_size);

        if a_is_neg == b_is_neg {
            // Same sign: add magnitudes.
            let (ptr, len, capacity) = add_magnitude(rt, a_limbs, b_limbs)?;
            result.data = ptr;
            result.size_and_sign = rtdt::Int::signed_size(len, a_is_neg);
            result.capacity = rtdt::Index(capacity as rtdt::IndexRepr);
        } else {
            // Different signs: subtract magnitudes.
            let cmp = compare_magnitude(a_limbs, b_limbs);
            if cmp == 0 {
                // a + (-a) = 0
                result.data = std::ptr::null();
                result.size_and_sign = 0;
                result.capacity = rtdt::Index::ZERO;
            } else if cmp > 0 {
                // |a| > |b|: result has sign of a.
                let (ptr, len, capacity) = sub_magnitude(rt, a_limbs, b_limbs)?;
                result.data = ptr;
                result.size_and_sign = rtdt::Int::signed_size(len, a_is_neg);
                result.capacity = rtdt::Index(capacity as rtdt::IndexRepr);
            } else {
                // |a| < |b|: result has sign of b.
                let (ptr, len, capacity) = sub_magnitude(rt, b_limbs, a_limbs)?;
                result.data = ptr;
                result.size_and_sign = rtdt::Int::signed_size(len, b_is_neg);
                result.capacity = rtdt::Index(capacity as rtdt::IndexRepr);
            }
        }

        Ok(())
    }
}

/// Subtract two bigints: a - b.
pub(crate) unsafe fn int_sub_impl(
    rt: &mut RtLocal,
    a_in: *const u8,
    b_in: *const u8,
    result_out: *mut u8,
) -> RtResult {
    unsafe {
        let b = &*(b_in as *const rtdt::Int);
        let b_size = b.size_and_sign;
        let b_abs_size = b_size.abs() as usize;

        // Handle b = 0 case: a - 0 = a.
        if b_abs_size == 0 {
            return int_add_impl(rt, a_in, b_in, result_out);
        }

        // -b, as a view of b's own limbs with the sign flipped. Addition only
        // reads it, and it is never destroyed, so the limbs need no copy.
        let neg_b = rtdt::Int {
            data: b.data,
            size_and_sign: -b_size,
            capacity: b.capacity,
        };

        // Compute a + (-b).
        int_add_impl(rt, a_in, &neg_b as *const rtdt::Int as *const u8, result_out)
    }
}

/// Multiply two bigints: a * b.
pub(crate) unsafe fn int_mul_impl(
    rt: &mut RtLocal,
    a_in: *const u8,
    b_in: *const u8,
    result_out: *mut u8,
) -> RtResult {
    unsafe {
        let a = &*(a_in as *const rtdt::Int);
        let b = &*(b_in as *const rtdt::Int);
        let result = &mut *(result_out as *mut rtdt::Int);

        let a_size = a.size_and_sign;
        let b_size = b.size_and_sign;
        let a_abs_size = a_size.abs() as usize;
        let b_abs_size = b_size.abs() as usize;
        let a_is_neg = a_size < 0;
        let b_is_neg = b_size < 0;

        if a_abs_size + b_abs_size > MAX_LIMBS {
            return too_large(rt, result);
        }

        // Handle zero cases.
        if a_abs_size == 0 || b_abs_size == 0 {
            result.data = std::ptr::null();
            result.size_and_sign = 0;
            result.capacity = rtdt::Index::ZERO;
            return Ok(());
        }

        let a_limbs = std::slice::from_raw_parts(a.data, a_abs_size);
        let b_limbs = std::slice::from_raw_parts(b.data, b_abs_size);

        // Grade-school multiplication: the product has up to a_len + b_len
        // limbs.
        let (result_ptr, result_len, capacity) =
            magnitude_in_runtime(rt, a_abs_size + b_abs_size, |out| mul_magnitude_into(out, a_limbs, b_limbs))?;

        // Result sign: negative if exactly one operand is negative.
        let result_is_neg = a_is_neg != b_is_neg;

        result.data = result_ptr;
        result.size_and_sign = rtdt::Int::signed_size(result_len as usize, result_is_neg);
        result.capacity = rtdt::Index(capacity as rtdt::IndexRepr);

        Ok(())
    }
}

// ============================================================================
// Updates in place
// ============================================================================

/// Add `b` into `a`: a = a + b, in `a`'s own buffer where it has room.
///
/// What `set a += b` runs. A sum takes a limb more than the longer operand, for
/// the carry, and addition leaves that limb spare when it doesn't use it, so a
/// running total mostly fits where it is: no allocation, nothing freed.
///
/// `a` and `b` do not overlap, and so neither do their buffers: `set a += a`
/// is lowered to an addition and a store.
pub(crate) unsafe fn int_add_assign_impl(rt: &mut RtLocal, a_mut: *mut u8, b_in: *const u8) -> RtResult {
    unsafe {
        let b = &*(b_in as *const rtdt::Int);
        add_assign_signed(rt, &mut *(a_mut as *mut rtdt::Int), int_limbs(b), b.size_and_sign < 0)
    }
}

/// Subtract `b` from `a`: a = a - b, in `a`'s own buffer where it has room.
pub(crate) unsafe fn int_sub_assign_impl(rt: &mut RtLocal, a_mut: *mut u8, b_in: *const u8) -> RtResult {
    unsafe {
        let b = &*(b_in as *const rtdt::Int);
        add_assign_signed(rt, &mut *(a_mut as *mut rtdt::Int), int_limbs(b), b.size_and_sign > 0)
    }
}

/// The limbs of `int`'s magnitude.
///
/// # Safety
///
/// `int` must be initialized.
unsafe fn int_limbs(int: &rtdt::Int) -> &[u32] {
    let len = int.size_and_sign.unsigned_abs() as usize;
    if len == 0 { &[] } else { unsafe { std::slice::from_raw_parts(int.data, len) } }
}

/// Add `b_limbs`, a magnitude negated if `b_neg`, into `a`, whose buffer they
/// are not in.
///
/// `a`'s limbs go through a raw pointer, since past its size its buffer is
/// spare capacity that may never have been written.
unsafe fn add_assign_signed(rt: &mut RtLocal, a: &mut rtdt::Int, b_limbs: &[u32], b_neg: bool) -> RtResult {
    let a_len = a.size_and_sign.unsigned_abs() as usize;
    let b_len = b_limbs.len();
    if b_len == 0 {
        return Ok(());
    }
    // A zero holds no buffer to work in.
    if a_len == 0 {
        return unsafe { add_assign_elsewhere(rt, a, b_limbs, b_neg) };
    }
    let a_neg = a.size_and_sign < 0;
    let capacity = a.capacity.as_usize();
    // `a`'s buffer as far as it was allocated. Past `a`'s size it is spare
    // capacity that may never have been written, which nothing below reads.
    let buf = unsafe { std::slice::from_raw_parts_mut(a.data as *mut u32, capacity) };

    if a_neg == b_neg {
        // The magnitudes add, keeping the sign.
        let max_len = a_len.max(b_len);
        if max_len >= MAX_LIMBS {
            return Err(rt.out_of_memory());
        }
        if max_len + 1 > capacity {
            return unsafe { add_assign_elsewhere(rt, a, b_limbs, b_neg) };
        }
        let len = add_assign_magnitude(buf, a_len, b_limbs);
        a.size_and_sign = rtdt::Int::signed_size(len, a_neg);
        return Ok(());
    }

    // The magnitudes subtract, the smaller from the larger, whose sign the
    // result takes. Equal ones cancel.
    let order = compare_magnitude(&buf[..a_len], b_limbs);
    if order == 0 {
        unsafe { set_zero(rt, a) };
        return Ok(());
    }
    if order < 0 && b_len > capacity {
        return unsafe { add_assign_elsewhere(rt, a, b_limbs, b_neg) };
    }
    let len = sub_assign_magnitude(buf, a_len, b_limbs, order > 0);
    let negative = if order > 0 { a_neg } else { b_neg };
    a.size_and_sign = rtdt::Int::signed_size(len, negative);
    Ok(())
}

/// Add into `a` through a new buffer, for a sum that doesn't fit `a`'s.
unsafe fn add_assign_elsewhere(rt: &mut RtLocal, a: &mut rtdt::Int, b_limbs: &[u32], b_neg: bool) -> RtResult {
    let b = rtdt::Int {
        data: b_limbs.as_ptr(),
        size_and_sign: rtdt::Int::signed_size(b_limbs.len(), b_neg),
        capacity: rtdt::Index::ZERO,
    };
    unsafe {
        let mut sum = std::mem::MaybeUninit::<rtdt::Int>::uninit();
        int_add_impl(
            rt,
            a as *const rtdt::Int as *const u8,
            &b as *const rtdt::Int as *const u8,
            sum.as_mut_ptr() as *mut u8,
        )?;
        replace(rt, a, sum.assume_init());
    }
    Ok(())
}

/// Multiply `a` by `b`: a = a * b.
///
/// A product is built apart from its operands, which it reads to the end, so
/// this replaces `a`'s buffer rather than reusing it.
pub(crate) unsafe fn int_mul_assign_impl(rt: &mut RtLocal, a_mut: *mut u8, b_in: *const u8) -> RtResult {
    unsafe {
        let mut product = std::mem::MaybeUninit::<rtdt::Int>::uninit();
        int_mul_impl(rt, a_mut, b_in, product.as_mut_ptr() as *mut u8)?;
        replace(rt, &mut *(a_mut as *mut rtdt::Int), product.assume_init());
    }
    Ok(())
}

/// Divide `a` by `b`: a = a / b, leaving `a` as it was if `b` is zero.
///
/// Writes to `overflow_out` whether `b` was zero.
pub(crate) unsafe fn int_div_assign_checked_impl(
    rt: &mut RtLocal,
    a_mut: *mut u8,
    b_in: *const u8,
    overflow_out: *mut bool,
) -> RtResult {
    unsafe {
        let mut quotient = std::mem::MaybeUninit::<rtdt::Int>::uninit();
        int_div_checked_impl(rt, a_mut, b_in, quotient.as_mut_ptr() as *mut u8, overflow_out)?;
        // A zero divisor's quotient is a zero, holding nothing to free.
        if !*overflow_out {
            replace(rt, &mut *(a_mut as *mut rtdt::Int), quotient.assume_init());
        }
    }
    Ok(())
}

/// Free `a`'s buffer and give it `value` instead.
unsafe fn replace(rt: &mut RtLocal, a: &mut rtdt::Int, value: rtdt::Int) {
    if !a.data.is_null() && a.capacity > rtdt::Index::ZERO {
        unsafe { rt.alloc.free(4, 4, a.capacity.0, a.data as *mut u8) };
    }
    *a = value;
}

/// Make `a` zero, as every other operation writes it: holding no buffer.
unsafe fn set_zero(rt: &mut RtLocal, a: &mut rtdt::Int) {
    let zero = rtdt::Int {
        data: std::ptr::null(),
        size_and_sign: 0,
        capacity: rtdt::Index::ZERO,
    };
    unsafe { replace(rt, a, zero) };
}

/// Negate a bigint: -a.
pub(crate) unsafe fn int_neg_impl(
    rt: &mut RtLocal,
    a_in: *const u8,
    result_out: *mut u8,
) -> RtResult {
    unsafe {
        let a = &*(a_in as *const rtdt::Int);
        let result = &mut *(result_out as *mut rtdt::Int);

        let size_and_sign = a.size_and_sign;
        let abs_size = size_and_sign.abs() as usize;

        // Handle zero.
        if abs_size == 0 {
            result.data = std::ptr::null();
            result.size_and_sign = 0;
            result.capacity = rtdt::Index::ZERO;
            return Ok(());
        }

        // Allocate limbs for result.
        let limbs_ptr = rt.try_alloc(4, 4, (abs_size as u32).into())? as *mut u32;

        // Copy limbs.
        let src_limbs = std::slice::from_raw_parts(a.data, abs_size);
        let dst_limbs = std::slice::from_raw_parts_mut(limbs_ptr, abs_size);
        dst_limbs.copy_from_slice(src_limbs);

        // Negate the sign.
        result.data = limbs_ptr as *const u32;
        result.size_and_sign = -size_and_sign;
        result.capacity = rtdt::Index(abs_size as rtdt::IndexRepr);
    }
    Ok(())
}

/// Division of bigints: a / b.
///
/// Writes to `overflow_out` whether `b` was zero.
pub(crate) unsafe fn int_div_checked_impl(
    rt: &mut RtLocal,
    a_in: *const u8,
    b_in: *const u8,
    result_out: *mut u8,
    overflow_out: *mut bool,
) -> RtResult {
    unsafe {
        let a = &*(a_in as *const rtdt::Int);
        let b = &*(b_in as *const rtdt::Int);
        let result = &mut *(result_out as *mut rtdt::Int);

        let a_size = a.size_and_sign;
        let b_size = b.size_and_sign;
        let a_abs_size = a_size.abs() as usize;
        let b_abs_size = b_size.abs() as usize;
        let a_is_neg = a_size < 0;
        let b_is_neg = b_size < 0;

        // Check for division by zero. The result is still written, as zero, so
        // that a caller that goes on to drop it has a well formed Int to drop.
        *overflow_out = b_abs_size == 0;
        if b_abs_size == 0 {
            result.data = std::ptr::null();
            result.size_and_sign = 0;
            result.capacity = rtdt::Index::ZERO;
            return Ok(());
        }

        let b_limbs = std::slice::from_raw_parts(b.data, b_abs_size);

        // Malformed Int: size_and_sign != 0 but all limbs are zero.
        assert!(
            !b_limbs.iter().all(|&limb| limb == 0),
            "malformed Int: non-zero size but all limbs are zero"
        );

        // Handle dividend = 0 case.
        if a_abs_size == 0 {
            result.data = std::ptr::null();
            result.size_and_sign = 0;
            result.capacity = rtdt::Index::ZERO;
            return Ok(());
        }

        let a_limbs = std::slice::from_raw_parts(a.data, a_abs_size);

        let (q_ptr, q_len, q_capacity) = div_magnitude(rt, a_limbs, b_limbs)?;

        // Handle zero quotient.
        if q_len == 0 {
            result.data = std::ptr::null();
            result.size_and_sign = 0;
            result.capacity = rtdt::Index::ZERO;
            return Ok(());
        }

        // Result sign: negative if exactly one operand is negative.
        let result_is_neg = a_is_neg != b_is_neg;

        result.data = q_ptr;
        result.size_and_sign = rtdt::Int::signed_size(q_len as usize, result_is_neg);
        result.capacity = rtdt::Index(q_capacity as rtdt::IndexRepr);
    }
    Ok(())
}

/// Compare two bigints.
///
/// Returns -1 if a < b, 0 if a == b, 1 if a > b.
pub(crate) unsafe fn int_cmp_impl(
    a_in: *const u8,
    b_in: *const u8,
) -> i32 {
    unsafe {
        let a = &*(a_in as *const rtdt::Int);
        let b = &*(b_in as *const rtdt::Int);

        let a_size = a.size_and_sign;
        let b_size = b.size_and_sign;

        // Handle zero cases.
        if a_size == 0 && b_size == 0 {
            return 0;
        }
        if a_size == 0 {
            // a is zero, b is non-zero.
            return if b_size > 0 { -1 } else { 1 };
        }
        if b_size == 0 {
            // b is zero, a is non-zero.
            return if a_size > 0 { 1 } else { -1 };
        }

        // Both non-zero. Compare signs first.
        let a_is_neg = a_size < 0;
        let b_is_neg = b_size < 0;

        if a_is_neg && !b_is_neg {
            return -1; // negative < positive
        }
        if !a_is_neg && b_is_neg {
            return 1; // positive > negative
        }

        // Same sign. Compare magnitudes.
        let a_abs_size = a_size.abs() as usize;
        let b_abs_size = b_size.abs() as usize;

        let a_limbs = std::slice::from_raw_parts(a.data, a_abs_size);
        let b_limbs = std::slice::from_raw_parts(b.data, b_abs_size);

        let mag_cmp = compare_magnitude(a_limbs, b_limbs);

        // For negative numbers, larger magnitude means smaller value.
        if a_is_neg {
            -mag_cmp
        } else {
            mag_cmp
        }
    }
}

/// Call `f` with `src_in` as an `int`: as it is if it is one, and if it is a
/// fixed-width integer as the `int` it widens to, in limbs on the stack.
///
/// What `int_from_fixed_impl` would make and the caller drop, without
/// allocating: `set total += i@` in a loop widened `i` to a new `int` every
/// iteration, which was most of `benchvs/sum`'s 30M allocations.
pub(crate) unsafe fn with_int_operand<R>(src_in: *const u8, src_tydesc: &rtdt::TyDesc, f: impl FnOnce(*const u8) -> R) -> R {
    unsafe {
        if src_tydesc.type_tag == rtdt::TyTag::Int {
            return f(src_in);
        }
        let (magnitude, is_negative) = fixed_magnitude(src_in, src_tydesc);
        let limbs = [magnitude as u32, (magnitude >> 32) as u32];
        let len = if magnitude == 0 { 0 } else if magnitude <= u32::MAX as u64 { 1 } else { 2 };
        let int = rtdt::Int {
            data: if len == 0 { std::ptr::null() } else { limbs.as_ptr() },
            size_and_sign: if is_negative { -len } else { len },
            capacity: rtdt::Index(len as rtdt::IndexRepr),
        };
        f(&int as *const rtdt::Int as *const u8)
    }
}

/// A fixed-width integer's magnitude, and whether it is negative.
unsafe fn fixed_magnitude(src_in: *const u8, src_tydesc: &rtdt::TyDesc) -> (u64, bool) {
    unsafe {
        match src_tydesc.type_tag {
            rtdt::TyTag::U8 => (*(src_in as *const u8) as u64, false),
            rtdt::TyTag::U16 => (*(src_in as *const u16) as u64, false),
            rtdt::TyTag::U32 => (*(src_in as *const u32) as u64, false),
            rtdt::TyTag::U64 => (*(src_in as *const u64), false),
            rtdt::TyTag::I8 => {
                let v = *(src_in as *const i8);
                (v.unsigned_abs() as u64, v < 0)
            }
            rtdt::TyTag::I16 => {
                let v = *(src_in as *const i16);
                (v.unsigned_abs() as u64, v < 0)
            }
            rtdt::TyTag::I32 => {
                let v = *(src_in as *const i32);
                (v.unsigned_abs() as u64, v < 0)
            }
            rtdt::TyTag::I64 => {
                let v = *(src_in as *const i64);
                (v.unsigned_abs(), v < 0)
            }
            // Index and offset widen to int at whatever width they are
            // configured to; both reprs cast losslessly to 64 bits.
            rtdt::TyTag::Index => (*(src_in as *const rtdt::IndexRepr) as u64, false),
            rtdt::TyTag::Offset => {
                let v = *(src_in as *const rtdt::OffsetRepr) as i64;
                (v.unsigned_abs(), v < 0)
            }
            other => panic!("widening {other:?}, which is not a fixed-width integer, to an int"),
        }
    }
}

/// Widen a fixed-width integer to Int.
pub(crate) unsafe fn int_from_fixed_impl(
    rt: &mut RtLocal,
    src_in: *const u8,
    src_tydesc: &rtdt::TyDesc,
    result_out: *mut u8,
) -> RtResult {
    unsafe {
        let result = &mut *(result_out as *mut rtdt::Int);
        let (magnitude, is_negative) = fixed_magnitude(src_in, src_tydesc);

        // Initialize the Int struct.
        if magnitude == 0 {
            result.data = std::ptr::null();
            result.size_and_sign = 0;
            result.capacity = rtdt::Index::ZERO;
        } else if magnitude <= u32::MAX as u64 {
            // Single limb.
            let limb_ptr = rt.try_alloc(4, 4, 1)? as *mut u32;
            *limb_ptr = magnitude as u32;
            result.data = limb_ptr as *const u32;
            result.size_and_sign = if is_negative { -1 } else { 1 };
            result.capacity = rtdt::Index(1);
        } else {
            // Two limbs.
            let limb_ptr = rt.try_alloc(4, 4, 2)? as *mut u32;
            *limb_ptr = magnitude as u32;
            *limb_ptr.add(1) = (magnitude >> 32) as u32;
            result.data = limb_ptr as *const u32;
            result.size_and_sign = if is_negative { -2 } else { 2 };
            result.capacity = rtdt::Index(2);
        }
    }
    Ok(())
}

/// Construct an Int from a limbs array.
///
/// Takes a pointer to u32 limbs (little-endian, least significant first),
/// the count of limbs, and a sign flag. Allocates new limb memory and
/// initializes the Int struct at the destination.
pub(crate) unsafe fn int_from_limbs_impl(
    rt: &mut RtLocal,
    limbs_ptr: *const u32,
    limb_count: u32,
    negative: bool,
    result_out: *mut u8,
) -> RtResult {
    unsafe {
        let result = &mut *(result_out as *mut rtdt::Int);

        if limb_count as usize > MAX_LIMBS {
            return too_large(rt, result);
        }

        if limb_count == 0 {
            // Zero value.
            result.data = std::ptr::null();
            result.size_and_sign = 0;
            result.capacity = rtdt::Index::ZERO;
        } else {
            // Allocate and copy limbs.
            let count = limb_count as rtdt::IndexRepr;
            let new_limbs = rt.try_alloc(4, 4, count)? as *mut u32;
            std::ptr::copy_nonoverlapping(limbs_ptr, new_limbs, limb_count as usize);

            result.data = new_limbs as *const u32;
            result.size_and_sign = rtdt::Int::signed_size(limb_count as usize, negative);
            result.capacity = rtdt::Index(count);
        }

        Ok(())
    }
}


#[cfg(kani)]
mod kani_proofs {
    //! Bounded proofs of the magnitude arithmetic; see botdocs/kani.md.
    //!
    //! At the runtime's `u32` limb, operands have up to three limbs, so that
    //! any two and any sum or difference of them fit a `u128`. Products and
    //! quotients are proved to have the right value at a four-bit limb,
    //! `Nibble`, at the end, where the solver finishes.

    use super::*;

    const LIMBS: usize = 3;

    /// A length for a magnitude held in `limbs`: up to `max`, and such that
    /// the magnitude has no leading zero limb.
    fn any_len(limbs: &[u32], max: usize) -> usize {
        let len: usize = kani::any();
        kani::assume(len <= max && (len == 0 || limbs[len - 1] != 0));
        len
    }

    fn value(limbs: &[u32]) -> u128 {
        let mut v = 0u128;
        for &limb in limbs.iter().rev() {
            v = (v << 32) | limb as u128;
        }
        v
    }

    fn normalized(limbs: &[u32]) -> bool {
        limbs.is_empty() || limbs[limbs.len() - 1] != 0
    }

    #[kani::proof]
    #[kani::unwind(4)]
    fn compare_magnitude_orders_values() {
        let a_limbs: [u32; LIMBS] = kani::any();
        let b_limbs: [u32; LIMBS] = kani::any();
        let a = &a_limbs[..any_len(&a_limbs, LIMBS)];
        let b = &b_limbs[..any_len(&b_limbs, LIMBS)];
        let order = compare_magnitude(a, b);
        assert!(order == value(a).cmp(&value(b)) as i32);
    }

    #[kani::proof]
    #[kani::unwind(5)]
    fn add_magnitude_into_adds() {
        let a_limbs: [u32; LIMBS] = kani::any();
        let b_limbs: [u32; LIMBS] = kani::any();
        let a = &a_limbs[..any_len(&a_limbs, LIMBS)];
        let b = &b_limbs[..any_len(&b_limbs, LIMBS)];
        let mut out = [0u32; LIMBS + 1];
        let capacity = sum_capacity(a.len(), b.len());
        let len = add_magnitude_into(&mut out[..capacity], a, b);
        assert!(len <= capacity);
        assert!(value(&out[..len]) == value(a) + value(b));
        assert!(normalized(&out[..len]));
    }

    #[kani::proof]
    #[kani::unwind(4)]
    fn sub_magnitude_into_subtracts() {
        let a_limbs: [u32; LIMBS] = kani::any();
        let b_limbs: [u32; LIMBS] = kani::any();
        let a = &a_limbs[..any_len(&a_limbs, LIMBS)];
        let b = &b_limbs[..any_len(&b_limbs, LIMBS)];
        kani::assume(compare_magnitude(a, b) > 0);
        let mut out = [0u32; LIMBS];
        let len = sub_magnitude_into(&mut out[..a.len()], a, b);
        assert!(1 <= len && len <= a.len());
        assert!(value(&out[..len]) == value(a) - value(b));
        assert!(normalized(&out[..len]));
    }

    /// A one-limb product is right. A wider one is proved at four-bit limbs
    /// below: at `u32` the check is a multiplier equivalence, which ran for
    /// hours at two limbs by two without finishing.
    #[kani::proof]
    #[kani::unwind(3)]
    fn mul_magnitude_into_multiplies_limbs() {
        let a: u32 = kani::any();
        let b: u32 = kani::any();
        kani::assume(a != 0 && b != 0);
        let mut out = [0u32; 2];
        let len = mul_magnitude_into(&mut out, &[a], &[b]);
        assert!(1 <= len && len <= 2);
        assert!(value(&out[..len]) == a as u128 * b as u128);
        assert!(normalized(&out[..len]));
    }

    /// A wider product stays in bounds and panics nowhere at `u32`; its
    /// value is proved at four-bit limbs below.
    #[kani::proof]
    #[kani::unwind(5)]
    fn mul_magnitude_into_stays_in_bounds() {
        let a_limbs: [u32; 2] = kani::any();
        let b_limbs: [u32; 2] = kani::any();
        let a = &a_limbs[..any_len(&a_limbs, 2)];
        let b = &b_limbs[..any_len(&b_limbs, 2)];
        kani::assume(!a.is_empty() && !b.is_empty());
        let mut out = [0u32; 4];
        let len = mul_magnitude_into(&mut out[..a.len() + b.len()], a, b);
        assert!(1 <= len && len <= a.len() + b.len());
    }

    /// Division by a limb of a wider dividend stays in bounds, panics
    /// nowhere, and gives a quotient with no leading zero.
    #[kani::proof]
    #[kani::unwind(4)]
    fn div_magnitude_into_by_a_limb_stays_in_bounds() {
        let a_limbs: [u32; LIMBS] = kani::any();
        let d: u32 = kani::any();
        let a = &a_limbs[..any_len(&a_limbs, LIMBS)];
        kani::assume(!a.is_empty() && d != 0);
        if let Some(capacity) = quotient_capacity(a, &[d]) {
            let mut out = [0u32; LIMBS];
            let len = div_magnitude_into(&mut out[..capacity], &mut [], a, &[d]);
            assert!(1 <= len && len <= capacity);
            assert!(normalized(&out[..len]));
        }
    }

    #[kani::proof]
    #[kani::unwind(5)]
    fn add_assign_magnitude_adds_in_place() {
        let mut buf: [u32; LIMBS + 1] = kani::any();
        let b_limbs: [u32; LIMBS] = kani::any();
        let a_len = any_len(&buf, LIMBS);
        let b = &b_limbs[..any_len(&b_limbs, LIMBS)];
        kani::assume(a_len >= 1 && !b.is_empty());
        let (a_value, b_value) = (value(&buf[..a_len]), value(b));
        let len = add_assign_magnitude(&mut buf, a_len, b);
        assert!(len <= sum_capacity(a_len, b.len()));
        assert!(value(&buf[..len]) == a_value + b_value);
        assert!(normalized(&buf[..len]));
    }

    #[kani::proof]
    #[kani::unwind(4)]
    fn sub_assign_magnitude_subtracts_in_place() {
        let mut buf: [u32; LIMBS] = kani::any();
        let b_limbs: [u32; LIMBS] = kani::any();
        let a_len = any_len(&buf, LIMBS);
        let b = &b_limbs[..any_len(&b_limbs, LIMBS)];
        kani::assume(a_len >= 1 && !b.is_empty());
        let order = compare_magnitude(&buf[..a_len], b);
        kani::assume(order != 0);
        let (a_value, b_value) = (value(&buf[..a_len]), value(b));
        let len = sub_assign_magnitude(&mut buf, a_len, b, order > 0);
        assert!(1 <= len && len <= a_len.max(b.len()));
        assert!(value(&buf[..len]) == a_value.max(b_value) - a_value.min(b_value));
        assert!(normalized(&buf[..len]));
    }

    const NARROW_MUL: usize = 2;
    const NARROW_DIVIDEND: usize = 4;
    const NARROW_DIVISOR: usize = 3;

    /// Any four-bit limb.
    fn any_nibble() -> Nibble {
        Nibble(kani::any::<u8>() & 0xf)
    }

    /// Any limbs, `N` of them.
    fn any_nibbles<const N: usize>() -> [Nibble; N] {
        let mut limbs = [Nibble(0); N];
        for limb in limbs.iter_mut() {
            *limb = any_nibble();
        }
        limbs
    }

    /// The value of a magnitude of four-bit limbs.
    fn narrow_value(limbs: &[Nibble]) -> u32 {
        let mut v = 0u32;
        for limb in limbs.iter().rev() {
            v = (v << 4) | limb.0 as u32;
        }
        v
    }

    /// The product at four-bit limbs is the product of the values, for
    /// operands to two limbs each.
    ///
    /// The algorithm is the runtime's at a narrower limb. Two by two has a
    /// column where two partial products and a carry meet; three by three
    /// takes 205 seconds, and at `u8` limbs two by two did not finish in
    /// eight minutes.
    #[kani::proof]
    #[kani::unwind(7)]
    fn mul_magnitude_into_multiplies_at_narrow_limbs() {
        let a_limbs: [Nibble; NARROW_MUL] = any_nibbles();
        let b_limbs: [Nibble; NARROW_MUL] = any_nibbles();
        let a = &a_limbs[..any_narrow_len(&a_limbs)];
        let b = &b_limbs[..any_narrow_len(&b_limbs)];
        kani::assume(!a.is_empty() && !b.is_empty());
        let mut out = [Nibble(0); 2 * NARROW_MUL];
        let len = mul_magnitude_into(&mut out[..a.len() + b.len()], a, b);
        assert!(1 <= len && len <= a.len() + b.len());
        assert!(narrow_value(&out[..len]) == narrow_value(a) * narrow_value(b));
        assert!(!out[len - 1].is_zero());
    }

    /// The quotient at four-bit limbs is the quotient of the values, for a
    /// dividend to four limbs and a divisor to three, through the one-limb
    /// path and Knuth's algorithm D both.
    ///
    /// Three limbs of divisor is the least at which algorithm D's add-back
    /// can happen: with two, the refinement leaves the estimate exact. The
    /// covers in `div_magnitude_into` report both steps reached. About five
    /// minutes.
    #[kani::proof]
    #[kani::unwind(6)]
    fn div_magnitude_into_divides_at_narrow_limbs() {
        let a_limbs: [Nibble; NARROW_DIVIDEND] = any_nibbles();
        let d_limbs: [Nibble; NARROW_DIVISOR] = any_nibbles();
        let a = &a_limbs[..any_narrow_len(&a_limbs)];
        let d = &d_limbs[..any_narrow_len(&d_limbs)];
        kani::assume(!d.is_empty());
        let (a_value, d_value) = (narrow_value(a), narrow_value(d));
        match quotient_capacity(a, d) {
            None => assert!(a_value < d_value),
            Some(capacity) => {
                let mut out = [Nibble(0); NARROW_DIVIDEND];
                let mut scratch = [Nibble(0); NARROW_DIVIDEND + 1 + NARROW_DIVISOR];
                let len = div_magnitude_into(&mut out[..capacity], &mut scratch, a, d);
                assert!(1 <= len && len <= capacity);
                assert!(narrow_value(&out[..len]) == a_value / d_value);
                assert!(!out[len - 1].is_zero());
            }
        }
    }

    /// A length for a magnitude of four-bit limbs, with no leading zero
    /// limb.
    fn any_narrow_len(limbs: &[Nibble]) -> usize {
        let len: usize = kani::any();
        kani::assume(len <= limbs.len() && (len == 0 || !limbs[len - 1].is_zero()));
        len
    }
}

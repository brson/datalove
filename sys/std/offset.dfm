require rider std
import std.int_to_i64

// Constants.
//
// An `offset` is the signed counterpart of an `index` and is as wide as one,
// so the build decides its width too: thirty-two bits by default and
// sixty-four under the index-64 feature. The width is asked for rather than
// written down, and the two edges are derived from it by writing the bit
// pattern and reinterpreting it as signed -- there is no literal for the most
// negative value, since its magnitude is one past the top of the range. All of
// it is evaluated at compile time and reaches a backend as a literal.

const BITS: u32 = icall index_bits()

// One less than the width, which is what a shift amount is taken modulo and
// what the sign bit is indexed by.
const SHIFT_MASK: u32 = BITS -% 1

// The sign bit alone, which read as signed is the most negative value.
const MIN: offset = icall index_to_offset(icall shl_index(1, SHIFT_MASK))

// Every bit but the sign bit, which read as signed is the largest value.
const MAX: offset = icall index_to_offset(icall shr_index(icall bitnot_index(0), 1))

fun min_value(): offset
  inline
  ret MIN
end fun

fun max_value(): offset
  inline
  ret MAX
end fun

fun bits(): u32
  inline
  ret BITS
end fun

// Sign functions.

fun signum(self: offset): offset
  let zero: offset = 0
  let one: offset = 1
  let neg_one: offset = -1
  if self > zero
    ret one
  else
    if self < zero
      ret neg_one
    else
      ret zero
    end if
  end if
end fun

fun is_positive(self: offset): bool
  inline
  ret self > 0
end fun

fun is_negative(self: offset): bool
  inline
  ret self < 0
end fun

// Absolute value. None for MIN, whose magnitude is one more than MAX.
fun abs(self: offset): ?offset
  if self == min_value()
    ret none
  else
    ret some abs_wrapping(self)
  end if
end fun

// Saturating absolute value. MIN becomes MAX.
fun abs_saturating(self: offset): offset
  if self == min_value()
    ret max_value()
  else
    ret abs_wrapping(self)
  end if
end fun

// Wrapping absolute value. MIN stays MIN.
fun abs_wrapping(self: offset): offset
  if self < 0
    ret -%self
  else
    ret self
  end if
end fun

// Bitwise primitives (delegate to index via cast).

fun bitnot(self: offset): offset
  let u = icall offset_to_index(self)
  let result = icall bitnot_index(u)
  ret icall index_to_offset(result)
end fun

fun bitand(self: offset, n: offset): offset
  let a = icall offset_to_index(self)
  let b = icall offset_to_index(n)
  let result = icall bitand_index(a, b)
  ret icall index_to_offset(result)
end fun

fun bitor(self: offset, n: offset): offset
  let a = icall offset_to_index(self)
  let b = icall offset_to_index(n)
  let result = icall bitor_index(a, b)
  ret icall index_to_offset(result)
end fun

fun bitxor(self: offset, n: offset): offset
  let a = icall offset_to_index(self)
  let b = icall offset_to_index(n)
  let result = icall bitxor_index(a, b)
  ret icall index_to_offset(result)
end fun

// Bit counting (delegate to index via cast).

fun count_ones(self: offset): u32
  let u = icall offset_to_index(self)
  ret icall popcount_index(u)
end fun

fun count_zeros(self: offset): u32
  let u = icall offset_to_index(self)
  let ones = icall popcount_index(u)
  ret BITS -% ones
end fun

fun leading_zeros(self: offset): u32
  let u = icall offset_to_index(self)
  ret icall clz_index(u)
end fun

fun trailing_zeros(self: offset): u32
  let u = icall offset_to_index(self)
  ret icall ctz_index(u)
end fun

fun leading_ones(self: offset): u32
  inline
  ret leading_zeros(bitnot(self))
end fun

fun trailing_ones(self: offset): u32
  inline
  ret trailing_zeros(bitnot(self))
end fun

// Type conversion.

fun cast_unsigned(self: offset): index
  inline
  ret icall offset_to_index(self)
end fun

// Conversion from the integers.
//
// An offset is at least 32 bits, so an i32 always fits; anything wider gives
// none when it does not fit the width the build chose.

fun from_i64(x: i64): ?offset
  if x >= icall offset_to_i64(min_value()) and x <= icall offset_to_i64(max_value())
    ret some icall i64_to_offset(x)
  else
    ret none
  end if
end fun

fun from_i32(x: i32): offset
  let wide: i64 = x@
  ret icall i64_to_offset(wide)
end fun

fun from_int(ref n: int): ?offset
  if int_to_i64(ref n) |x|
    ret from_i64(x)
  else
    ret none
  end if
end fun

// Checked arithmetic.

fun neg_checked(self: offset): ?offset
  if self == min_value()
    ret none
  else
    ret some -%self
  end if
end fun

fun add_checked(self: offset, other: offset): ?offset
  inline
  ret some (self +? other)
end fun

fun sub_checked(self: offset, other: offset): ?offset
  inline
  ret some (self -? other)
end fun

fun mul_checked(self: offset, other: offset): ?offset
  inline
  ret some (self *? other)
end fun

fun div_checked(self: offset, other: offset): ?offset
  inline
  ret some (self /? other)
end fun

// Signed remainder with overflow check.
// Overflow can occur with MIN % -1 on some platforms.
fun rem_checked(self: offset, other: offset): ?offset
  inline
  let zero: offset = 0
  let neg_one: offset = -1
  if other == zero
    ret none
  else
    if self == min_value()
      if other == neg_one
        ret some zero
      else
        ret some icall srem_offset(self, other)
      end if
    else
      ret some icall srem_offset(self, other)
    end if
  end if
end fun

// Saturating arithmetic.

fun add_saturating(self: offset, other: offset): offset
  inline
  ret self +| other
end fun

fun sub_saturating(self: offset, other: offset): offset
  inline
  ret self -| other
end fun

fun mul_saturating(self: offset, other: offset): offset
  inline
  ret self *| other
end fun

// The negation, the most negative value going to the most positive, so the
// result is always in the symmetric range.
fun neg_saturating(self: offset): offset
  inline
  ret -|self
end fun

// Wrapping arithmetic.

fun neg_wrapping(self: offset): offset
  inline
  ret -%self
end fun

fun add_wrapping(self: offset, other: offset): offset
  inline
  ret self +% other
end fun

fun sub_wrapping(self: offset, other: offset): offset
  inline
  ret self -% other
end fun

fun mul_wrapping(self: offset, other: offset): offset
  inline
  ret self *% other
end fun

// Shifts.

// Checked left shift. Returns none if n >= bits().
fun shift_left(self: offset, n: u32): ?offset
  inline
  if n >= BITS
    ret none
  else
    let u = icall offset_to_index(self)
    let result = icall shl_index(u, n)
    ret some icall index_to_offset(result)
  end if
end fun

// Checked arithmetic right shift. Returns none if n >= bits().
fun shift_right(self: offset, n: u32): ?offset
  inline
  if n >= BITS
    ret none
  else
    ret some icall sshr_offset(self, n)
  end if
end fun

fun shift_left_wrapping(self: offset, n: u32): offset
  inline
  let n_mod = icall bitand_u32(n, SHIFT_MASK)
  if shift_left(self, n_mod) |value|
    ret value
  else
    ret 0
  end if
end fun

fun shift_right_wrapping(self: offset, n: u32): offset
  inline
  let n_mod = icall bitand_u32(n, SHIFT_MASK)
  if shift_right(self, n_mod) |value|
    ret value
  else
    ret 0
  end if
end fun

fun shift_left_saturating(self: offset, n: u32): offset
  if n >= BITS
    if is_negative(self)
      ret min_value()
    else
      ret max_value()
    end if
  else
    if shift_left(self, n) |value|
      ret value
    else
      if is_negative(self)
        ret min_value()
      else
        ret max_value()
      end if
    end if
  end if
end fun

fun shift_right_saturating(self: offset, n: u32): offset
  let zero: offset = 0
  let neg_one: offset = -1
  if n >= BITS
    // Arithmetic shift fills with sign bit.
    if is_negative(self)
      ret neg_one
    else
      ret zero
    end if
  else
    if shift_right(self, n) |value|
      ret value
    else
      if is_negative(self)
        ret neg_one
      else
        ret zero
      end if
    end if
  end if
end fun

// Rotations (delegate to index).

fun rotate_left(self: offset, n: u32): offset
  let n_mod = icall bitand_u32(n, SHIFT_MASK)
  let u = icall offset_to_index(self)
  let left_part = icall shl_index(u, n_mod)
  let right_amount = BITS -% n_mod
  let right_part = icall shr_index(u, right_amount)
  let result = icall bitor_index(left_part, right_part)
  ret icall index_to_offset(result)
end fun

fun rotate_right(self: offset, n: u32): offset
  let n_mod = icall bitand_u32(n, SHIFT_MASK)
  let u = icall offset_to_index(self)
  let right_part = icall shr_index(u, n_mod)
  let left_amount = BITS -% n_mod
  let left_part = icall shl_index(u, left_amount)
  let result = icall bitor_index(left_part, right_part)
  ret icall index_to_offset(result)
end fun

// Byte manipulation (delegate to index).

fun swap_bytes(self: offset): offset
  let u = icall offset_to_index(self)
  let result = icall swap_bytes_index(u)
  ret icall index_to_offset(result)
end fun

fun reverse_bits(self: offset): offset
  let u = icall offset_to_index(self)
  let result = icall reverse_bits_index(u)
  ret icall index_to_offset(result)
end fun

// Endianness conversion.

fun from_be(other: offset): offset
  let is_big = icall is_big_endian()
  if is_big
    ret other
  else
    ret swap_bytes(other)
  end if
end fun

fun from_le(other: offset): offset
  let is_big = icall is_big_endian()
  if is_big
    ret swap_bytes(other)
  else
    ret other
  end if
end fun

fun to_be(self: offset): offset
  let is_big = icall is_big_endian()
  if is_big
    ret self
  else
    ret swap_bytes(self)
  end if
end fun

fun to_le(self: offset): offset
  let is_big = icall is_big_endian()
  if is_big
    ret swap_bytes(self)
  else
    ret self
  end if
end fun

// Comparisons and utilities.

fun is_zero(self: offset): bool
  inline
  ret self == 0
end fun

fun min(self: offset, other: offset): offset
  if self <= other
    ret self
  else
    ret other
  end if
end fun

fun max(self: offset, other: offset): offset
  if self >= other
    ret self
  else
    ret other
  end if
end fun

// Self brought inside the range from min_val to max_val, or none if min_val
// is above max_val, which makes no range.
fun clamp(self: offset, min_val: offset, max_val: offset): ?offset
  if min_val > max_val
    ret none
  end if
  if self < min_val
    ret some min_val
  else
    if self > max_val
      ret some max_val
    else
      ret some self
    end if
  end if
end fun

// Absolute difference, returns index (always non-negative).
fun abs_diff(self: offset, other: offset): index
  if self >= other
    // self - other is non-negative.
    let diff = sub_wrapping(self, other)
    ret icall offset_to_index(diff)
  else
    // other - self is non-negative.
    let diff = sub_wrapping(other, self)
    ret icall offset_to_index(diff)
  end if
end fun

// Average of two values, rounded toward negative infinity, without overflow.
// Uses the identity: (a + b) / 2 = (a & b) + ((a ^ b) >> 1)
// For signed, the arithmetic right shift handles negative numbers correctly.
fun midpoint(self: offset, other: offset): offset
  let common = bitand(self, other)
  let diff = bitxor(self, other)
  let half_diff = shift_right_wrapping(diff, 1)
  ret add_wrapping(common, half_diff)
end fun

// Generated by scripts/gen-std-int.py from here to the end of the file.

// The base-ten logarithm, rounded down. None unless self is positive.
fun ilog10(self: offset): ?u32
  let ten: offset = 10
  ret ilog(self, ten)
end fun

// The logarithm in the given base, rounded down. None unless self is positive
// and the base is at least two.
fun ilog(self: offset, base: offset): ?u32
  let zero: offset = 0
  let two: offset = 2
  if self <= zero or base < two
    ret none
  end if
  var rest: offset = self
  var log: u32 = 0
  loop while rest >= base
    set rest = rest /? base
    set log = log +% 1
  end loop
  ret some log
end fun

// Binary exponentiation. None on overflow.
fun pow_checked(self: offset, exp: u32): ?offset
  var result: offset = 1
  var base: offset = self
  var e: u32 = exp
  loop while e > 0
    if icall bitand_u32(e, 1) == 1
      set result = result *? base
    end if
    set e = icall shr_u32(e, 1)
    if e > 0
      set base = base *? base
    end if
  end loop
  ret some result
end fun

// Binary exponentiation, overflow going to the end of the range it passed:
// min_value for a negative result, max_value for a positive one.
fun pow_saturating(self: offset, exp: u32): offset
  if pow_checked(self, exp) |value|
    ret value
  end if
  let zero: offset = 0
  if self < zero and icall bitand_u32(exp, 1) == 1
    ret min_value()
  else
    ret max_value()
  end if
end fun

// Binary exponentiation modulo the width.
fun pow_wrapping(self: offset, exp: u32): offset
  var result: offset = 1
  var base: offset = self
  var e: u32 = exp
  loop while e > 0
    if icall bitand_u32(e, 1) == 1
      set result = result *% base
    end if
    set e = icall shr_u32(e, 1)
    if e > 0
      set base = base *% base
    end if
  end loop
  ret result
end fun

// The base-two logarithm, rounded down. None unless self is positive.
fun ilog2(self: offset): ?u32
  let zero: offset = 0
  if self <= zero
    ret none
  end if
  ret some (bits() -% 1 -% leading_zeros(self))
end fun

// Division, min_value / -1 wrapping to min_value. None if other is zero.
fun div_wrapping(self: offset, other: offset): ?offset
  let neg_one: offset = -1
  if self == min_value() and other == neg_one
    ret some self
  end if
  ret div_checked(self, other)
end fun

// Division, min_value / -1 saturating to max_value. None if other is zero.
fun div_saturating(self: offset, other: offset): ?offset
  let neg_one: offset = -1
  if self == min_value() and other == neg_one
    ret some max_value()
  end if
  ret div_checked(self, other)
end fun

// The magnitude as the unsigned type, which holds every one, min_value's
// included.
fun unsigned_abs(self: offset): index
  inline
  ret cast_unsigned(abs_wrapping(self))
end fun

// The largest integer whose square is at most self. None if self is negative.
//
// Found a bit at a time from the highest even bit down, so it needs no
// division and nothing it adds can overflow.
fun isqrt(self: offset): ?offset
  let zero: offset = 0
  let one: offset = 1
  if self < zero
    ret none
  end if
  if self == zero
    ret some zero
  end if
  let top = icall bitand_u32(bits() -% 1 -% leading_zeros(self), 4294967294)
  var bit: offset = shift_left_wrapping(one, top)
  var rest: offset = self
  var root: offset = zero
  loop while bit != zero
    let trial = root +% bit
    set root = shift_right_wrapping(root, 1)
    if rest >= trial
      set rest = rest -% trial
      set root = root +% bit
    end if
    set bit = shift_right_wrapping(bit, 2)
  end loop
  ret some root
end fun

// The greatest common divisor of the magnitudes. Zero divides nothing, so
// gcd(n, 0) is the magnitude of n. None when the answer is the magnitude of
// min_value, which only gcd(min_value, min_value) and gcd(min_value, 0) are.
//
// Euclid's, run on the negative side, which holds every magnitude.
fun gcd(self: offset, other: offset): ?offset
  let zero: offset = 0
  var a: offset = self
  var b: offset = other
  if a > zero
    set a = -%a
  end if
  if b > zero
    set b = -%b
  end if
  loop while b != zero
    let remainder = rem_checked(a, b)?
    set a = b
    set b = remainder
  end loop
  ret neg_checked(a)
end fun

// The least common multiple of the magnitudes, zero if either is zero. None
// on overflow.
fun lcm_checked(self: offset, other: offset): ?offset
  let zero: offset = 0
  if self == zero or other == zero
    ret some zero
  end if
  let a = abs(self)?
  let b = abs(other)?
  ret some ((a /? gcd(a, b)?) *? b)
end fun

// Euclidean division: the quotient that leaves rem_euclid's remainder, which
// is never negative. None if other is zero, or for min_value / -1.
fun div_euclid(self: offset, other: offset): ?offset
  let zero: offset = 0
  let one: offset = 1
  let quotient = self /? other
  if rem_checked(self, other)? < zero
    if other > zero
      ret some (quotient -% one)
    else
      ret some (quotient +% one)
    end if
  end if
  ret some quotient
end fun

// Euclidean remainder, from zero up to the magnitude of other. None if other
// is zero.
fun rem_euclid(self: offset, other: offset): ?offset
  let zero: offset = 0
  let remainder = rem_checked(self, other)?
  if remainder < zero
    if other < zero
      ret some (remainder -% other)
    else
      ret some (remainder +% other)
    end if
  end if
  ret some remainder
end fun

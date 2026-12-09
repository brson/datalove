require rider std
import std.int_to_i64
import std.int_low_bits_i64

// Constants.

fun min_value(): i32
  inline
  ret -2147483648
end fun

fun max_value(): i32
  inline
  ret 2147483647
end fun

fun bits(): u32
  inline
  ret 32
end fun

// Sign functions.

fun signum(self: i32): i32
  let zero: i32 = 0
  if self > zero
    ret 1
  else
    if self < zero
      ret -1
    else
      ret zero
    end if
  end if
end fun

fun is_positive(self: i32): bool
  inline
  ret self > 0
end fun

fun is_negative(self: i32): bool
  inline
  ret self < 0
end fun

// Absolute value. None for MIN, whose magnitude is one more than MAX.
fun abs(self: i32): ?i32
  if self == min_value()
    ret none
  else
    ret some abs_wrapping(self)
  end if
end fun

// Saturating absolute value. MIN becomes MAX.
fun abs_saturating(self: i32): i32
  if self == min_value()
    ret max_value()
  else
    ret abs_wrapping(self)
  end if
end fun

// Wrapping absolute value. MIN stays MIN.
fun abs_wrapping(self: i32): i32
  if self < 0
    ret -%self
  else
    ret self
  end if
end fun

// Bitwise primitives (delegate to u32 via cast).

fun bitnot(self: i32): i32
  let u = icall i32_to_u32(self)
  let result = icall bitnot_u32(u)
  ret icall u32_to_i32(result)
end fun

fun bitand(self: i32, n: i32): i32
  let a = icall i32_to_u32(self)
  let b = icall i32_to_u32(n)
  let result = icall bitand_u32(a, b)
  ret icall u32_to_i32(result)
end fun

fun bitor(self: i32, n: i32): i32
  let a = icall i32_to_u32(self)
  let b = icall i32_to_u32(n)
  let result = icall bitor_u32(a, b)
  ret icall u32_to_i32(result)
end fun

fun bitxor(self: i32, n: i32): i32
  let a = icall i32_to_u32(self)
  let b = icall i32_to_u32(n)
  let result = icall bitxor_u32(a, b)
  ret icall u32_to_i32(result)
end fun

// Bit counting (delegate to u32 via cast).

fun count_ones(self: i32): u32
  let u = icall i32_to_u32(self)
  ret icall popcount_u32(u)
end fun

fun count_zeros(self: i32): u32
  let u = icall i32_to_u32(self)
  let ones = icall popcount_u32(u)
  ret 32 -% ones
end fun

fun leading_zeros(self: i32): u32
  let u = icall i32_to_u32(self)
  ret icall clz_u32(u)
end fun

fun trailing_zeros(self: i32): u32
  let u = icall i32_to_u32(self)
  ret icall ctz_u32(u)
end fun

fun leading_ones(self: i32): u32
  inline
  ret leading_zeros(bitnot(self))
end fun

fun trailing_ones(self: i32): u32
  inline
  ret trailing_zeros(bitnot(self))
end fun

// Type conversion.

fun cast_unsigned(self: i32): u32
  inline
  ret icall i32_to_u32(self)
end fun

// Conversion from the wider signed integers.
//
// `@` widens but never narrows, so these are the way down. The plain form is
// none when the value is out of range; the wrapping form keeps the low bits.

fun from_i64(x: i64): ?i32
  if x >= min_value()@ and x <= max_value()@
    ret some icall i64_to_i32(x)
  else
    ret none
  end if
end fun

fun from_i64_wrapping(x: i64): i32
  inline
  ret icall i64_to_i32(x)
end fun

// Conversion from int.
//
// The plain form is none out of range; the wrapping form keeps the low bits,
// as two's complement for a negative value.

fun from_int(ref n: int): ?i32
  if int_to_i64(ref n) |x|
    ret from_i64(x)
  else
    ret none
  end if
end fun

fun from_int_wrapping(ref n: int): i32
  inline
  ret from_i64_wrapping(int_low_bits_i64(ref n))
end fun

// Conversion from offset, none when it is past what an i32 holds, which can
// only happen when the build makes an offset 64 bits.

fun from_offset(x: offset): ?i32
  inline
  ret from_i64(icall offset_to_i64(x))
end fun

// Checked arithmetic.

fun neg_checked(self: i32): ?i32
  if self == min_value()
    ret none
  else
    ret some -%self
  end if
end fun

fun add_checked(self: i32, other: i32): ?i32
  inline
  ret some (self +? other)
end fun

fun sub_checked(self: i32, other: i32): ?i32
  inline
  ret some (self -? other)
end fun

fun mul_checked(self: i32, other: i32): ?i32
  inline
  ret some (self *? other)
end fun

fun div_checked(self: i32, other: i32): ?i32
  inline
  ret some (self /? other)
end fun

// Signed remainder with overflow check.
// Overflow can occur with MIN % -1 on some platforms.
fun rem_checked(self: i32, other: i32): ?i32
  inline
  let zero: i32 = 0
  if other == zero
    ret none
  else
    if self == min_value()
      if other == -1
        ret some zero
      else
        ret some icall srem_i32(self, other)
      end if
    else
      ret some icall srem_i32(self, other)
    end if
  end if
end fun

// Saturating arithmetic.

fun add_saturating(self: i32, other: i32): i32
  inline
  ret self +| other
end fun

fun sub_saturating(self: i32, other: i32): i32
  inline
  ret self -| other
end fun

fun mul_saturating(self: i32, other: i32): i32
  inline
  ret self *| other
end fun

// The negation, the most negative value going to the most positive, so the
// result is always in the symmetric range.
fun neg_saturating(self: i32): i32
  inline
  ret -|self
end fun

// Wrapping arithmetic.

fun neg_wrapping(self: i32): i32
  inline
  ret -%self
end fun

fun add_wrapping(self: i32, other: i32): i32
  inline
  ret self +% other
end fun

fun sub_wrapping(self: i32, other: i32): i32
  inline
  ret self -% other
end fun

fun mul_wrapping(self: i32, other: i32): i32
  inline
  ret self *% other
end fun

// Shifts.

// Checked left shift. Returns none if n >= 32.
fun shift_left(self: i32, n: u32): ?i32
  inline
  if n >= 32
    ret none
  else
    let u = icall i32_to_u32(self)
    let result = icall shl_u32(u, n)
    ret some icall u32_to_i32(result)
  end if
end fun

// Checked arithmetic right shift. Returns none if n >= 32.
fun shift_right(self: i32, n: u32): ?i32
  inline
  if n >= 32
    ret none
  else
    ret some icall sshr_i32(self, n)
  end if
end fun

fun shift_left_wrapping(self: i32, n: u32): i32
  inline
  let n_mod = icall bitand_u32(n, 31)
  if shift_left(self, n_mod) |value|
    ret value
  else
    ret 0
  end if
end fun

fun shift_right_wrapping(self: i32, n: u32): i32
  inline
  let n_mod = icall bitand_u32(n, 31)
  if shift_right(self, n_mod) |value|
    ret value
  else
    ret 0
  end if
end fun

fun shift_left_saturating(self: i32, n: u32): i32
  if n >= 32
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

fun shift_right_saturating(self: i32, n: u32): i32
  if n >= 32
    // Arithmetic shift fills with sign bit.
    if is_negative(self)
      ret -1
    else
      ret 0
    end if
  else
    if shift_right(self, n) |value|
      ret value
    else
      if is_negative(self)
        ret -1
      else
        ret 0
      end if
    end if
  end if
end fun

// Rotations (delegate to u32).

fun rotate_left(self: i32, n: u32): i32
  let n_mod = icall bitand_u32(n, 31)
  let u = icall i32_to_u32(self)
  let left_part = icall shl_u32(u, n_mod)
  let right_amount = 32 -% n_mod
  let right_part = icall shr_u32(u, right_amount)
  let result = icall bitor_u32(left_part, right_part)
  ret icall u32_to_i32(result)
end fun

fun rotate_right(self: i32, n: u32): i32
  let n_mod = icall bitand_u32(n, 31)
  let u = icall i32_to_u32(self)
  let right_part = icall shr_u32(u, n_mod)
  let left_amount = 32 -% n_mod
  let left_part = icall shl_u32(u, left_amount)
  let result = icall bitor_u32(left_part, right_part)
  ret icall u32_to_i32(result)
end fun

// Byte manipulation (delegate to u32).

fun swap_bytes(self: i32): i32
  let u = icall i32_to_u32(self)
  let result = icall swap_bytes_u32(u)
  ret icall u32_to_i32(result)
end fun

fun reverse_bits(self: i32): i32
  let u = icall i32_to_u32(self)
  let result = icall reverse_bits_u32(u)
  ret icall u32_to_i32(result)
end fun

// Endianness conversion.

fun from_be(other: i32): i32
  let is_big = icall is_big_endian()
  if is_big
    ret other
  else
    ret swap_bytes(other)
  end if
end fun

fun from_le(other: i32): i32
  let is_big = icall is_big_endian()
  if is_big
    ret swap_bytes(other)
  else
    ret other
  end if
end fun

fun to_be(self: i32): i32
  let is_big = icall is_big_endian()
  if is_big
    ret self
  else
    ret swap_bytes(self)
  end if
end fun

fun to_le(self: i32): i32
  let is_big = icall is_big_endian()
  if is_big
    ret swap_bytes(self)
  else
    ret self
  end if
end fun

// Comparisons and utilities.

fun is_zero(self: i32): bool
  inline
  ret self == 0
end fun

fun min(self: i32, other: i32): i32
  if self <= other
    ret self
  else
    ret other
  end if
end fun

fun max(self: i32, other: i32): i32
  if self >= other
    ret self
  else
    ret other
  end if
end fun

// Self brought inside the range from min_val to max_val, or none if min_val
// is above max_val, which makes no range.
fun clamp(self: i32, min_val: i32, max_val: i32): ?i32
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

// Absolute difference, returns u32 (always non-negative).
fun abs_diff(self: i32, other: i32): u32
  if self >= other
    // self - other is non-negative.
    let diff = sub_wrapping(self, other)
    ret icall i32_to_u32(diff)
  else
    // other - self is non-negative.
    let diff = sub_wrapping(other, self)
    ret icall i32_to_u32(diff)
  end if
end fun

// Average of two values, rounded toward negative infinity, without overflow.
// Uses the identity: (a + b) / 2 = (a & b) + ((a ^ b) >> 1)
// For signed, the arithmetic right shift handles negative numbers correctly.
fun midpoint(self: i32, other: i32): i32
  let common = bitand(self, other)
  let diff = bitxor(self, other)
  let half_diff = shift_right_wrapping(diff, 1)
  ret add_wrapping(common, half_diff)
end fun

// Generated by scripts/gen-std-int.py from here to the end of the file.

// The base-ten logarithm, rounded down. None unless self is positive.
fun ilog10(self: i32): ?u32
  let ten: i32 = 10
  ret ilog(self, ten)
end fun

// The logarithm in the given base, rounded down. None unless self is positive
// and the base is at least two.
fun ilog(self: i32, base: i32): ?u32
  let zero: i32 = 0
  let two: i32 = 2
  if self <= zero or base < two
    ret none
  end if
  var rest: i32 = self
  var log: u32 = 0
  loop while rest >= base
    set rest = rest /? base
    set log = log +% 1
  end loop
  ret some log
end fun

// Binary exponentiation. None on overflow.
fun pow_checked(self: i32, exp: u32): ?i32
  var result: i32 = 1
  var base: i32 = self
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
fun pow_saturating(self: i32, exp: u32): i32
  if pow_checked(self, exp) |value|
    ret value
  end if
  let zero: i32 = 0
  if self < zero and icall bitand_u32(exp, 1) == 1
    ret min_value()
  else
    ret max_value()
  end if
end fun

// Binary exponentiation modulo the width.
fun pow_wrapping(self: i32, exp: u32): i32
  var result: i32 = 1
  var base: i32 = self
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
fun ilog2(self: i32): ?u32
  let zero: i32 = 0
  if self <= zero
    ret none
  end if
  ret some (bits() -% 1 -% leading_zeros(self))
end fun

// Division, min_value / -1 wrapping to min_value. None if other is zero.
fun div_wrapping(self: i32, other: i32): ?i32
  let neg_one: i32 = -1
  if self == min_value() and other == neg_one
    ret some self
  end if
  ret div_checked(self, other)
end fun

// Division, min_value / -1 saturating to max_value. None if other is zero.
fun div_saturating(self: i32, other: i32): ?i32
  let neg_one: i32 = -1
  if self == min_value() and other == neg_one
    ret some max_value()
  end if
  ret div_checked(self, other)
end fun

// The magnitude as the unsigned type, which holds every one, min_value's
// included.
fun unsigned_abs(self: i32): u32
  inline
  ret cast_unsigned(abs_wrapping(self))
end fun

// The largest integer whose square is at most self. None if self is negative.
//
// Found a bit at a time from the highest even bit down, so it needs no
// division and nothing it adds can overflow.
fun isqrt(self: i32): ?i32
  let zero: i32 = 0
  let one: i32 = 1
  if self < zero
    ret none
  end if
  if self == zero
    ret some zero
  end if
  let top = icall bitand_u32(bits() -% 1 -% leading_zeros(self), 4294967294)
  var bit: i32 = shift_left_wrapping(one, top)
  var rest: i32 = self
  var root: i32 = zero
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
fun gcd(self: i32, other: i32): ?i32
  let zero: i32 = 0
  var a: i32 = self
  var b: i32 = other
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
fun lcm_checked(self: i32, other: i32): ?i32
  let zero: i32 = 0
  if self == zero or other == zero
    ret some zero
  end if
  let a = abs(self)?
  let b = abs(other)?
  ret some ((a /? gcd(a, b)?) *? b)
end fun

// Euclidean division: the quotient that leaves rem_euclid's remainder, which
// is never negative. None if other is zero, or for min_value / -1.
fun div_euclid(self: i32, other: i32): ?i32
  let zero: i32 = 0
  let one: i32 = 1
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
fun rem_euclid(self: i32, other: i32): ?i32
  let zero: i32 = 0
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

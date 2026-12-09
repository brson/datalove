require rider std
import std.int_to_u64
import std.int_low_bits_u64

// Constants.

fun min_value(): u64
  inline
  ret 0
end fun

fun max_value(): u64
  inline
  ret 18446744073709551615
end fun

fun bits(): u32
  inline
  ret 64
end fun

// Bitwise primitives.

fun bitnot(self: u64): u64
  inline
  ret icall bitnot_u64(self)
end fun

fun bitand(self: u64, n: u64): u64
  inline
  ret icall bitand_u64(self, n)
end fun

fun bitor(self: u64, n: u64): u64
  inline
  ret icall bitor_u64(self, n)
end fun

fun bitxor(self: u64, n: u64): u64
  inline
  ret icall bitxor_u64(self, n)
end fun

// Bit counting.

fun count_ones(self: u64): u32
  inline
  ret icall popcount_u64(self)
end fun

fun count_zeros(self: u64): u32
  inline
  ret bits() -% count_ones(self)
end fun

fun leading_zeros(self: u64): u32
  inline
  ret icall clz_u64(self)
end fun

fun trailing_zeros(self: u64): u32
  inline
  ret icall ctz_u64(self)
end fun

fun leading_ones(self: u64): u32
  inline
  ret leading_zeros(bitnot(self))
end fun

fun trailing_ones(self: u64): u32
  inline
  ret trailing_zeros(bitnot(self))
end fun

fun is_power_of_two(self: u64): bool
  if self == 0
    ret false
  else
    ret count_ones(self) == 1
  end if
end fun

// Integer log base 2. Returns none if self is zero.
fun ilog2(self: u64): ?u32
  if self == 0
    ret none
  else
    ret some (bits() -% 1 -% leading_zeros(self))
  end if
end fun

// Power functions.

// Returns the smallest power of two >= self. Returns none on overflow.
fun next_power_of_two(self: u64): ?u64
  if self <= 1
    ret some 1
  else
    if is_power_of_two(self)
      ret some self
    else
      // self > 1 and not a power of two, so we need 2^(ilog2(self) + 1).
      if ilog2(self) |log|
        let next_exp = log +% 1
        if next_exp >= bits()
          ret none
        else
          ret shift_left(1, next_exp)
        end if
      else
        // Unreachable: ilog2 only returns none for 0.
        ret some 1
      end if
    end if
  end if
end fun

// Binary exponentiation with overflow detection.
fun pow_checked(self: u64, exp: u32): ?u64
  var result: u64 = 1
  var base: u64 = self
  var e: u32 = exp
  loop while e > 0
    if icall bitand_u32(e, 1) == 1
      if mul_checked(result, base) |next_result|
        set result = next_result
      else
        ret none
      end if
    end if
    set e = icall shr_u32(e, 1)
    if e > 0
      if mul_checked(base, base) |next_base|
        set base = next_base
      else
        ret none
      end if
    end if
  end loop
  ret some result
end fun

// Binary exponentiation saturating at max_value on overflow.
fun pow_saturating(self: u64, exp: u32): u64
  var result: u64 = 1
  var base: u64 = self
  var e: u32 = exp
  var overflow = false
  loop while e > 0
    if icall bitand_u32(e, 1) == 1
      if mul_checked(result, base) |next_result|
        set result = next_result
      else
        set overflow = true
      end if
    end if
    set e = icall shr_u32(e, 1)
    if e > 0
      if mul_checked(base, base) |next_base|
        set base = next_base
      else
        set overflow = true
      end if
    end if
  end loop
  if overflow
    ret max_value()
  else
    ret result
  end if
end fun

// Binary exponentiation with wrapping on overflow.
fun pow_wrapping(self: u64, exp: u32): u64
  var result: u64 = 1
  var base: u64 = self
  var e: u32 = exp
  loop while e > 0
    if icall bitand_u32(e, 1) == 1
      set result = mul_wrapping(result, base)
    end if
    set e = icall shr_u32(e, 1)
    if e > 0
      set base = mul_wrapping(base, base)
    end if
  end loop
  ret result
end fun

// Byte manipulation.

fun swap_bytes(self: u64): u64
  inline
  ret icall swap_bytes_u64(self)
end fun

fun reverse_bits(self: u64): u64
  inline
  ret icall reverse_bits_u64(self)
end fun

// Endianness conversion.

fun from_be(other: u64): u64
  let is_big = icall is_big_endian()
  if is_big
    ret other
  else
    ret swap_bytes(other)
  end if
end fun

fun from_le(other: u64): u64
  let is_big = icall is_big_endian()
  if is_big
    ret swap_bytes(other)
  else
    ret other
  end if
end fun

fun to_be(self: u64): u64
  let is_big = icall is_big_endian()
  if is_big
    ret self
  else
    ret swap_bytes(self)
  end if
end fun

fun to_le(self: u64): u64
  let is_big = icall is_big_endian()
  if is_big
    ret swap_bytes(self)
  else
    ret self
  end if
end fun

// Type conversion.

fun cast_signed(self: u64): i64
  inline
  ret icall u64_to_i64(self)
end fun

// Conversion from int.
//
// The plain form is none out of range; the wrapping form keeps the low bits,
// as two's complement for a negative value.

fun from_int(ref n: int): ?u64
  inline
  ret int_to_u64(ref n)
end fun

fun from_int_wrapping(ref n: int): u64
  inline
  ret int_low_bits_u64(ref n)
end fun

// Conversion from index, which is at most 64 bits and so always fits.

fun from_index(x: index): u64
  inline
  ret icall index_to_u64(x)
end fun

// Checked arithmetic.

fun neg_checked(self: u64): ?u64
  if self == 0
    ret some 0
  else
    ret none
  end if
end fun

fun add_checked(self: u64, other: u64): ?u64
  inline
  ret some (self +? other)
end fun

fun sub_checked(self: u64, other: u64): ?u64
  inline
  ret some (self -? other)
end fun

fun mul_checked(self: u64, other: u64): ?u64
  inline
  ret some (self *? other)
end fun

fun div_checked(self: u64, other: u64): ?u64
  inline
  ret some (self /? other)
end fun

fun rem_checked(self: u64, other: u64): ?u64
  inline
  if other == 0
    ret none
  else
    ret some icall rem_u64(self, other)
  end if
end fun

// Checked signed addition. Adds a signed i64 to u64.
// Returns none on overflow (positive other) or underflow (negative other).
fun add_checked_signed(self: u64, other: i64): ?u64
  if other >= 0
    let other_u64 = icall i64_to_u64(other)
    ret some (self +? other_u64)
  else
    let neg_other = -%other
    let abs_other = icall i64_to_u64(neg_other)
    ret some (self -? abs_other)
  end if
end fun

// Checked signed subtraction. Subtracts a signed i64 from u64.
// Returns none on underflow (positive other) or overflow (negative other).
fun sub_checked_signed(self: u64, other: i64): ?u64
  if other >= 0
    let other_u64 = icall i64_to_u64(other)
    ret some (self -? other_u64)
  else
    let neg_other = -%other
    let abs_other = icall i64_to_u64(neg_other)
    ret some (self +? abs_other)
  end if
end fun

// Saturating arithmetic.

fun add_saturating(self: u64, other: u64): u64
  inline
  ret self +| other
end fun

fun sub_saturating(self: u64, other: u64): u64
  inline
  ret self -| other
end fun

fun mul_saturating(self: u64, other: u64): u64
  inline
  ret self *| other
end fun

// Always zero, every negative value being below the range. It is here so
// that every fixed int has every negation; see `-|`.
fun neg_saturating(self: u64): u64
  inline
  ret -|self
end fun

// For u64, division cannot overflow (result <= dividend), so this is same as div_checked.
fun div_saturating(self: u64, other: u64): ?u64
  inline
  ret div_checked(self, other)
end fun

fun add_saturating_signed(self: u64, other: i64): u64
  if other >= 0
    let other_u64 = icall i64_to_u64(other)
    ret add_saturating(self, other_u64)
  else
    let neg_other = -%other
    let abs_other = icall i64_to_u64(neg_other)
    ret sub_saturating(self, abs_other)
  end if
end fun

fun sub_saturating_signed(self: u64, other: i64): u64
  if other >= 0
    let other_u64 = icall i64_to_u64(other)
    ret sub_saturating(self, other_u64)
  else
    let neg_other = -%other
    let abs_other = icall i64_to_u64(neg_other)
    ret add_saturating(self, abs_other)
  end if
end fun

// Wrapping arithmetic.

fun add_wrapping(self: u64, other: u64): u64
  inline
  ret self +% other
end fun

fun sub_wrapping(self: u64, other: u64): u64
  inline
  ret self -% other
end fun

fun mul_wrapping(self: u64, other: u64): u64
  inline
  ret self *% other
end fun

// The negation modulo the width: `0 -% self`.
fun neg_wrapping(self: u64): u64
  inline
  ret -%self
end fun

// u64 division cannot overflow.
fun div_wrapping(self: u64, other: u64): ?u64
  inline
  ret div_checked(self, other)
end fun

fun add_wrapping_signed(self: u64, other: i64): u64
  if other >= 0
    let other_u64 = icall i64_to_u64(other)
    ret add_wrapping(self, other_u64)
  else
    let neg_other = -%other
    let abs_other = icall i64_to_u64(neg_other)
    ret sub_wrapping(self, abs_other)
  end if
end fun

fun sub_wrapping_signed(self: u64, other: i64): u64
  if other >= 0
    let other_u64 = icall i64_to_u64(other)
    ret sub_wrapping(self, other_u64)
  else
    let neg_other = -%other
    let abs_other = icall i64_to_u64(neg_other)
    ret add_wrapping(self, abs_other)
  end if
end fun

// Shifts.

// Returns none if shift >= 64.
fun shift_left(self: u64, n: u32): ?u64
  inline
  if n >= bits()
    ret none
  else
    ret some icall shl_u64(self, n)
  end if
end fun

// Returns none if shift >= 64.
fun shift_right(self: u64, n: u32): ?u64
  inline
  if n >= bits()
    ret none
  else
    ret some icall shr_u64(self, n)
  end if
end fun

fun shift_left_saturating(self: u64, n: u32): u64
  if n >= bits()
    ret max_value()
  else
    if shift_left(self, n) |value|
      ret value
    else
      ret max_value()
    end if
  end if
end fun

fun shift_right_saturating(self: u64, n: u32): u64
  if n >= bits()
    ret 0
  else
    if shift_right(self, n) |value|
      ret value
    else
      ret 0
    end if
  end if
end fun

fun shift_left_wrapping(self: u64, n: u32): u64
  inline
  let n_mod = icall bitand_u32(n, 63)
  if shift_left(self, n_mod) |value|
    ret value
  else
    ret 0
  end if
end fun

fun shift_right_wrapping(self: u64, n: u32): u64
  inline
  let n_mod = icall bitand_u32(n, 63)
  if shift_right(self, n_mod) |value|
    ret value
  else
    ret 0
  end if
end fun

// Rotates.

fun rotate_left(self: u64, n: u32): u64
  let n_mod = icall bitand_u32(n, 63)
  let left_part = shift_left_wrapping(self, n_mod)
  let right_amount = 64 -% n_mod
  let right_part = shift_right_wrapping(self, right_amount)
  ret bitor(left_part, right_part)
end fun

fun rotate_right(self: u64, n: u32): u64
  let n_mod = icall bitand_u32(n, 63)
  let right_part = shift_right_wrapping(self, n_mod)
  let left_amount = 64 -% n_mod
  let left_part = shift_left_wrapping(self, left_amount)
  ret bitor(left_part, right_part)
end fun

// Comparisons and utilities.

fun is_zero(self: u64): bool
  inline
  ret self == 0
end fun

fun min(self: u64, other: u64): u64
  if self <= other
    ret self
  else
    ret other
  end if
end fun

fun max(self: u64, other: u64): u64
  if self >= other
    ret self
  else
    ret other
  end if
end fun

// Self brought inside the range from min_val to max_val, or none if min_val
// is above max_val, which makes no range.
fun clamp(self: u64, min_val: u64, max_val: u64): ?u64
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

fun abs_diff(self: u64, other: u64): u64
  if self >= other
    ret sub_saturating(self, other)
  else
    ret sub_saturating(other, self)
  end if
end fun

// Average of two values, rounded down, without overflow.
// Uses the identity: (a + b) / 2 = (a & b) + ((a ^ b) >> 1)
fun midpoint(self: u64, other: u64): u64
  let common = bitand(self, other)
  let diff = bitxor(self, other)
  let half_diff = shift_right_wrapping(diff, 1)
  ret add_wrapping(common, half_diff)
end fun

// Generated by scripts/gen-std-int.py from here to the end of the file.

// The base-ten logarithm, rounded down. None unless self is positive.
fun ilog10(self: u64): ?u32
  let ten: u64 = 10
  ret ilog(self, ten)
end fun

// The logarithm in the given base, rounded down. None unless self is positive
// and the base is at least two.
fun ilog(self: u64, base: u64): ?u32
  let zero: u64 = 0
  let two: u64 = 2
  if self <= zero or base < two
    ret none
  end if
  var rest: u64 = self
  var log: u32 = 0
  loop while rest >= base
    set rest = rest /? base
    set log = log +% 1
  end loop
  ret some log
end fun

// The largest integer whose square is at most self.
//
// Found a bit at a time from the highest even bit down, so it needs no
// division and nothing it adds can overflow.
fun isqrt(self: u64): u64
  let zero: u64 = 0
  let one: u64 = 1
  if self == zero
    ret zero
  end if
  let top = icall bitand_u32(bits() -% 1 -% leading_zeros(self), 4294967294)
  var bit: u64 = shift_left_wrapping(one, top)
  var rest: u64 = self
  var root: u64 = zero
  loop while bit != zero
    let trial = root +% bit
    set root = shift_right_wrapping(root, 1)
    if rest >= trial
      set rest = rest -% trial
      set root = root +% bit
    end if
    set bit = shift_right_wrapping(bit, 2)
  end loop
  ret root
end fun

// The greatest common divisor. Zero divides nothing, so gcd(n, 0) is n.
//
// Binary GCD, which shifts and subtracts rather than divides.
fun gcd(self: u64, other: u64): u64
  let zero: u64 = 0
  if self == zero
    ret other
  end if
  if other == zero
    ret self
  end if
  let shift = trailing_zeros(bitor(self, other))
  var a: u64 = shift_right_wrapping(self, trailing_zeros(self))
  var b: u64 = other
  loop while b != zero
    set b = shift_right_wrapping(b, trailing_zeros(b))
    if a > b
      let smaller = b
      set b = a
      set a = smaller
    end if
    set b = b -% a
  end loop
  ret shift_left_wrapping(a, shift)
end fun

// The least common multiple, zero if either is zero. None on overflow.
fun lcm_checked(self: u64, other: u64): ?u64
  let zero: u64 = 0
  if self == zero or other == zero
    ret some zero
  end if
  ret some ((self /? gcd(self, other)) *? other)
end fun

// Euclidean division, which for an unsigned type is truncating division.
fun div_euclid(self: u64, other: u64): ?u64
  inline
  ret div_checked(self, other)
end fun

// Euclidean remainder, which for an unsigned type is the plain remainder.
fun rem_euclid(self: u64, other: u64): ?u64
  inline
  ret rem_checked(self, other)
end fun

// The quotient rounded up. None if other is zero.
fun div_ceil(self: u64, other: u64): ?u64
  let zero: u64 = 0
  let one: u64 = 1
  let quotient = self /? other
  if rem_checked(self, other)? > zero
    ret some (quotient +% one)
  end if
  ret some quotient
end fun

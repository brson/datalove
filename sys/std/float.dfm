// Functions over either float.
//
// A type parameter bounded to `float` is `f32` or `f64`, and in exchange for
// saying so the body may do what both have in common: the arithmetic, the
// comparisons, and the operations the rider offers below. Which of the two it
// turned out to be is read off the descriptor that travels with the value, the
// same way a collection's elements are.
//
// So there is one of each of these rather than one per width, and a caller
// picks by what it passes.

require rider std
import std.float_abs
import std.float_sqrt
import std.float_floor
import std.float_ceil
import std.float_round
import std.float_trunc
import std.float_fract
import std.float_recip
import std.float_signum
import std.float_neg
import std.float_zero
import std.float_one
import std.float_nan
import std.float_infinity
import std.float_neg_infinity
import std.float_min_value
import std.float_max_value
import std.float_min_positive
import std.float_epsilon
import std.float_pi
import std.float_e

// The magnitude, without its sign.
fun abs<T>(self: T): T where { T is float, }
  inline
  ret float_abs(self)
end fun

// The square root.
fun sqrt<T>(self: T): T where { T is float, }
  inline
  ret float_sqrt(self)
end fun

// The largest whole number no greater than self.
fun floor<T>(self: T): T where { T is float, }
  inline
  ret float_floor(self)
end fun

// The smallest whole number no less than self.
fun ceil<T>(self: T): T where { T is float, }
  inline
  ret float_ceil(self)
end fun

// The nearest whole number, halves away from zero.
fun round<T>(self: T): T where { T is float, }
  inline
  ret float_round(self)
end fun

// The whole part, dropping the fraction.
fun trunc<T>(self: T): T where { T is float, }
  inline
  ret float_trunc(self)
end fun

// The fractional part, keeping the sign.
fun fract<T>(self: T): T where { T is float, }
  inline
  ret float_fract(self)
end fun

// One divided by self.
fun recip<T>(self: T): T where { T is float, }
  inline
  ret float_recip(self)
end fun

// 1, -1 or a nan, matching self's sign.
fun signum<T>(self: T): T where { T is float, }
  inline
  ret float_signum(self)
end fun

// Self with its sign flipped.
fun neg<T>(self: T): T where { T is float, }
  inline
  ret float_neg(self)
end fun

// The smaller of the two. A nan compares false against everything, so a nan
// on the left gives the right.
fun min<T>(self: T, other: T): T where { T is float, }
  if self .< other
    ret self
  else
    ret other
  end if
end fun

// The larger of the two.
fun max<T>(self: T, other: T): T where { T is float, }
  if self .> other
    ret self
  else
    ret other
  end if
end fun

// Self held between two bounds, or none if low is above high or either is a
// nan, which makes no range.
fun clamp<T>(self: T, low: T, high: T): ?T where { T is float, }
  if low <= high
    ret some min(max(self, low), high)
  end if
  ret none
end fun

// The point a fraction of the way from a to b.
fun lerp<T>(a: T, b: T, t: T): T where { T is float, }
  inline
  ret a + (b - a) * t
end fun

// True if self is a nan, which is the one value that is not equal to itself.
fun is_nan<T>(self: T): bool where { T is float, }
  inline
  ret self != self
end fun

// The difference between the two, without its sign.
fun distance<T>(self: T, other: T): T where { T is float, }
  inline
  ret float_abs(self - other)
end fun

// The constants, at whatever width the caller wants.
//
// A literal has to be written at some type, and inside a generic the type is
// what nobody has picked yet. So these come from the rider, which is handed a
// descriptor by the call site and makes the value from that. As with every
// return-position generic, the call has to say what it wants: bind the answer
// to a name carrying the type.

// Zero.
fun zero<T>(): T where { T is float, }
  inline
  ret float_zero()
end fun

// One.
fun one<T>(): T where { T is float, }
  inline
  ret float_one()
end fun

// The value that is not equal to itself.
fun nan<T>(): T where { T is float, }
  inline
  ret float_nan()
end fun

// Positive infinity.
fun infinity<T>(): T where { T is float, }
  inline
  ret float_infinity()
end fun

// Negative infinity.
fun neg_infinity<T>(): T where { T is float, }
  inline
  ret float_neg_infinity()
end fun

// The most negative finite value.
fun min_value<T>(): T where { T is float, }
  inline
  ret float_min_value()
end fun

// The largest finite value.
fun max_value<T>(): T where { T is float, }
  inline
  ret float_max_value()
end fun

// The smallest positive normal value.
fun min_positive<T>(): T where { T is float, }
  inline
  ret float_min_positive()
end fun

// The difference between one and the next value above it.
fun epsilon<T>(): T where { T is float, }
  inline
  ret float_epsilon()
end fun

// The ratio of a circle to its diameter.
fun pi<T>(): T where { T is float, }
  inline
  ret float_pi()
end fun

// The base of the natural logarithm.
fun e<T>(): T where { T is float, }
  inline
  ret float_e()
end fun

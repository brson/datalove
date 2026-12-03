// Exact lengths of time, signed, to the nanosecond.
//
// A duration is written in ISO 8601 with hours, minutes and seconds only:
// `#PT1H30M`, `#-PT0.5S`. A day is not always 24 hours, so a length with days
// in it is a `span`.

require rider std
import std.duration_from_seconds
import std.duration_from_millis
import std.duration_from_nanos
import std.duration_whole_seconds
import std.duration_subsec_nanos
import std.duration_add
import std.duration_sub
import std.duration_negate
import std.duration_to_span
import std.duration_to_string
import std.duration_parse

// A duration of whole seconds.
fun from_seconds(seconds: i64): duration
  inline
  ret duration_from_seconds(seconds)
end fun

// A duration of milliseconds.
fun from_millis(millis: i64): duration
  inline
  ret duration_from_millis(millis)
end fun

// A duration of nanoseconds.
fun from_nanos(nanos: i64): duration
  inline
  ret duration_from_nanos(nanos)
end fun

// The whole seconds, rounded toward zero: -1.5s has -1.
fun whole_seconds(self: duration): i64
  inline
  ret duration_whole_seconds(self)
end fun

// The nanoseconds past the whole seconds, of the duration's sign: -1.5s has
// -500000000.
fun subsec_nanos(self: duration): i32
  inline
  ret duration_subsec_nanos(self)
end fun

// The sum of two durations, or none if it overflows.
fun add(self: duration, other: duration): ?duration
  inline
  ret duration_add(self, other)
end fun

// The difference of two durations, or none if it overflows.
fun sub(self: duration, other: duration): ?duration
  inline
  ret duration_sub(self, other)
end fun

// The duration negated, or none if it overflows.
fun negate(self: duration): ?duration
  inline
  ret duration_negate(self)
end fun

// The duration as a span of hours, minutes and seconds, or none if the hours
// do not fit a span.
fun to_span(self: duration): ?span
  inline
  ret duration_to_span(self)
end fun

// The duration in ISO 8601, `PT1H30M`, without the `#` of a literal.
fun to_string(self: duration): string
  inline
  ret duration_to_string(self)
end fun

// Reads a duration in ISO 8601, with or without its `#`, or none if the text
// is not one or has a unit of a day or longer.
fun parse(ref text: string): ?duration
  inline
  ret duration_parse(ref text)
end fun

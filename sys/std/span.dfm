// Lengths of time in calendar units, whose exact length depends on where
// they are measured from: a month from January is 31 days, from February 28
// or 29.
//
// A span is written in ISO 8601: `#P1Y2M3DT4H5M6S`, `#-P1Y`. Every field has
// the one sign. Spans are not balanced between units, so `#PT90M` and
// `#PT1H30M` are different spans, and `==` says so. They order field by
// field under `sys/std/ord`, larger units first, which is an order to keep
// keys in rather than one by length.

require rider std
import std.span_years
import std.span_months
import std.span_days
import std.span_hours
import std.span_minutes
import std.span_seconds
import std.span_nanos
import std.span_negate
import std.span_to_duration
import std.span_to_string
import std.span_parse

// The years.
fun years(self: span): i32
  inline
  ret span_years(self)
end fun

// The months.
fun months(self: span): i32
  inline
  ret span_months(self)
end fun

// The days.
fun days(self: span): i32
  inline
  ret span_days(self)
end fun

// The hours.
fun hours(self: span): i32
  inline
  ret span_hours(self)
end fun

// The minutes.
fun minutes(self: span): i32
  inline
  ret span_minutes(self)
end fun

// The seconds.
fun seconds(self: span): i32
  inline
  ret span_seconds(self)
end fun

// The nanoseconds past the seconds.
fun nanos(self: span): i32
  inline
  ret span_nanos(self)
end fun

// The span with every field negated.
fun negate(self: span): span
  inline
  ret span_negate(self)
end fun

// The exact length of a span with no unit of a day or longer, or none if it
// has one.
fun to_duration(self: span): ?duration
  inline
  ret span_to_duration(self)
end fun

// The span in ISO 8601, `P1Y2M`, without the `#` of a literal.
fun to_string(self: span): string
  inline
  ret span_to_string(self)
end fun

// Reads a span in ISO 8601, with or without its `#`, or none if the text is
// not one.
fun parse(ref text: string): ?span
  inline
  ret span_parse(ref text)
end fun

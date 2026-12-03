// Instants, to the nanosecond, as seconds since 1970-01-01T00:00:00Z.
//
// A timestamp is written `#2024-06-19T14:30:00Z`, or with an offset from UTC,
// `#2024-06-19T14:30:00-04:00`, which is read as the instant it names and
// printed in UTC.

require rider std
import std.timestamp_from_unix_seconds
import std.timestamp_unix_seconds
import std.timestamp_subsec_nanos
import std.timestamp_add
import std.timestamp_since
import std.timestamp_to_datetime_utc
import std.timestamp_to_string
import std.timestamp_parse

// The instant this many seconds and nanoseconds after 1970-01-01T00:00:00Z, or
// none if it is out of range or the nanoseconds are a second or more.
fun from_unix_seconds(seconds: i64, nanos: u32): ?timestamp
  inline
  ret timestamp_from_unix_seconds(seconds, nanos)
end fun

// Whole seconds since 1970-01-01T00:00:00Z, rounded down: an instant half a
// second before it has -1.
fun unix_seconds(self: timestamp): i64
  inline
  ret timestamp_unix_seconds(self)
end fun

// The nanoseconds past `unix_seconds`, never negative.
fun subsec_nanos(self: timestamp): u32
  inline
  ret timestamp_subsec_nanos(self)
end fun

// The instant a duration after this one, or none if it is out of range.
fun add(self: timestamp, duration: duration): ?timestamp
  inline
  ret timestamp_add(self, duration)
end fun

// How long after another instant this one is: negative if it is before.
fun since(self: timestamp, earlier: timestamp): duration
  inline
  ret timestamp_since(self, earlier)
end fun

// The reading a clock set to UTC shows at this instant.
fun to_datetime_utc(self: timestamp): datetime
  inline
  ret timestamp_to_datetime_utc(self)
end fun

// The instant in ISO 8601, in UTC, without the `#` of a literal.
fun to_string(self: timestamp): string
  inline
  ret timestamp_to_string(self)
end fun

// Reads an instant in ISO 8601, with `Z` or an offset, with or without its
// `#`, or none if the text is not one.
fun parse(ref text: string): ?timestamp
  inline
  ret timestamp_parse(ref text)
end fun

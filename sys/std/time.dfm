// Times of day on a wall clock, to the nanosecond, with no leap seconds.
//
// A time is written `#14:30:00` or `#14:30:00.5`.

require rider std
import std.time_from_hms
import std.time_hour
import std.time_minute
import std.time_second
import std.time_nanosecond
import std.time_to_string
import std.time_parse

// The time of an hour, minute, second and nanosecond, or none if there is no
// such time.
fun from_hms(hour: u8, minute: u8, second: u8, nanos: u32): ?time
  inline
  ret time_from_hms(hour, minute, second, nanos)
end fun

// The hour, 0 to 23.
fun hour(self: time): u8
  inline
  ret time_hour(self)
end fun

// The minute, 0 to 59.
fun minute(self: time): u8
  inline
  ret time_minute(self)
end fun

// The second, 0 to 59.
fun second(self: time): u8
  inline
  ret time_second(self)
end fun

// The nanoseconds past the second.
fun nanosecond(self: time): u32
  inline
  ret time_nanosecond(self)
end fun

// The time in ISO 8601, `14:30:00.5`, without the `#` of a literal.
fun to_string(self: time): string
  inline
  ret time_to_string(self)
end fun

// Reads a time in ISO 8601, with or without its `#`, or none if the text is
// not one.
fun parse(ref text: string): ?time
  inline
  ret time_parse(ref text)
end fun

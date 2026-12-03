// A date and a time of day, with no time zone: a reading on a wall clock,
// not an instant.
//
// A datetime is written `#2024-06-19T14:30:00`.

require rider std
import std.datetime_new
import std.datetime_date
import std.datetime_time
import std.datetime_add_span
import std.datetime_until
import std.datetime_to_timestamp_utc
import std.datetime_to_string
import std.datetime_parse

// The datetime of a date and a time of day.
fun new(date: date, time: time): datetime
  inline
  ret datetime_new(date, time)
end fun

// The date.
fun date(self: datetime): date
  inline
  ret datetime_date(self)
end fun

// The time of day.
fun time(self: datetime): time
  inline
  ret datetime_time(self)
end fun

// The datetime a span after this one, or none if it is out of range. Days are
// 24 hours, there being no time zone.
fun add_span(self: datetime, span: span): ?datetime
  inline
  ret datetime_add_span(self, span)
end fun

// The span from this datetime to another, in years down to nanoseconds:
// negative if the other is earlier.
fun until(self: datetime, other: datetime): span
  inline
  ret datetime_until(self, other)
end fun

// The instant this reading names on a clock set to UTC.
fun to_timestamp_utc(self: datetime): timestamp
  inline
  ret datetime_to_timestamp_utc(self)
end fun

// The datetime in ISO 8601, without the `#` of a literal.
fun to_string(self: datetime): string
  inline
  ret datetime_to_string(self)
end fun

// Reads a datetime in ISO 8601, with or without its `#`, or none if the text
// is not one.
fun parse(ref text: string): ?datetime
  inline
  ret datetime_parse(ref text)
end fun

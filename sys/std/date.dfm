// Calendar dates, proleptic Gregorian, from -9999-01-01 to 9999-12-31.
//
// A date is written `#2024-06-19`. Dates order chronologically under
// `sys/std/ord`, and compare with `==`.

require rider std
import std.date_from_ymd
import std.date_year
import std.date_month
import std.date_day
import std.date_weekday
import std.date_day_of_year
import std.date_to_epoch_days
import std.date_from_epoch_days
import std.date_add_span
import std.date_until
import std.date_to_string
import std.date_parse

// The date of a year, month (1 to 12) and day of the month, or none if there
// is no such date.
fun from_ymd(year: i16, month: u8, day: u8): ?date
  inline
  ret date_from_ymd(year, month, day)
end fun

// The year: negative before year 1, which is 1 BCE.
fun year(self: date): i16
  inline
  ret date_year(self)
end fun

// The month, 1 to 12.
fun month(self: date): u8
  inline
  ret date_month(self)
end fun

// The day of the month, from 1.
fun day(self: date): u8
  inline
  ret date_day(self)
end fun

// The day of the week by ISO 8601: Monday is 1 and Sunday 7.
fun weekday(self: date): u8
  inline
  ret date_weekday(self)
end fun

// The day of the year, from 1 on January 1.
fun day_of_year(self: date): u16
  inline
  ret date_day_of_year(self)
end fun

// Days since 1970-01-01, negative before it.
fun to_epoch_days(self: date): i64
  inline
  ret date_to_epoch_days(self)
end fun

// The date this many days after 1970-01-01, or none if it is out of range.
fun from_epoch_days(days: i64): ?date
  inline
  ret date_from_epoch_days(days)
end fun

// The date a span after this one, or none if it is out of range. Years and
// months are added first, and a day past the end of the month is clamped to
// it, so a month after January 31 is February 28 or 29. Units smaller than a
// day count only as whole days.
fun add_span(self: date, span: span): ?date
  inline
  ret date_add_span(self, span)
end fun

// The span from this date to another, in years, months and days: negative if
// the other is earlier.
fun until(self: date, other: date): span
  inline
  ret date_until(self, other)
end fun

// The date in ISO 8601, `2024-06-19`, without the `#` of a literal.
fun to_string(self: date): string
  inline
  ret date_to_string(self)
end fun

// Reads a date in ISO 8601, with or without its `#`, or none if the text is
// not one.
fun parse(ref text: string): ?date
  inline
  ret date_parse(ref text)
end fun

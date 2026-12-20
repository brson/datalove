//! The temporal types: dates, times, instants and durations.
//!
//! Six types, all copy and fixed-size: [`Date`], [`Time`], [`DateTime`],
//! [`Timestamp`], [`Duration`] and [`Span`]. To the type checker each is a type
//! of its own; below it each is a term over a tuple of integers, under a name
//! no program can write ([`TemporalKind::term_name`]), so that the runtime
//! copies, compares and encodes them as it does any term. The structs here are
//! laid out as those tuples are, field for field.
//!
//! Every layout is written with its most significant field first, and with a
//! sign convention under which comparing field by field is the order wanted:
//! chronological for all but `span`, which has no chronological order and gets
//! a consistent one. See `botdocs/plan-temporal-types.md`.
//!
//! This module also holds what the compiler, the runtime and the rider all need
//! to agree on: validation, and reading and writing ISO 8601.

use std::fmt;

/// The fewest years a temporal value may name: years -9999 to 9999.
pub const MIN_YEAR: i16 = -9999;
/// The most years a temporal value may name.
pub const MAX_YEAR: i16 = 9999;

const NANOS_PER_SEC: i64 = 1_000_000_000;
const SECS_PER_DAY: i64 = 86_400;

/// Which of the six temporal types.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TemporalKind {
    Date,
    Time,
    DateTime,
    Timestamp,
    Duration,
    Span,
}

impl TemporalKind {
    pub const ALL: [TemporalKind; 6] = [
        TemporalKind::Date,
        TemporalKind::Time,
        TemporalKind::DateTime,
        TemporalKind::Timestamp,
        TemporalKind::Duration,
        TemporalKind::Span,
    ];

    /// The type's name as a program writes it.
    pub fn name(self) -> &'static str {
        match self {
            TemporalKind::Date => "date",
            TemporalKind::Time => "time",
            TemporalKind::DateTime => "datetime",
            TemporalKind::Timestamp => "timestamp",
            TemporalKind::Duration => "duration",
            TemporalKind::Span => "span",
        }
    }

    pub fn from_name(name: &str) -> Option<TemporalKind> {
        TemporalKind::ALL.into_iter().find(|k| k.name() == name)
    }

    /// The name of the term the type is carried as below the type checker.
    ///
    /// It begins with `#`, which the lexer never puts in a word, so no program
    /// can write a term of this name and forge a value.
    pub fn term_name(self) -> &'static str {
        match self {
            TemporalKind::Date => "#date",
            TemporalKind::Time => "#time",
            TemporalKind::DateTime => "#datetime",
            TemporalKind::Timestamp => "#timestamp",
            TemporalKind::Duration => "#duration",
            TemporalKind::Span => "#span",
        }
    }

    pub fn from_term_name(name: &str) -> Option<TemporalKind> {
        TemporalKind::ALL.into_iter().find(|k| k.term_name() == name)
    }

    /// The integer fields of the tuple the term carries, in order.
    pub fn fields(self) -> &'static [Field] {
        use Field::*;
        match self {
            TemporalKind::Date => &[I16, U8, U8],
            TemporalKind::Time => &[U8, U8, U8, U32],
            TemporalKind::DateTime => &[I16, U8, U8, U8, U8, U8, U32],
            TemporalKind::Timestamp | TemporalKind::Duration => &[I64, I32],
            TemporalKind::Span => &[I32, I32, I32, I32, I32, I32, I32],
        }
    }

    /// The value's size in bytes.
    pub fn size(self) -> usize {
        match self {
            TemporalKind::Date => size_of::<Date>(),
            TemporalKind::Time => size_of::<Time>(),
            TemporalKind::DateTime => size_of::<DateTime>(),
            TemporalKind::Timestamp => size_of::<Timestamp>(),
            TemporalKind::Duration => size_of::<Duration>(),
            TemporalKind::Span => size_of::<Span>(),
        }
    }
}

/// An integer field of a temporal value's tuple.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    U8,
    I16,
    U32,
    I32,
    I64,
}

impl Field {
    pub fn tag(self) -> crate::TyTag {
        match self {
            Field::U8 => crate::TyTag::U8,
            Field::I16 => crate::TyTag::I16,
            Field::U32 => crate::TyTag::U32,
            Field::I32 => crate::TyTag::I32,
            Field::I64 => crate::TyTag::I64,
        }
    }
}

/// A calendar date, proleptic Gregorian.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date {
    pub year: i16,
    /// 1 to 12.
    pub month: u8,
    /// 1 to the length of the month.
    pub day: u8,
}

/// A time of day on a wall clock, with no leap seconds.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Time {
    /// 0 to 23.
    pub hour: u8,
    /// 0 to 59.
    pub minute: u8,
    /// 0 to 59.
    pub second: u8,
    /// 0 to 999,999,999.
    pub nanos: u32,
}

/// A date and a time of day, with no time zone.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DateTime {
    pub date: Date,
    pub time: Time,
}

/// An instant, as seconds and nanoseconds since 1970-01-01T00:00:00Z.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp {
    pub secs: i64,
    /// 0 to 999,999,999, never negative: an instant before the epoch counts
    /// its seconds down and its nanoseconds up.
    pub nanos: i32,
}

/// An exact length of time, signed.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Duration {
    pub secs: i64,
    /// 0 to 999,999,999, never negative, as for [`Timestamp`]: -0.5s is
    /// `secs: -1, nanos: 500_000_000`. That keeps field-by-field order the
    /// order by length.
    pub nanos: i32,
}

/// A length of time in calendar units, whose exact length depends on where it
/// is measured from.
///
/// Every field has the same sign, or is zero, and none is `i32::MIN`, so that
/// every span has a negation. Spans are not balanced between units: `PT90M`
/// and `PT1H30M` are different spans.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Span {
    pub years: i32,
    pub months: i32,
    pub days: i32,
    pub hours: i32,
    pub minutes: i32,
    pub seconds: i32,
    /// -999,999,999 to 999,999,999.
    pub nanos: i32,
}

// ## Validation

pub fn is_leap_year(year: i16) -> bool {
    let y = year as i32;
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}

pub fn days_in_month(year: i16, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

impl Date {
    pub fn new(year: i16, month: u8, day: u8) -> Option<Date> {
        let date = Date { year, month, day };
        date.is_valid().then_some(date)
    }

    pub fn is_valid(&self) -> bool {
        (MIN_YEAR..=MAX_YEAR).contains(&self.year)
            && (1..=12).contains(&self.month)
            && self.day >= 1
            && self.day <= days_in_month(self.year, self.month)
    }

    /// Days since 1970-01-01, negative before it.
    pub fn to_epoch_days(&self) -> i64 {
        // Howard Hinnant's `days_from_civil`.
        let (y, m, d) = (self.year as i64, self.month as i64, self.day as i64);
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let mp = (m + 9) % 12;
        let doy = (153 * mp + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    /// The date `days` after 1970-01-01, if it is in range.
    pub fn from_epoch_days(days: i64) -> Option<Date> {
        // Howard Hinnant's `civil_from_days`.
        let z = days.checked_add(719_468)?;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
        let year = i16::try_from(y).ok()?;
        Date::new(year, m as u8, d as u8)
    }
}

impl Time {
    pub fn new(hour: u8, minute: u8, second: u8, nanos: u32) -> Option<Time> {
        let time = Time { hour, minute, second, nanos };
        time.is_valid().then_some(time)
    }

    pub fn is_valid(&self) -> bool {
        self.hour < 24 && self.minute < 60 && self.second < 60 && (self.nanos as i64) < NANOS_PER_SEC
    }

    /// Seconds since midnight.
    pub fn seconds_of_day(&self) -> i64 {
        self.hour as i64 * 3600 + self.minute as i64 * 60 + self.second as i64
    }

    pub fn from_seconds_of_day(secs: i64, nanos: u32) -> Option<Time> {
        if !(0..SECS_PER_DAY).contains(&secs) {
            return None;
        }
        Time::new((secs / 3600) as u8, (secs / 60 % 60) as u8, (secs % 60) as u8, nanos)
    }
}

impl DateTime {
    pub fn is_valid(&self) -> bool {
        self.date.is_valid() && self.time.is_valid()
    }

    /// The instant this wall-clock reading names in UTC.
    pub fn to_timestamp_utc(&self) -> Timestamp {
        Timestamp {
            secs: self.date.to_epoch_days() * SECS_PER_DAY + self.time.seconds_of_day(),
            nanos: self.time.nanos as i32,
        }
    }
}

impl Timestamp {
    /// The first instant in range, -9999-01-01T00:00:00Z.
    pub fn min() -> Timestamp {
        DateTime { date: Date { year: MIN_YEAR, month: 1, day: 1 }, time: Time::default() }
            .to_timestamp_utc()
    }

    /// The last instant in range, 9999-12-31T23:59:59.999999999Z.
    pub fn max() -> Timestamp {
        DateTime {
            date: Date { year: MAX_YEAR, month: 12, day: 31 },
            time: Time { hour: 23, minute: 59, second: 59, nanos: 999_999_999 },
        }
        .to_timestamp_utc()
    }

    pub fn is_valid(&self) -> bool {
        (0..NANOS_PER_SEC).contains(&(self.nanos as i64))
            && *self >= Timestamp::min()
            && *self <= Timestamp::max()
    }

    /// The time since 1970-01-01T00:00:00Z, which a timestamp's fields are.
    fn since_epoch(&self) -> Duration {
        Duration { secs: self.secs, nanos: self.nanos }
    }

    /// The instant `duration` after this one, if it is in range.
    pub fn checked_add(&self, duration: &Duration) -> Option<Timestamp> {
        self.since_epoch()
            .checked_add(duration)
            .map(|d| Timestamp { secs: d.secs, nanos: d.nanos })
            .filter(Timestamp::is_valid)
    }

    /// How long after `earlier` this is: negative when it is before.
    pub fn since(&self, earlier: &Timestamp) -> Duration {
        self.since_epoch()
            .checked_sub(&earlier.since_epoch())
            .expect("the time between two instants in range fits a duration")
    }

    /// The date and time this instant reads as in UTC.
    pub fn to_datetime_utc(&self) -> Option<DateTime> {
        let days = self.secs.div_euclid(SECS_PER_DAY);
        let secs = self.secs.rem_euclid(SECS_PER_DAY);
        Some(DateTime {
            date: Date::from_epoch_days(days)?,
            time: Time::from_seconds_of_day(secs, u32::try_from(self.nanos).ok()?)?,
        })
    }
}

impl Default for Time {
    fn default() -> Time {
        Time { hour: 0, minute: 0, second: 0, nanos: 0 }
    }
}

impl Duration {
    pub const ZERO: Duration = Duration { secs: 0, nanos: 0 };

    pub fn is_valid(&self) -> bool {
        (0..NANOS_PER_SEC).contains(&(self.nanos as i64))
    }

    /// The duration of `secs` seconds and `nanos` nanoseconds, both of the
    /// same sign, as a magnitude and sign come from a literal.
    pub fn from_signed_parts(negative: bool, secs: i64, nanos: u32) -> Option<Duration> {
        let total = (secs as i128) * NANOS_PER_SEC as i128 + nanos as i128;
        let total = if negative { -total } else { total };
        Duration::from_nanos(total)
    }

    pub fn from_nanos(total: i128) -> Option<Duration> {
        let secs = total.div_euclid(NANOS_PER_SEC as i128);
        let nanos = total.rem_euclid(NANOS_PER_SEC as i128);
        Some(Duration { secs: i64::try_from(secs).ok()?, nanos: nanos as i32 })
    }

    pub fn as_nanos(&self) -> i128 {
        self.secs as i128 * NANOS_PER_SEC as i128 + self.nanos as i128
    }

    /// `secs` seconds and `nanos` nanoseconds, the nanoseconds up to a second
    /// either side of `0..1e9`, if the seconds fit once they are carried.
    ///
    /// The arithmetic is on the two fields, with no product or quotient of a
    /// count of nanoseconds, which is both quicker and what lets Kani prove
    /// it (see botdocs/kani.md).
    fn from_parts(secs: i128, nanos: i32) -> Option<Duration> {
        let billion = NANOS_PER_SEC as i32;
        let (secs, nanos) = match nanos {
            n if n < 0 => (secs - 1, n + billion),
            n if n >= billion => (secs + 1, n - billion),
            n => (secs, n),
        };
        Some(Duration { secs: i64::try_from(secs).ok()?, nanos })
    }

    pub fn checked_add(&self, other: &Duration) -> Option<Duration> {
        Duration::from_parts(self.secs as i128 + other.secs as i128, self.nanos + other.nanos)
    }

    pub fn checked_sub(&self, other: &Duration) -> Option<Duration> {
        Duration::from_parts(self.secs as i128 - other.secs as i128, self.nanos - other.nanos)
    }

    pub fn checked_neg(&self) -> Option<Duration> {
        Duration::ZERO.checked_sub(self)
    }

    /// The duration as a span of hours, minutes and seconds, if the hours fit.
    pub fn to_span(&self) -> Option<Span> {
        // The magnitude's whole seconds and nanoseconds. Below zero the
        // nanoseconds count up toward the seconds, so -1.25s is
        // `(-2, 750_000_000)` and its magnitude `(1, 250_000_000)`; `!secs`
        // is `-secs - 1` and never overflows.
        let (secs, nanos) = match (self.secs < 0, self.nanos) {
            (false, n) => (self.secs as u64, n as u32),
            (true, 0) => (self.secs.unsigned_abs(), 0),
            (true, n) => (!self.secs as u64, (NANOS_PER_SEC as i32 - n) as u32),
        };
        IsoDuration {
            negative: self.secs < 0,
            hours: secs / 3600,
            minutes: secs / 60 % 60,
            seconds: secs % 60,
            nanos,
            ..IsoDuration::default()
        }
        .to_span()
        .ok()
    }
}

impl Span {
    pub fn fields(&self) -> [i32; 7] {
        [self.years, self.months, self.days, self.hours, self.minutes, self.seconds, self.nanos]
    }

    pub fn is_negative(&self) -> bool {
        self.fields().iter().any(|f| *f < 0)
    }

    pub fn is_valid(&self) -> bool {
        let fields = self.fields();
        let one_sign = fields.iter().all(|f| *f >= 0) || fields.iter().all(|f| *f <= 0);
        one_sign && !fields.contains(&i32::MIN) && (self.nanos as i64).abs() < NANOS_PER_SEC
    }

    /// Every field negated.
    pub fn negate(&self) -> Span {
        Span {
            years: -self.years,
            months: -self.months,
            days: -self.days,
            hours: -self.hours,
            minutes: -self.minutes,
            seconds: -self.seconds,
            nanos: -self.nanos,
        }
    }

    /// The span's exact length, if it has no unit of a day or longer, whose
    /// length depends on where it is measured from.
    pub fn to_duration(&self) -> Option<Duration> {
        let exact = self.years == 0 && self.months == 0 && self.days == 0;
        exact.then(|| {
            let secs = self.hours as i64 * 3600 + self.minutes as i64 * 60 + self.seconds as i64;
            Duration::from_parts(secs as i128, self.nanos).expect("an i64 of seconds holds any i32 count of hours")
        })
    }
}

/// A value of one of the six types.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Value {
    Date(Date),
    Time(Time),
    DateTime(DateTime),
    Timestamp(Timestamp),
    Duration(Duration),
    Span(Span),
}

impl Value {
    pub fn kind(&self) -> TemporalKind {
        match self {
            Value::Date(_) => TemporalKind::Date,
            Value::Time(_) => TemporalKind::Time,
            Value::DateTime(_) => TemporalKind::DateTime,
            Value::Timestamp(_) => TemporalKind::Timestamp,
            Value::Duration(_) => TemporalKind::Duration,
            Value::Span(_) => TemporalKind::Span,
        }
    }

    /// The fields of the value's tuple, in order, as [`TemporalKind::fields`]
    /// types them.
    pub fn fields(&self) -> Vec<i64> {
        match *self {
            Value::Date(d) => vec![d.year as i64, d.month as i64, d.day as i64],
            Value::Time(t) => vec![t.hour as i64, t.minute as i64, t.second as i64, t.nanos as i64],
            Value::DateTime(DateTime { date: d, time: t }) => vec![
                d.year as i64, d.month as i64, d.day as i64,
                t.hour as i64, t.minute as i64, t.second as i64, t.nanos as i64,
            ],
            Value::Timestamp(t) => vec![t.secs, t.nanos as i64],
            Value::Duration(d) => vec![d.secs, d.nanos as i64],
            Value::Span(s) => s.fields().iter().map(|f| *f as i64).collect(),
        }
    }

    /// Writes the value at `ptr`.
    ///
    /// # Safety
    ///
    /// `ptr` points at `self.kind().size()` writable bytes.
    pub unsafe fn write(&self, ptr: *mut u8) {
        unsafe {
            match *self {
                Value::Date(v) => (ptr as *mut Date).write_unaligned(v),
                Value::Time(v) => (ptr as *mut Time).write_unaligned(v),
                Value::DateTime(v) => (ptr as *mut DateTime).write_unaligned(v),
                Value::Timestamp(v) => (ptr as *mut Timestamp).write_unaligned(v),
                Value::Duration(v) => (ptr as *mut Duration).write_unaligned(v),
                Value::Span(v) => (ptr as *mut Span).write_unaligned(v),
            }
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Date(v) => v.fmt(f),
            Value::Time(v) => v.fmt(f),
            Value::DateTime(v) => v.fmt(f),
            Value::Timestamp(v) => v.fmt(f),
            Value::Duration(v) => v.fmt(f),
            Value::Span(v) => v.fmt(f),
        }
    }
}

// ## Reading ISO 8601

/// A temporal literal as written, before its type is known.
///
/// Every form but a duration names its type by its shape. A duration is a
/// [`Duration`] or a [`Span`] by the type it is checked against; see
/// [`IsoDuration`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Literal {
    Date(Date),
    Time(Time),
    DateTime(DateTime),
    Timestamp(Timestamp),
    Duration(IsoDuration),
}

impl Literal {
    /// The value the literal is as a `kind`: an error if the literal is of
    /// another kind, or is a duration too large for the kind.
    pub fn value(&self, kind: TemporalKind) -> Result<Value, ParseError> {
        match (*self, kind) {
            (Literal::Date(v), TemporalKind::Date) => Ok(Value::Date(v)),
            (Literal::Time(v), TemporalKind::Time) => Ok(Value::Time(v)),
            (Literal::DateTime(v), TemporalKind::DateTime) => Ok(Value::DateTime(v)),
            (Literal::Timestamp(v), TemporalKind::Timestamp) => Ok(Value::Timestamp(v)),
            (Literal::Duration(d), TemporalKind::Duration) => d.to_duration().map(Value::Duration),
            (Literal::Duration(d), TemporalKind::Span) => d.to_span().map(Value::Span),
            _ => Err(ParseError::OtherKind),
        }
    }
}

/// An ISO 8601 duration as written: one sign and a magnitude per unit.
///
/// Weeks are counted as seven days when read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct IsoDuration {
    pub negative: bool,
    pub years: u64,
    pub months: u64,
    pub days: u64,
    pub hours: u64,
    pub minutes: u64,
    pub seconds: u64,
    pub nanos: u32,
}

impl IsoDuration {
    /// Whether a unit of a day or longer is written.
    ///
    /// Such a duration has no exact length, so it is only a `span`.
    pub fn has_calendar_units(&self) -> bool {
        self.years != 0 || self.months != 0 || self.days != 0
    }

    pub fn to_duration(&self) -> Result<Duration, ParseError> {
        if self.has_calendar_units() {
            return Err(ParseError::CalendarUnitsInDuration);
        }
        let secs = (self.hours as i128) * 3600 + (self.minutes as i128) * 60 + self.seconds as i128;
        let total = secs * NANOS_PER_SEC as i128 + self.nanos as i128;
        let total = if self.negative { -total } else { total };
        Duration::from_nanos(total).ok_or(ParseError::OutOfRange)
    }

    pub fn to_span(&self) -> Result<Span, ParseError> {
        let field = |v: u64| -> Result<i32, ParseError> {
            let v = i32::try_from(v).map_err(|_| ParseError::OutOfRange)?;
            Ok(if self.negative { -v } else { v })
        };
        Ok(Span {
            years: field(self.years)?,
            months: field(self.months)?,
            days: field(self.days)?,
            hours: field(self.hours)?,
            minutes: field(self.minutes)?,
            seconds: field(self.seconds)?,
            nanos: field(self.nanos as u64)?,
        })
    }
}

/// Why a temporal literal does not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ParseError {
    /// The text is no form of temporal literal.
    Malformed,
    /// It has the shape of one but names no such date or time: a month 13, a
    /// February 30, an hour 24, a leap second.
    Invalid,
    /// A year past -9999 to 9999, or a field too large for its type.
    OutOfRange,
    /// A duration with a day or longer unit, checked against `duration`.
    CalendarUnitsInDuration,
    /// A literal of one temporal type read as another: a date as a time.
    OtherKind,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            ParseError::Malformed => "malformed temporal literal",
            ParseError::Invalid => "no such date or time",
            ParseError::OutOfRange => "temporal value out of range",
            ParseError::CalendarUnitsInDuration =>
                "a duration has no years, months, weeks or days (that is a `span`)",
            ParseError::OtherKind => "a literal of another temporal type",
        };
        f.write_str(msg)
    }
}

/// Reads a temporal literal, the text after its `#`.
pub fn parse(text: &str) -> Result<Literal, ParseError> {
    let mut cursor = Cursor { bytes: text.as_bytes(), at: 0 };
    let literal = cursor.literal()?;
    if cursor.at != cursor.bytes.len() {
        return Err(ParseError::Malformed);
    }
    Ok(literal)
}

struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.at + offset).copied()
    }

    fn eat(&mut self, byte: u8) -> bool {
        if self.peek() == Some(byte) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, byte: u8) -> Result<(), ParseError> {
        if self.eat(byte) { Ok(()) } else { Err(ParseError::Malformed) }
    }

    /// Exactly `n` digits.
    fn digits(&mut self, n: usize) -> Result<u64, ParseError> {
        let mut value = 0u64;
        for _ in 0..n {
            match self.peek() {
                Some(b @ b'0'..=b'9') => {
                    value = value * 10 + (b - b'0') as u64;
                    self.at += 1;
                }
                _ => return Err(ParseError::Malformed),
            }
        }
        Ok(value)
    }

    /// One or more digits.
    fn number(&mut self) -> Result<u64, ParseError> {
        let start = self.at;
        let mut value = 0u64;
        while let Some(b @ b'0'..=b'9') = self.peek() {
            value = value
                .checked_mul(10)
                .and_then(|v| v.checked_add((b - b'0') as u64))
                .ok_or(ParseError::OutOfRange)?;
            self.at += 1;
        }
        if self.at == start { Err(ParseError::Malformed) } else { Ok(value) }
    }

    /// A fraction after its `.` or `,`: one to nine digits, as nanoseconds.
    fn fraction(&mut self) -> Result<u32, ParseError> {
        let start = self.at;
        let mut nanos = 0u32;
        while let Some(b @ b'0'..=b'9') = self.peek() {
            if self.at - start == 9 {
                return Err(ParseError::Malformed);
            }
            nanos = nanos * 10 + (b - b'0') as u32;
            self.at += 1;
        }
        let len = self.at - start;
        if len == 0 {
            return Err(ParseError::Malformed);
        }
        Ok(nanos * 10u32.pow(9 - len as u32))
    }

    fn literal(&mut self) -> Result<Literal, ParseError> {
        match (self.peek(), self.peek_at(1)) {
            (Some(b'P'), _) | (Some(b'-'), Some(b'P')) => return self.duration().map(Literal::Duration),
            _ => {}
        }
        // A time is `HH:`, a date `YYYY-` or a signed six-digit year.
        if self.peek_at(2) == Some(b':') {
            return self.time().map(Literal::Time);
        }
        let date = self.date()?;
        if !self.eat(b'T') {
            return Ok(Literal::Date(date));
        }
        let time = self.time()?;
        let datetime = DateTime { date, time };
        if self.eat(b'Z') {
            return timestamp(datetime, 0).map(Literal::Timestamp);
        }
        match self.peek() {
            Some(sign @ (b'+' | b'-')) => {
                self.at += 1;
                let hours = self.digits(2)? as i64;
                self.expect(b':')?;
                let minutes = self.digits(2)? as i64;
                if hours > 23 || minutes > 59 {
                    return Err(ParseError::Invalid);
                }
                let offset = hours * 3600 + minutes * 60;
                let offset = if sign == b'-' { -offset } else { offset };
                timestamp(datetime, offset).map(Literal::Timestamp)
            }
            _ => Ok(Literal::DateTime(datetime)),
        }
    }

    fn date(&mut self) -> Result<Date, ParseError> {
        let year = match self.peek() {
            Some(sign @ (b'+' | b'-')) => {
                self.at += 1;
                let y = self.digits(6)? as i64;
                if sign == b'-' { -y } else { y }
            }
            _ => self.digits(4)? as i64,
        };
        self.expect(b'-')?;
        let month = self.digits(2)?;
        self.expect(b'-')?;
        let day = self.digits(2)?;
        if !(MIN_YEAR as i64..=MAX_YEAR as i64).contains(&year) {
            return Err(ParseError::OutOfRange);
        }
        Date::new(year as i16, month as u8, day as u8).ok_or(ParseError::Invalid)
    }

    fn time(&mut self) -> Result<Time, ParseError> {
        let hour = self.digits(2)?;
        self.expect(b':')?;
        let minute = self.digits(2)?;
        self.expect(b':')?;
        let second = self.digits(2)?;
        let nanos = if self.eat(b'.') { self.fraction()? } else { 0 };
        if hour > 23 || minute > 59 || second > 59 {
            return Err(ParseError::Invalid);
        }
        Ok(Time { hour: hour as u8, minute: minute as u8, second: second as u8, nanos })
    }

    /// `[-]P[nY][nM][nW][nD][T[nH][nM][n[.f]S]]`, with at least one unit, and a
    /// fraction on the seconds only.
    fn duration(&mut self) -> Result<IsoDuration, ParseError> {
        let mut d = IsoDuration { negative: self.eat(b'-'), ..IsoDuration::default() };
        self.expect(b'P')?;
        let mut any = false;
        let mut rank = 0;
        let mut weeks = 0u64;
        while self.peek().is_some_and(|b| b.is_ascii_digit()) {
            let n = self.number()?;
            let (unit_rank, slot) = match self.peek() {
                Some(b'Y') => (1, &mut d.years),
                Some(b'M') => (2, &mut d.months),
                Some(b'W') => (3, &mut weeks),
                Some(b'D') => (4, &mut d.days),
                _ => return Err(ParseError::Malformed),
            };
            if unit_rank <= rank {
                return Err(ParseError::Malformed);
            }
            rank = unit_rank;
            *slot = n;
            self.at += 1;
            any = true;
        }
        d.days = weeks
            .checked_mul(7)
            .and_then(|w| w.checked_add(d.days))
            .ok_or(ParseError::OutOfRange)?;
        if self.eat(b'T') {
            let mut rank = 0;
            let mut any_time = false;
            while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                let n = self.number()?;
                if self.eat(b'.') {
                    d.nanos = self.fraction()?;
                    self.expect(b'S')?;
                    d.seconds = n;
                    any_time = true;
                    break;
                }
                let (unit_rank, slot) = match self.peek() {
                    Some(b'H') => (1, &mut d.hours),
                    Some(b'M') => (2, &mut d.minutes),
                    Some(b'S') => (3, &mut d.seconds),
                    _ => return Err(ParseError::Malformed),
                };
                if unit_rank <= rank {
                    return Err(ParseError::Malformed);
                }
                rank = unit_rank;
                *slot = n;
                self.at += 1;
                any_time = true;
            }
            if !any_time {
                return Err(ParseError::Malformed);
            }
            any = true;
        }
        if !any {
            return Err(ParseError::Malformed);
        }
        Ok(d)
    }
}

/// The instant a wall-clock reading names at a UTC offset in seconds.
fn timestamp(datetime: DateTime, offset: i64) -> Result<Timestamp, ParseError> {
    let local = datetime.to_timestamp_utc();
    let ts = Timestamp { secs: local.secs - offset, nanos: local.nanos };
    if ts.is_valid() { Ok(ts) } else { Err(ParseError::OutOfRange) }
}

// ## Writing ISO 8601
//
// Every form is the one `parse` reads, without its `#`, and subsecond digits
// are trimmed to the fewest that say the value.

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if (0..=9999).contains(&self.year) {
            write!(f, "{:04}", self.year)?;
        } else {
            let sign = if self.year < 0 { '-' } else { '+' };
            write!(f, "{sign}{:06}", (self.year as i32).abs())?;
        }
        write!(f, "-{:02}-{:02}", self.month, self.day)
    }
}

fn write_fraction(f: &mut fmt::Formatter<'_>, nanos: u32) -> fmt::Result {
    if nanos == 0 {
        return Ok(());
    }
    let digits = format!("{nanos:09}");
    write!(f, ".{}", digits.trim_end_matches('0'))
}

impl fmt::Display for Time {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}:{:02}:{:02}", self.hour, self.minute, self.second)?;
        write_fraction(f, self.nanos)
    }
}

impl fmt::Display for DateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}T{}", self.date, self.time)
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.to_datetime_utc() {
            Some(dt) => write!(f, "{dt}Z"),
            // Only a value no literal or rider function makes; shown rather
            // than refused, since printing is how one is found.
            None => write!(f, "<invalid timestamp {}s {}ns>", self.secs, self.nanos),
        }
    }
}

impl fmt::Display for Duration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let total = self.as_nanos();
        let negative = total < 0;
        let magnitude = total.unsigned_abs();
        let nanos = (magnitude % NANOS_PER_SEC as u128) as u32;
        let secs = magnitude / NANOS_PER_SEC as u128;
        if negative {
            f.write_str("-")?;
        }
        f.write_str("PT")?;
        let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
        if h != 0 {
            write!(f, "{h}H")?;
        }
        if m != 0 {
            write!(f, "{m}M")?;
        }
        if s != 0 || nanos != 0 || (h == 0 && m == 0) {
            write!(f, "{s}")?;
            write_fraction(f, nanos)?;
            f.write_str("S")?;
        }
        Ok(())
    }
}

impl fmt::Display for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let abs = |v: i32| v.unsigned_abs();
        if self.is_negative() {
            f.write_str("-")?;
        }
        f.write_str("P")?;
        for (v, unit) in [(self.years, 'Y'), (self.months, 'M'), (self.days, 'D')] {
            if v != 0 {
                write!(f, "{}{unit}", abs(v))?;
            }
        }
        let time = [self.hours, self.minutes, self.seconds, self.nanos];
        let date_empty = self.years == 0 && self.months == 0 && self.days == 0;
        if time.iter().any(|v| *v != 0) || date_empty {
            f.write_str("T")?;
            for (v, unit) in [(self.hours, 'H'), (self.minutes, 'M')] {
                if v != 0 {
                    write!(f, "{}{unit}", abs(v))?;
                }
            }
            if self.seconds != 0 || self.nanos != 0 || time.iter().all(|v| *v == 0) {
                write!(f, "{}", abs(self.seconds))?;
                write_fraction(f, abs(self.nanos))?;
                f.write_str("S")?;
            }
        }
        Ok(())
    }
}

impl fmt::Display for IsoDuration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.negative {
            f.write_str("-")?;
        }
        f.write_str("P")?;
        for (v, unit) in [(self.years, 'Y'), (self.months, 'M'), (self.days, 'D')] {
            if v != 0 {
                write!(f, "{v}{unit}")?;
            }
        }
        let time_empty = self.hours == 0 && self.minutes == 0 && self.seconds == 0 && self.nanos == 0;
        if !time_empty || !self.has_calendar_units() {
            f.write_str("T")?;
            for (v, unit) in [(self.hours, 'H'), (self.minutes, 'M')] {
                if v != 0 {
                    write!(f, "{v}{unit}")?;
                }
            }
            if self.seconds != 0 || self.nanos != 0 || (self.hours == 0 && self.minutes == 0) {
                write!(f, "{}", self.seconds)?;
                write_fraction(f, self.nanos)?;
                f.write_str("S")?;
            }
        }
        Ok(())
    }
}

/// The literal as it reads back, without its `#`.
impl fmt::Display for Literal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Literal::Date(v) => v.fmt(f),
            Literal::Time(v) => v.fmt(f),
            Literal::DateTime(v) => v.fmt(f),
            Literal::Timestamp(v) => v.fmt(f),
            Literal::Duration(v) => v.fmt(f),
        }
    }
}

/// Reads the value of `kind` at `ptr`.
///
/// # Safety
///
/// `ptr` points at `kind.size()` readable bytes.
pub unsafe fn read(kind: TemporalKind, ptr: *const u8) -> Value {
    unsafe {
        match kind {
            TemporalKind::Date => Value::Date((ptr as *const Date).read_unaligned()),
            TemporalKind::Time => Value::Time((ptr as *const Time).read_unaligned()),
            TemporalKind::DateTime => Value::DateTime((ptr as *const DateTime).read_unaligned()),
            TemporalKind::Timestamp => Value::Timestamp((ptr as *const Timestamp).read_unaligned()),
            TemporalKind::Duration => Value::Duration((ptr as *const Duration).read_unaligned()),
            TemporalKind::Span => Value::Span((ptr as *const Span).read_unaligned()),
        }
    }
}

/// Writes the value of `kind` at `ptr` in its literal form, `#` included.
///
/// # Safety
///
/// As for [`read`].
pub unsafe fn write_literal(kind: TemporalKind, ptr: *const u8, out: &mut String) {
    use std::fmt::Write;
    write!(out, "#{}", unsafe { read(kind, ptr) }).expect("writing to a String");
}

impl Value {
    pub fn is_valid(&self) -> bool {
        match self {
            Value::Date(v) => v.is_valid(),
            Value::Time(v) => v.is_valid(),
            Value::DateTime(v) => v.is_valid(),
            Value::Timestamp(v) => v.is_valid(),
            Value::Duration(v) => v.is_valid(),
            Value::Span(v) => v.is_valid(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(text: &str) {
        let literal = parse(text).unwrap_or_else(|e| panic!("{text}: {e}"));
        let printed = match literal {
            Literal::Date(d) => d.to_string(),
            Literal::Time(t) => t.to_string(),
            Literal::DateTime(dt) => dt.to_string(),
            Literal::Timestamp(ts) => ts.to_string(),
            Literal::Duration(d) if d.has_calendar_units() => d.to_span().unwrap().to_string(),
            Literal::Duration(d) => d.to_duration().unwrap().to_string(),
        };
        assert_eq!(printed, text);
    }

    #[test]
    fn literals_round_trip() {
        for text in [
            "2024-06-19",
            "0001-01-01",
            "-000044-03-15",
            "9999-12-31",
            "14:30:00",
            "14:30:00.123456789",
            "00:00:00.5",
            "2024-06-19T14:30:00",
            "2024-06-19T14:30:00.5",
            "2024-06-19T14:30:00Z",
            "2024-06-19T14:30:00.123456789Z",
            "1969-12-31T23:59:59.5Z",
            "PT1H30M",
            "-PT5S",
            "PT0S",
            "PT0.25S",
            "-PT0.5S",
            "P1Y2M3DT4H5M6S",
            "-P1Y",
            "P3D",
        ] {
            round_trip(text);
        }
    }

    #[test]
    fn offsets_normalize_to_utc() {
        let Literal::Timestamp(ts) = parse("2024-06-19T14:30:00-04:00").unwrap() else { panic!() };
        assert_eq!(ts.to_string(), "2024-06-19T18:30:00Z");
    }

    #[test]
    fn spans_keep_their_units() {
        let Literal::Duration(d) = parse("PT90M").unwrap() else { panic!() };
        assert_eq!(d.to_span().unwrap().to_string(), "PT90M");
        assert_eq!(d.to_duration().unwrap().to_string(), "PT1H30M");
    }

    #[test]
    fn weeks_are_days() {
        let Literal::Duration(d) = parse("P2W1D").unwrap() else { panic!() };
        assert_eq!(d.to_span().unwrap().to_string(), "P15D");
    }

    #[test]
    fn refused() {
        use ParseError::*;
        for (text, err) in [
            ("2024-13-01", Invalid),
            ("2023-02-29", Invalid),
            ("24:00:00", Invalid),
            ("23:59:60", Invalid),
            ("14:30", Malformed),
            ("2024-6-19", Malformed),
            ("P", Malformed),
            ("PT", Malformed),
            ("P1M1Y", Malformed),
            ("PT1.5H", Malformed),
            ("10000-01-01", Malformed),
            ("+010000-01-01", OutOfRange),
            ("14:30:00.1234567891", Malformed),
        ] {
            assert_eq!(parse(text), Err(err), "{text}");
        }
        let Literal::Duration(d) = parse("P1D").unwrap() else { panic!() };
        assert_eq!(d.to_duration(), Err(CalendarUnitsInDuration));
    }

    #[test]
    fn negative_durations_floor() {
        let Literal::Duration(d) = parse("-PT0.5S").unwrap() else { panic!() };
        assert_eq!(d.to_duration().unwrap(), Duration { secs: -1, nanos: 500_000_000 });
    }

    #[test]
    fn field_order_is_chronological() {
        let parse_ts = |t: &str| match parse(t).unwrap() { Literal::Timestamp(ts) => ts, _ => panic!() };
        assert!(parse_ts("1969-12-31T23:59:59.5Z") < parse_ts("1970-01-01T00:00:00Z"));
        let dur = |t: &str| match parse(t).unwrap() { Literal::Duration(d) => d.to_duration().unwrap(), _ => panic!() };
        assert!(dur("-PT1.5S") < dur("-PT1S"));
        assert!(dur("-PT0.5S") < dur("PT0S"));
        let span = |t: &str| match parse(t).unwrap() { Literal::Duration(d) => d.to_span().unwrap(), _ => panic!() };
        assert!(span("-P2Y") < span("-P1Y"));
        assert!(span("-P1Y") < span("P1M"));
        assert!(span("P1M") < span("P1Y"));
    }

    #[test]
    fn epoch_days() {
        assert_eq!(Date::new(1970, 1, 1).unwrap().to_epoch_days(), 0);
        for days in [-4_371_587i64, -719_468, -1, 0, 1, 19_893, 2_932_896] {
            let date = Date::from_epoch_days(days).unwrap();
            assert_eq!(date.to_epoch_days(), days);
        }
    }

    /// Every date in range, in field order, is the day after the one before,
    /// and reads back from its day count; the days either side of the range
    /// are no date. So a date's field order is its order in time, which is
    /// what `<` on dates compares, and the two conversions are inverses over
    /// the whole range. Seven million dates, which is quicker to walk than to
    /// prove. Not under Miri, where it is hours of arithmetic with no unsafe
    /// code in it.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn every_date_follows_the_one_before() {
        let first = Date::new(MIN_YEAR, 1, 1).unwrap().to_epoch_days();
        let mut expected = first;
        let mut previous: Option<Date> = None;
        for year in MIN_YEAR..=MAX_YEAR {
            for month in 1..=12 {
                for day in 1..=days_in_month(year, month) {
                    let date = Date::new(year, month, day).unwrap();
                    assert_eq!(date.to_epoch_days(), expected, "{date}");
                    assert_eq!(Date::from_epoch_days(expected), Some(date));
                    assert!(previous.is_none_or(|p| p < date));
                    previous = Some(date);
                    expected += 1;
                }
            }
        }
        assert_eq!(Date::from_epoch_days(first - 1), None);
        assert_eq!(Date::from_epoch_days(expected), None);
        assert_eq!(Date::new(0, 2, 29).map(|d| d.day), Some(29));
        assert_eq!(Date::new(1900, 2, 29), None);
    }

    /// A duration's span has its length, on each side of zero, a second's
    /// edges and the hours' limit; Kani proves the span valid and that there
    /// is one exactly within the limit, but not the length.
    #[test]
    fn durations_read_back_as_spans() {
        const LIMIT: i64 = (i32::MAX as i64 + 1) * 3600;
        let d = |secs, nanos| Duration { secs, nanos };
        for duration in [
            d(0, 0), d(0, 1), d(-1, 999_999_999), d(-1, 0), d(-2, 750_000_000), d(5400, 0),
            d(LIMIT - 1, 999_999_999), d(-LIMIT, 1), d(-LIMIT + 1, 0),
        ] {
            let span = duration.to_span().unwrap_or_else(|| panic!("{duration:?} has a span"));
            assert_eq!(span.to_duration(), Some(duration), "{span:?}");
        }
        assert_eq!(d(-2, 750_000_000).to_span().unwrap().nanos, -250_000_000);
        for duration in [d(LIMIT, 0), d(-LIMIT, 0), d(i64::MIN, 0), d(i64::MAX, 999_999_999)] {
            assert_eq!(duration.to_span(), None, "{duration:?}");
        }
    }

    #[test]
    fn layouts() {
        assert_eq!((size_of::<Date>(), align_of::<Date>()), (4, 2));
        assert_eq!((size_of::<Time>(), align_of::<Time>()), (8, 4));
        assert_eq!((size_of::<DateTime>(), align_of::<DateTime>()), (12, 4));
        assert_eq!((size_of::<Timestamp>(), align_of::<Timestamp>()), (16, 8));
        assert_eq!((size_of::<Duration>(), align_of::<Duration>()), (16, 8));
        assert_eq!((size_of::<Span>(), align_of::<Span>()), (28, 4));
    }
}

#[cfg(kani)]
mod kani_proofs {
    //! Bounded proofs of the temporal arithmetic, for every valid value; see
    //! botdocs/kani.md. Dates are walked exhaustively by a unit test instead,
    //! there being only seven million.
    //!
    //! No specification here multiplies or divides a count of nanoseconds:
    //! a 128-bit multiplier does not finish. They are stated as inverses,
    //! validity, and comparisons with constants instead.

    use super::*;

    fn any_duration() -> Duration {
        let d = Duration { secs: kani::any(), nanos: kani::any() };
        kani::assume(d.is_valid());
        d
    }

    fn any_time() -> Time {
        let t = Time { hour: kani::any(), minute: kani::any(), second: kani::any(), nanos: kani::any() };
        kani::assume(t.is_valid());
        t
    }

    /// A valid timestamp, its range written as constants, which
    /// `timestamp_range_is_the_date_range` holds to `Timestamp::min` and
    /// `max`.
    fn any_timestamp() -> Timestamp {
        let t = Timestamp { secs: kani::any(), nanos: kani::any() };
        kani::assume((MIN_TIMESTAMP_SECS..=MAX_TIMESTAMP_SECS).contains(&t.secs));
        kani::assume((0..NANOS_PER_SEC as i32).contains(&t.nanos));
        t
    }

    const MIN_TIMESTAMP_SECS: i64 = -377_705_116_800;
    const MAX_TIMESTAMP_SECS: i64 = 253_402_300_799;

    fn any_span() -> Span {
        let s = Span {
            years: kani::any(),
            months: kani::any(),
            days: kani::any(),
            hours: kani::any(),
            minutes: kani::any(),
            seconds: kani::any(),
            nanos: kani::any(),
        };
        kani::assume(s.is_valid());
        s
    }

    #[kani::proof]
    fn timestamp_range_is_the_date_range() {
        assert_eq!(Timestamp::min(), Timestamp { secs: MIN_TIMESTAMP_SECS, nanos: 0 });
        assert_eq!(Timestamp::max(), Timestamp { secs: MAX_TIMESTAMP_SECS, nanos: 999_999_999 });
    }

    /// A time's field order is its order through the day, which is what `<`
    /// on times compares.
    #[kani::proof]
    fn time_order_is_time_of_day() {
        let (a, b) = (any_time(), any_time());
        let of_day = |t: &Time| (t.seconds_of_day(), t.nanos);
        assert_eq!(a.cmp(&b), of_day(&a).cmp(&of_day(&b)));
        assert!((0..SECS_PER_DAY).contains(&a.seconds_of_day()));
    }

    /// The sum and difference of two durations are valid, and undo each
    /// other; and one is refused only where no duration is the answer.
    #[kani::proof]
    fn duration_sum_and_difference_undo_each_other() {
        let (a, b) = (any_duration(), any_duration());
        match a.checked_add(&b) {
            Some(sum) => {
                assert!(sum.is_valid());
                assert_eq!(sum.checked_sub(&b), Some(a));
            }
            None => {
                let r = any_duration();
                assert_ne!(r.checked_sub(&b), Some(a));
            }
        }
        match a.checked_sub(&b) {
            Some(difference) => {
                assert!(difference.is_valid());
                assert_eq!(difference.checked_add(&b), Some(a));
            }
            None => {
                let r = any_duration();
                assert_ne!(r.checked_add(&b), Some(a));
            }
        }
    }

    /// Every duration but the most negative has a negation, valid, which
    /// negates back, and is on the other side of zero.
    #[kani::proof]
    fn duration_negation_undoes_itself() {
        let d = any_duration();
        match d.checked_neg() {
            Some(n) => {
                assert!(n.is_valid());
                assert_eq!(n.checked_neg(), Some(d));
                assert_eq!(n.cmp(&Duration::ZERO), Duration::ZERO.cmp(&d));
            }
            None => assert_eq!(d, Duration { secs: i64::MIN, nanos: 0 }),
        }
    }

    /// The time between any two valid timestamps is a duration, so `since`
    /// never panics, and adding it back gives the later one. A timestamp's
    /// order is the sign of the time between.
    #[kani::proof]
    fn since_never_panics() {
        let (a, b) = (any_timestamp(), any_timestamp());
        let between = a.since(&b);
        assert!(between.is_valid());
        assert_eq!(b.checked_add(&between), Some(a));
        assert_eq!(a.cmp(&b), between.cmp(&Duration::ZERO));
    }

    /// A valid span has a valid negation, which negates back.
    #[kani::proof]
    #[kani::unwind(8)]
    fn span_negation_is_valid() {
        let s = any_span();
        let n = s.negate();
        assert!(n.is_valid());
        assert_eq!(n.negate(), s);
    }

    /// A span has a duration exactly when it has no calendar units, so
    /// `Span::to_duration` never panics, and a valid one.
    #[kani::proof]
    #[kani::unwind(8)]
    fn span_to_duration_never_panics() {
        let s = any_span();
        let exact = s.years == 0 && s.months == 0 && s.days == 0;
        let d = s.to_duration();
        assert_eq!(d.is_some(), exact);
        assert!(d.is_none_or(|d| d.is_valid()));
    }

    /// A duration has a span exactly when it is shorter than `i32::MAX + 1`
    /// hours either way, and the span is valid.
    ///
    /// That the span has the duration's length is left to the unit tests:
    /// holding the division by 3600 to the multiplication back is a
    /// multiplier equivalence, which did not finish in half an hour.
    #[kani::proof]
    #[kani::unwind(8)]
    fn duration_to_span_is_valid() {
        const TOO_MANY_HOURS: i64 = (i32::MAX as i64 + 1) * 3600;
        let d = any_duration();
        let fits = Duration { secs: -TOO_MANY_HOURS, nanos: 0 } < d && d < Duration { secs: TOO_MANY_HOURS, nanos: 0 };
        let s = d.to_span();
        assert_eq!(s.is_some(), fits);
        assert!(s.is_none_or(|s| s.is_valid()));
    }

    /// No day count overflows the conversion to a date, and a date it gives
    /// is valid.
    #[kani::proof]
    fn from_epoch_days_never_overflows() {
        let days: i64 = kani::any();
        if let Some(date) = Date::from_epoch_days(days) {
            assert!(date.is_valid());
        }
    }

    /// Every valid timestamp reads as a datetime that names it, so printing
    /// one and `timestamp.to_datetime_utc` never fail on a valid value.
    #[kani::proof]
    fn timestamps_read_as_datetimes() {
        let t = any_timestamp();
        let dt = t.to_datetime_utc();
        assert!(dt.is_some());
        assert_eq!(dt.unwrap().to_timestamp_utc(), t);
    }
}

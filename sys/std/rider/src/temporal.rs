//! The temporal types: construction, fields, conversions and arithmetic.
//!
//! The values are `rtdt::temporal`'s structs, laid out as the terms the
//! compiler carries them as. What needs no calendar is done on them directly;
//! adding a span to a date and measuring the span between two is done in
//! `jiff`, converting at the boundary. Every value handed in is valid, the
//! language making none that is not, so a conversion into jiff that fails is
//! a bug rather than an answer.

use datalove_rtdt as rtdt;
use datalove_rti::LocalRtHandle;
use datalove_rti::rider_helpers;
use rtdt::temporal::{self, Date, DateTime, Duration, Span, Time, Timestamp, TemporalKind, Value};
use std::mem::MaybeUninit;

use crate::{write_string_result, OK};

type Td = rtdt::TyDesc;

unsafe fn some_or_none<T: Copy>(out: rtdt::AnyOut<'_>, value: Option<T>) -> u8 {
    unsafe {
        match value {
            Some(v) => rider_helpers::write_option_some(out, v),
            None => rider_helpers::write_option_none(out),
        }
    }
    OK
}

fn jiff_date(d: Date) -> jiff::civil::Date {
    jiff::civil::Date::new(d.year, d.month as i8, d.day as i8).expect("a valid date")
}

fn from_jiff_date(d: jiff::civil::Date) -> Option<Date> {
    Date::new(d.year(), d.month() as u8, d.day() as u8)
}

fn jiff_datetime(dt: DateTime) -> jiff::civil::DateTime {
    let t = dt.time;
    let time = jiff::civil::Time::new(t.hour as i8, t.minute as i8, t.second as i8, t.nanos as i32)
        .expect("a valid time");
    jiff::civil::DateTime::from_parts(jiff_date(dt.date), time)
}

fn from_jiff_datetime(dt: jiff::civil::DateTime) -> Option<DateTime> {
    Some(DateTime {
        date: from_jiff_date(dt.date())?,
        time: Time::new(dt.hour() as u8, dt.minute() as u8, dt.second() as u8, dt.subsec_nanosecond() as u32)?,
    })
}

/// The span in jiff's terms, if it fits jiff's limits on each unit.
fn jiff_span(s: Span) -> Option<jiff::Span> {
    jiff::Span::new()
        .try_years(s.years as i64).ok()?
        .try_months(s.months as i64).ok()?
        .try_days(s.days as i64).ok()?
        .try_hours(s.hours as i64).ok()?
        .try_minutes(s.minutes as i64).ok()?
        .try_seconds(s.seconds as i64).ok()?
        .try_nanoseconds(s.nanos as i64).ok()
}

fn from_jiff_span(s: jiff::Span) -> Span {
    let field = |v: i64| i32::try_from(v).expect("a span between dates in range fits");
    Span {
        years: field(s.get_years() as i64),
        months: field(s.get_months() as i64),
        days: field(s.get_days() as i64 + s.get_weeks() as i64 * 7),
        hours: field(s.get_hours() as i64),
        minutes: field(s.get_minutes()),
        seconds: field(s.get_seconds()),
        nanos: field(s.get_milliseconds() * 1_000_000 + s.get_microseconds() * 1_000 + s.get_nanoseconds()),
    }
}

/// Reads the text of a value of `kind`, with or without its `#`.
fn parse(text: &rtdt::String, kind: TemporalKind) -> Option<Value> {
    let text = text.as_str();
    let text = text.strip_prefix('#').unwrap_or(text);
    temporal::parse(text).ok()?.value(kind).ok()
}

// --- date ---

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__date_from_ymd(
    _rt: LocalRtHandle,
    year: &i16, _: &Td, month: &u8, _: &Td, day: &u8, _: &Td,
    out: rtdt::AnyOut<'_>, _: &Td,
) -> u8 {
    unsafe { some_or_none(out, Date::new(*year, *month, *day)) }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__date_year(
    _rt: LocalRtHandle, d: &Date, _: &Td, out: &mut MaybeUninit<i16>, _: &Td,
) -> u8 {
    out.write(d.year);
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__date_month(
    _rt: LocalRtHandle, d: &Date, _: &Td, out: &mut MaybeUninit<u8>, _: &Td,
) -> u8 {
    out.write(d.month);
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__date_day(
    _rt: LocalRtHandle, d: &Date, _: &Td, out: &mut MaybeUninit<u8>, _: &Td,
) -> u8 {
    out.write(d.day);
    OK
}

/// ISO 8601's numbering: Monday is 1 and Sunday 7.
#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__date_weekday(
    _rt: LocalRtHandle, d: &Date, _: &Td, out: &mut MaybeUninit<u8>, _: &Td,
) -> u8 {
    // 1970-01-01 was a Thursday.
    out.write(((d.to_epoch_days() + 3).rem_euclid(7) + 1) as u8);
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__date_day_of_year(
    _rt: LocalRtHandle, d: &Date, _: &Td, out: &mut MaybeUninit<u16>, _: &Td,
) -> u8 {
    let first = Date { year: d.year, month: 1, day: 1 };
    out.write((d.to_epoch_days() - first.to_epoch_days() + 1) as u16);
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__date_to_epoch_days(
    _rt: LocalRtHandle, d: &Date, _: &Td, out: &mut MaybeUninit<i64>, _: &Td,
) -> u8 {
    out.write(d.to_epoch_days());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__date_from_epoch_days(
    _rt: LocalRtHandle, days: &i64, _: &Td, out: rtdt::AnyOut<'_>, _: &Td,
) -> u8 {
    unsafe { some_or_none(out, Date::from_epoch_days(*days)) }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__date_add_span(
    _rt: LocalRtHandle, d: &Date, _: &Td, s: &Span, _: &Td, out: rtdt::AnyOut<'_>, _: &Td,
) -> u8 {
    let sum = jiff_span(*s)
        .and_then(|s| jiff_date(*d).checked_add(s).ok())
        .and_then(from_jiff_date);
    unsafe { some_or_none(out, sum) }
}

/// The span from `self` to `other` in years, months and days.
#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__date_until(
    _rt: LocalRtHandle, d: &Date, _: &Td, other: &Date, _: &Td, out: &mut MaybeUninit<Span>, _: &Td,
) -> u8 {
    let span = jiff_date(*d)
        .until((jiff::Unit::Year, jiff_date(*other)))
        .expect("the span between two dates in range");
    out.write(from_jiff_span(span));
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__date_to_string(
    rt: LocalRtHandle, d: &Date, _: &Td, out: &mut MaybeUninit<rtdt::String>, out_td: &Td,
) -> u8 {
    unsafe { write_string_result(rt, out, out_td, &d.to_string()) }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__date_parse(
    _rt: LocalRtHandle, text: &rtdt::String, _: &Td, out: rtdt::AnyOut<'_>, _: &Td,
) -> u8 {
    let value = match parse(text, TemporalKind::Date) {
        Some(Value::Date(d)) => Some(d),
        _ => None,
    };
    unsafe { some_or_none(out, value) }
}

// --- time ---

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__time_from_hms(
    _rt: LocalRtHandle,
    hour: &u8, _: &Td, minute: &u8, _: &Td, second: &u8, _: &Td, nanos: &u32, _: &Td,
    out: rtdt::AnyOut<'_>, _: &Td,
) -> u8 {
    unsafe { some_or_none(out, Time::new(*hour, *minute, *second, *nanos)) }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__time_hour(
    _rt: LocalRtHandle, t: &Time, _: &Td, out: &mut MaybeUninit<u8>, _: &Td,
) -> u8 {
    out.write(t.hour);
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__time_minute(
    _rt: LocalRtHandle, t: &Time, _: &Td, out: &mut MaybeUninit<u8>, _: &Td,
) -> u8 {
    out.write(t.minute);
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__time_second(
    _rt: LocalRtHandle, t: &Time, _: &Td, out: &mut MaybeUninit<u8>, _: &Td,
) -> u8 {
    out.write(t.second);
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__time_nanosecond(
    _rt: LocalRtHandle, t: &Time, _: &Td, out: &mut MaybeUninit<u32>, _: &Td,
) -> u8 {
    out.write(t.nanos);
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__time_to_string(
    rt: LocalRtHandle, t: &Time, _: &Td, out: &mut MaybeUninit<rtdt::String>, out_td: &Td,
) -> u8 {
    unsafe { write_string_result(rt, out, out_td, &t.to_string()) }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__time_parse(
    _rt: LocalRtHandle, text: &rtdt::String, _: &Td, out: rtdt::AnyOut<'_>, _: &Td,
) -> u8 {
    let value = match parse(text, TemporalKind::Time) {
        Some(Value::Time(t)) => Some(t),
        _ => None,
    };
    unsafe { some_or_none(out, value) }
}

// --- datetime ---

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__datetime_new(
    _rt: LocalRtHandle, date: &Date, _: &Td, time: &Time, _: &Td, out: &mut MaybeUninit<DateTime>, _: &Td,
) -> u8 {
    out.write(DateTime { date: *date, time: *time });
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__datetime_date(
    _rt: LocalRtHandle, dt: &DateTime, _: &Td, out: &mut MaybeUninit<Date>, _: &Td,
) -> u8 {
    out.write(dt.date);
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__datetime_time(
    _rt: LocalRtHandle, dt: &DateTime, _: &Td, out: &mut MaybeUninit<Time>, _: &Td,
) -> u8 {
    out.write(dt.time);
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__datetime_add_span(
    _rt: LocalRtHandle, dt: &DateTime, _: &Td, s: &Span, _: &Td, out: rtdt::AnyOut<'_>, _: &Td,
) -> u8 {
    let sum = jiff_span(*s)
        .and_then(|s| jiff_datetime(*dt).checked_add(s).ok())
        .and_then(from_jiff_datetime);
    unsafe { some_or_none(out, sum) }
}

/// The span from `self` to `other`, in years down to nanoseconds.
#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__datetime_until(
    _rt: LocalRtHandle, dt: &DateTime, _: &Td, other: &DateTime, _: &Td, out: &mut MaybeUninit<Span>, _: &Td,
) -> u8 {
    let span = jiff_datetime(*dt)
        .until((jiff::Unit::Year, jiff_datetime(*other)))
        .expect("the span between two datetimes in range");
    out.write(from_jiff_span(span));
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__datetime_to_timestamp_utc(
    _rt: LocalRtHandle, dt: &DateTime, _: &Td, out: &mut MaybeUninit<Timestamp>, _: &Td,
) -> u8 {
    out.write(dt.to_timestamp_utc());
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__datetime_to_string(
    rt: LocalRtHandle, dt: &DateTime, _: &Td, out: &mut MaybeUninit<rtdt::String>, out_td: &Td,
) -> u8 {
    unsafe { write_string_result(rt, out, out_td, &dt.to_string()) }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__datetime_parse(
    _rt: LocalRtHandle, text: &rtdt::String, _: &Td, out: rtdt::AnyOut<'_>, _: &Td,
) -> u8 {
    let value = match parse(text, TemporalKind::DateTime) {
        Some(Value::DateTime(dt)) => Some(dt),
        _ => None,
    };
    unsafe { some_or_none(out, value) }
}

// --- timestamp ---

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__timestamp_from_unix_seconds(
    _rt: LocalRtHandle, secs: &i64, _: &Td, nanos: &u32, _: &Td, out: rtdt::AnyOut<'_>, _: &Td,
) -> u8 {
    let ts = i32::try_from(*nanos).ok()
        .map(|nanos| Timestamp { secs: *secs, nanos })
        .filter(Timestamp::is_valid);
    unsafe { some_or_none(out, ts) }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__timestamp_unix_seconds(
    _rt: LocalRtHandle, t: &Timestamp, _: &Td, out: &mut MaybeUninit<i64>, _: &Td,
) -> u8 {
    out.write(t.secs);
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__timestamp_subsec_nanos(
    _rt: LocalRtHandle, t: &Timestamp, _: &Td, out: &mut MaybeUninit<u32>, _: &Td,
) -> u8 {
    out.write(t.nanos as u32);
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__timestamp_add(
    _rt: LocalRtHandle, t: &Timestamp, _: &Td, d: &Duration, _: &Td, out: rtdt::AnyOut<'_>, _: &Td,
) -> u8 {
    let total = Duration { secs: t.secs, nanos: t.nanos }.as_nanos() + d.as_nanos();
    let sum = Duration::from_nanos(total)
        .map(|d| Timestamp { secs: d.secs, nanos: d.nanos })
        .filter(Timestamp::is_valid);
    unsafe { some_or_none(out, sum) }
}

/// How long after `earlier` this is: negative when it is before.
#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__timestamp_since(
    _rt: LocalRtHandle, t: &Timestamp, _: &Td, earlier: &Timestamp, _: &Td, out: &mut MaybeUninit<Duration>, _: &Td,
) -> u8 {
    let nanos = |t: &Timestamp| Duration { secs: t.secs, nanos: t.nanos }.as_nanos();
    let diff = Duration::from_nanos(nanos(t) - nanos(earlier))
        .expect("the time between two instants in range fits a duration");
    out.write(diff);
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__timestamp_to_datetime_utc(
    _rt: LocalRtHandle, t: &Timestamp, _: &Td, out: &mut MaybeUninit<DateTime>, _: &Td,
) -> u8 {
    out.write(t.to_datetime_utc().expect("a valid timestamp"));
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__timestamp_to_string(
    rt: LocalRtHandle, t: &Timestamp, _: &Td, out: &mut MaybeUninit<rtdt::String>, out_td: &Td,
) -> u8 {
    unsafe { write_string_result(rt, out, out_td, &t.to_string()) }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__timestamp_parse(
    _rt: LocalRtHandle, text: &rtdt::String, _: &Td, out: rtdt::AnyOut<'_>, _: &Td,
) -> u8 {
    let value = match parse(text, TemporalKind::Timestamp) {
        Some(Value::Timestamp(t)) => Some(t),
        _ => None,
    };
    unsafe { some_or_none(out, value) }
}

// --- duration ---

fn duration_of_nanos(nanos: i128) -> Duration {
    Duration::from_nanos(nanos).expect("an i64 of seconds holds any i64 count of smaller units")
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__duration_from_seconds(
    _rt: LocalRtHandle, secs: &i64, _: &Td, out: &mut MaybeUninit<Duration>, _: &Td,
) -> u8 {
    out.write(Duration { secs: *secs, nanos: 0 });
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__duration_from_millis(
    _rt: LocalRtHandle, millis: &i64, _: &Td, out: &mut MaybeUninit<Duration>, _: &Td,
) -> u8 {
    out.write(duration_of_nanos(*millis as i128 * 1_000_000));
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__duration_from_nanos(
    _rt: LocalRtHandle, nanos: &i64, _: &Td, out: &mut MaybeUninit<Duration>, _: &Td,
) -> u8 {
    out.write(duration_of_nanos(*nanos as i128));
    OK
}

/// The whole seconds, rounded toward zero: -1.5s has -1.
#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__duration_whole_seconds(
    _rt: LocalRtHandle, d: &Duration, _: &Td, out: &mut MaybeUninit<i64>, _: &Td,
) -> u8 {
    out.write((d.as_nanos() / 1_000_000_000) as i64);
    OK
}

/// The nanoseconds past the whole seconds, of the duration's sign: -1.5s has
/// -500,000,000.
#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__duration_subsec_nanos(
    _rt: LocalRtHandle, d: &Duration, _: &Td, out: &mut MaybeUninit<i32>, _: &Td,
) -> u8 {
    out.write((d.as_nanos() % 1_000_000_000) as i32);
    OK
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__duration_add(
    _rt: LocalRtHandle, a: &Duration, _: &Td, b: &Duration, _: &Td, out: rtdt::AnyOut<'_>, _: &Td,
) -> u8 {
    unsafe { some_or_none(out, Duration::from_nanos(a.as_nanos() + b.as_nanos())) }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__duration_sub(
    _rt: LocalRtHandle, a: &Duration, _: &Td, b: &Duration, _: &Td, out: rtdt::AnyOut<'_>, _: &Td,
) -> u8 {
    unsafe { some_or_none(out, Duration::from_nanos(a.as_nanos() - b.as_nanos())) }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__duration_negate(
    _rt: LocalRtHandle, d: &Duration, _: &Td, out: rtdt::AnyOut<'_>, _: &Td,
) -> u8 {
    unsafe { some_or_none(out, Duration::from_nanos(-d.as_nanos())) }
}

/// The duration as a span of hours, minutes and seconds, if the hours fit.
#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__duration_to_span(
    _rt: LocalRtHandle, d: &Duration, _: &Td, out: rtdt::AnyOut<'_>, _: &Td,
) -> u8 {
    let total = d.as_nanos();
    let negative = total < 0;
    let magnitude = total.unsigned_abs();
    let secs = magnitude / 1_000_000_000;
    let span = temporal::IsoDuration {
        negative,
        hours: (secs / 3600) as u64,
        minutes: (secs / 60 % 60) as u64,
        seconds: (secs % 60) as u64,
        nanos: (magnitude % 1_000_000_000) as u32,
        ..temporal::IsoDuration::default()
    }
    .to_span()
    .ok();
    unsafe { some_or_none(out, span) }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__duration_to_string(
    rt: LocalRtHandle, d: &Duration, _: &Td, out: &mut MaybeUninit<rtdt::String>, out_td: &Td,
) -> u8 {
    unsafe { write_string_result(rt, out, out_td, &d.to_string()) }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__duration_parse(
    _rt: LocalRtHandle, text: &rtdt::String, _: &Td, out: rtdt::AnyOut<'_>, _: &Td,
) -> u8 {
    let value = match parse(text, TemporalKind::Duration) {
        Some(Value::Duration(d)) => Some(d),
        _ => None,
    };
    unsafe { some_or_none(out, value) }
}

// --- span ---

macro_rules! span_field {
    ($name:ident, $field:ident) => {
        #[no_mangle]
        pub unsafe extern "C-unwind" fn $name(
            _rt: LocalRtHandle, s: &Span, _: &Td, out: &mut MaybeUninit<i32>, _: &Td,
        ) -> u8 {
            out.write(s.$field);
            OK
        }
    };
}

span_field!(dlr_std__span_years, years);
span_field!(dlr_std__span_months, months);
span_field!(dlr_std__span_days, days);
span_field!(dlr_std__span_hours, hours);
span_field!(dlr_std__span_minutes, minutes);
span_field!(dlr_std__span_seconds, seconds);
span_field!(dlr_std__span_nanos, nanos);

/// Every field negated. A field of `i32::MIN` has no negation, and no
/// literal or operation here makes one: they come from magnitudes that fit
/// an `i32`.
#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__span_negate(
    _rt: LocalRtHandle, s: &Span, _: &Td, out: &mut MaybeUninit<Span>, _: &Td,
) -> u8 {
    out.write(Span {
        years: -s.years,
        months: -s.months,
        days: -s.days,
        hours: -s.hours,
        minutes: -s.minutes,
        seconds: -s.seconds,
        nanos: -s.nanos,
    });
    OK
}

/// The span's exact length, if it has no unit of a day or longer, whose
/// length depends on where it is measured from.
#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__span_to_duration(
    _rt: LocalRtHandle, s: &Span, _: &Td, out: rtdt::AnyOut<'_>, _: &Td,
) -> u8 {
    let exact = s.years == 0 && s.months == 0 && s.days == 0;
    let duration = exact.then(|| {
        let secs = s.hours as i128 * 3600 + s.minutes as i128 * 60 + s.seconds as i128;
        duration_of_nanos(secs * 1_000_000_000 + s.nanos as i128)
    });
    unsafe { some_or_none(out, duration) }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__span_to_string(
    rt: LocalRtHandle, s: &Span, _: &Td, out: &mut MaybeUninit<rtdt::String>, out_td: &Td,
) -> u8 {
    unsafe { write_string_result(rt, out, out_td, &s.to_string()) }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn dlr_std__span_parse(
    _rt: LocalRtHandle, text: &rtdt::String, _: &Td, out: rtdt::AnyOut<'_>, _: &Td,
) -> u8 {
    let value = match parse(text, TemporalKind::Span) {
        Some(Value::Span(s)) => Some(s),
        _ => None,
    };
    unsafe { some_or_none(out, value) }
}

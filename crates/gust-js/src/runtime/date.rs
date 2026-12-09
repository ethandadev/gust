//! The Date object: time arithmetic, parsing and formatting.

use super::*;

const MS_PER_DAY: f64 = 86_400_000.0;
const MAX_TIME: f64 = 8.64e15;
const DAY_NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTH_NAMES: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

#[repr(C)]
struct Tm {
    sec: i32,
    min: i32,
    hour: i32,
    mday: i32,
    mon: i32,
    year: i32,
    wday: i32,
    yday: i32,
    isdst: i32,
    gmtoff: std::ffi::c_long,
    zone: *const std::ffi::c_char,
}

unsafe extern "C" {
    fn localtime_r(time: *const i64, out: *mut Tm) -> *mut Tm;
}

/// Offset of local time from UTC in milliseconds at the UTC instant `t`.
fn local_offset(t: f64) -> f64 {
    if !t.is_finite() || t.abs() > MAX_TIME {
        return 0.0;
    }
    let seconds = (t / 1000.0).floor() as i64;
    let mut tm = Tm {
        sec: 0,
        min: 0,
        hour: 0,
        mday: 0,
        mon: 0,
        year: 0,
        wday: 0,
        yday: 0,
        isdst: 0,
        gmtoff: 0,
        zone: std::ptr::null(),
    };
    // SAFETY: both pointers refer to live stack values; localtime_r is reentrant.
    let result = unsafe { localtime_r(&seconds, &mut tm) };
    if result.is_null() {
        0.0
    } else {
        tm.gmtoff as f64 * 1000.0
    }
}

pub(super) fn zone_name(t: f64) -> String {
    let seconds = (t / 1000.0).floor() as i64;
    let mut tm = Tm {
        sec: 0,
        min: 0,
        hour: 0,
        mday: 0,
        mon: 0,
        year: 0,
        wday: 0,
        yday: 0,
        isdst: 0,
        gmtoff: 0,
        zone: std::ptr::null(),
    };
    // SAFETY: as in `local_offset`; the zone string is read immediately.
    unsafe {
        if localtime_r(&seconds, &mut tm).is_null() || tm.zone.is_null() {
            return "UTC".into();
        }
        std::ffi::CStr::from_ptr(tm.zone)
            .to_string_lossy()
            .into_owned()
    }
}

/// The IANA name of the host time zone ("America/New_York"), or "UTC" when it cannot be
/// determined. Read from `TZ`, else from the target of the `/etc/localtime` link.
pub(super) fn host_time_zone() -> String {
    if let Ok(zone) = std::env::var("TZ") {
        let zone = zone.trim_start_matches(':');
        if !zone.is_empty() {
            return zone.to_owned();
        }
    }
    if let Ok(target) = std::fs::read_link("/etc/localtime") {
        let target = target.to_string_lossy();
        if let Some((_, name)) = target.split_once("zoneinfo/") {
            if !name.is_empty() {
                return name.to_owned();
            }
        }
    }
    "UTC".to_owned()
}

fn local_time(t: f64) -> f64 {
    t + local_offset(t)
}

fn utc_from_local(local: f64) -> f64 {
    if !local.is_finite() {
        return f64::NAN;
    }
    let guess = local - local_offset(local);
    local - local_offset(guess)
}

pub(super) fn time_clip(t: f64) -> f64 {
    if !t.is_finite() || t.abs() > MAX_TIME {
        f64::NAN
    } else {
        t.trunc() + 0.0
    }
}

fn day_number(t: f64) -> f64 {
    (t / MS_PER_DAY).floor()
}

fn time_in_day(t: f64) -> f64 {
    t.rem_euclid(MS_PER_DAY)
}

/// Days since 1970-01-01 for a proleptic Gregorian date (month 1..=12).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

struct Fields {
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
    millisecond: i64,
    weekday: i64,
}

fn fields(t: f64) -> Fields {
    let days = day_number(t) as i64;
    let (year, month, day) = civil_from_days(days);
    let within = time_in_day(t) as i64;
    Fields {
        year,
        month: month - 1,
        day,
        hour: within / 3_600_000,
        minute: within / 60_000 % 60,
        second: within / 1000 % 60,
        millisecond: within % 1000,
        weekday: (days + 4).rem_euclid(7),
    }
}

fn to_integer(value: f64) -> f64 {
    if value.is_nan() {
        0.0
    } else {
        value.trunc()
    }
}

fn make_time(hour: f64, minute: f64, second: f64, millisecond: f64) -> f64 {
    if !(hour.is_finite() && minute.is_finite() && second.is_finite() && millisecond.is_finite()) {
        return f64::NAN;
    }
    to_integer(hour) * 3_600_000.0
        + to_integer(minute) * 60_000.0
        + to_integer(second) * 1000.0
        + to_integer(millisecond)
}

fn make_day(year: f64, month: f64, date: f64) -> f64 {
    if !(year.is_finite() && month.is_finite() && date.is_finite()) {
        return f64::NAN;
    }
    let (year, month, date) = (to_integer(year), to_integer(month), to_integer(date));
    let ym = year + (month / 12.0).floor();
    if ym.abs() > 400_000.0 {
        return f64::NAN;
    }
    let mn = month.rem_euclid(12.0);
    days_from_civil(ym as i64, mn as i64 + 1, 1) as f64 + date - 1.0
}

fn make_date(day: f64, time: f64) -> f64 {
    if !(day.is_finite() && time.is_finite()) {
        return f64::NAN;
    }
    let value = day * MS_PER_DAY + time;
    if value.is_finite() {
        value
    } else {
        f64::NAN
    }
}

fn pad(value: i64, width: usize) -> String {
    format!("{value:0width$}")
}

fn year_text(year: i64) -> String {
    if year >= 0 {
        pad(year, 4)
    } else {
        format!("-{}", pad(-year, 4))
    }
}

fn date_text(t: f64) -> String {
    let f = fields(t);
    format!(
        "{} {} {} {}",
        DAY_NAMES[f.weekday as usize],
        MONTH_NAMES[f.month as usize],
        pad(f.day, 2),
        year_text(f.year)
    )
}

fn time_text(t: f64) -> String {
    let local = local_time(t);
    let f = fields(local);
    let offset = (local_offset(t) / 60_000.0) as i64;
    let sign = if offset < 0 { '-' } else { '+' };
    format!(
        "{}:{}:{} GMT{}{}{} ({})",
        pad(f.hour, 2),
        pad(f.minute, 2),
        pad(f.second, 2),
        sign,
        pad(offset.abs() / 60, 2),
        pad(offset.abs() % 60, 2),
        zone_name(t)
    )
}

fn to_date_string(t: f64) -> String {
    if t.is_nan() {
        return "Invalid Date".into();
    }
    format!("{} {}", date_text(local_time(t)), time_text(t))
}

fn to_utc_string(t: f64) -> String {
    if t.is_nan() {
        return "Invalid Date".into();
    }
    let f = fields(t);
    format!(
        "{}, {} {} {} {}:{}:{} GMT",
        DAY_NAMES[f.weekday as usize],
        pad(f.day, 2),
        MONTH_NAMES[f.month as usize],
        year_text(f.year),
        pad(f.hour, 2),
        pad(f.minute, 2),
        pad(f.second, 2)
    )
}

fn to_iso_string(t: f64) -> String {
    let f = fields(t);
    let year = if (0..=9999).contains(&f.year) {
        pad(f.year, 4)
    } else {
        format!(
            "{}{}",
            if f.year < 0 { '-' } else { '+' },
            pad(f.year.abs(), 6)
        )
    };
    format!(
        "{year}-{}-{}T{}:{}:{}.{}Z",
        pad(f.month + 1, 2),
        pad(f.day, 2),
        pad(f.hour, 2),
        pad(f.minute, 2),
        pad(f.second, 2),
        pad(f.millisecond, 3)
    )
}

fn locale_date(t: f64) -> String {
    let f = fields(local_time(t));
    format!("{}/{}/{}", f.month + 1, f.day, f.year)
}

fn locale_time(t: f64) -> String {
    let f = fields(local_time(t));
    let hour = match f.hour % 12 {
        0 => 12,
        other => other,
    };
    format!(
        "{}:{}:{} {}",
        hour,
        pad(f.minute, 2),
        pad(f.second, 2),
        if f.hour < 12 { "AM" } else { "PM" }
    )
}

struct Scanner<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl Scanner<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.position).copied()
    }

    fn eat(&mut self, byte: u8) -> bool {
        if self.peek() == Some(byte) {
            self.position += 1;
            true
        } else {
            false
        }
    }

    fn digits(&mut self, count: usize) -> Option<i64> {
        let end = self.position.checked_add(count)?;
        let slice = self.bytes.get(self.position..end)?;
        if !slice.iter().all(u8::is_ascii_digit) {
            return None;
        }
        self.position = end;
        Some(
            slice
                .iter()
                .fold(0i64, |acc, digit| acc * 10 + i64::from(digit - b'0')),
        )
    }

    fn done(&self) -> bool {
        self.position >= self.bytes.len()
    }
}

fn parse_iso(text: &str) -> Option<f64> {
    let mut scanner = Scanner {
        bytes: text.as_bytes(),
        position: 0,
    };
    let year = if scanner.peek() == Some(b'+') || scanner.peek() == Some(b'-') {
        let negative = scanner.peek() == Some(b'-');
        scanner.position += 1;
        let year = scanner.digits(6)?;
        if negative && year == 0 {
            return None;
        }
        if negative {
            -year
        } else {
            year
        }
    } else {
        scanner.digits(4)?
    };
    let (mut month, mut day) = (1, 1);
    if scanner.eat(b'-') {
        month = scanner.digits(2)?;
        if scanner.eat(b'-') {
            day = scanner.digits(2)?;
        }
    }
    let (mut hour, mut minute, mut second, mut millisecond) = (0, 0, 0, 0);
    let mut offset = None;
    let mut has_time = false;
    if scanner.eat(b'T') || scanner.eat(b't') {
        has_time = true;
        hour = scanner.digits(2)?;
        if !scanner.eat(b':') {
            return None;
        }
        minute = scanner.digits(2)?;
        if scanner.eat(b':') {
            second = scanner.digits(2)?;
            if scanner.eat(b'.') {
                let start = scanner.position;
                while scanner.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                    scanner.position += 1;
                }
                let digits = &scanner.bytes[start..scanner.position];
                if digits.is_empty() {
                    return None;
                }
                let mut value = 0;
                for index in 0..3 {
                    value =
                        value * 10 + digits.get(index).map_or(0, |digit| i64::from(digit - b'0'));
                }
                millisecond = value;
            }
        }
        if scanner.eat(b'Z') || scanner.eat(b'z') {
            offset = Some(0);
        } else if matches!(scanner.peek(), Some(b'+' | b'-')) {
            let sign = if scanner.peek() == Some(b'-') { -1 } else { 1 };
            scanner.position += 1;
            let hours = scanner.digits(2)?;
            if !scanner.eat(b':') {
                return None;
            }
            let minutes = scanner.digits(2)?;
            offset = Some(sign * (hours * 60 + minutes));
        }
    }
    if !scanner.done() {
        return None;
    }
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    if hour > 24
        || minute > 59
        || second > 59
        || (hour == 24 && (minute > 0 || second > 0 || millisecond > 0))
    {
        return None;
    }
    let days_in_month = [
        31,
        if is_leap(year) { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if day > days_in_month[month as usize - 1] {
        return None;
    }
    let date = days_from_civil(year, month, day) as f64;
    let time = make_time(
        hour as f64,
        minute as f64,
        second as f64,
        millisecond as f64,
    );
    let value = make_date(date, time);
    let value = match offset {
        Some(minutes) => value - minutes as f64 * 60_000.0,
        None if has_time => utc_from_local(value),
        None => value,
    };
    Some(value)
}

fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// A tolerant parser for the `toString`, `toUTCString` and common informal forms.
fn parse_informal(text: &str) -> Option<f64> {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut in_parens = 0;
    for ch in text.chars() {
        match ch {
            '(' => in_parens += 1,
            ')' if in_parens > 0 => in_parens -= 1,
            _ if in_parens > 0 => {}
            ',' | ' ' | '\t' | '\n' => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    let (mut year, mut month, mut day) = (None, None, None);
    let (mut hour, mut minute, mut second) = (0i64, 0i64, 0i64);
    let mut offset: Option<i64> = None;
    let mut pm = None;
    let mut numbers: Vec<i64> = Vec::new();
    for token in &tokens {
        let lower = token.to_ascii_lowercase();
        if let Some(index) = MONTH_NAMES
            .iter()
            .position(|name| lower.starts_with(&name.to_ascii_lowercase()) && lower.len() >= 3)
        {
            if lower.chars().all(|ch| ch.is_ascii_alphabetic()) {
                month = Some(index as i64);
                continue;
            }
        }
        if DAY_NAMES
            .iter()
            .any(|name| lower.starts_with(&name.to_ascii_lowercase()))
            && lower.chars().all(|ch| ch.is_ascii_alphabetic())
        {
            continue;
        }
        match lower.as_str() {
            "am" => {
                pm = Some(false);
                continue;
            }
            "pm" => {
                pm = Some(true);
                continue;
            }
            "z" | "gmt" | "utc" | "ut" => {
                offset = Some(0);
                continue;
            }
            _ => {}
        }
        if let Some(rest) = lower
            .strip_prefix("gmt")
            .or_else(|| lower.strip_prefix("utc"))
        {
            offset = Some(parse_offset(rest)?);
            continue;
        }
        if (lower.starts_with('+') || lower.starts_with('-')) && lower.len() >= 5 && year.is_some()
        {
            offset = Some(parse_offset(&lower)?);
            continue;
        }
        if token.contains(':') {
            let parts: Vec<&str> = token.split(':').collect();
            if parts.len() < 2 || parts.len() > 3 {
                return None;
            }
            hour = parts[0].parse().ok()?;
            minute = parts[1].parse().ok()?;
            if let Some(part) = parts.get(2) {
                second = part.split('.').next()?.parse().ok()?;
            }
            continue;
        }
        if token.contains('/') {
            let parts: Vec<&str> = token.split('/').collect();
            if parts.len() != 3 {
                return None;
            }
            month = Some(parts[0].parse::<i64>().ok()? - 1);
            day = Some(parts[1].parse().ok()?);
            year = Some(parts[2].parse().ok()?);
            continue;
        }
        numbers.push(token.parse().ok()?);
    }
    for number in numbers {
        if day.is_none() && (1..=31).contains(&number) && month.is_some() {
            day = Some(number);
        } else if year.is_none() {
            year = Some(number);
        } else if day.is_none() {
            day = Some(number);
        } else {
            return None;
        }
    }
    let (year, month, day) = (year?, month?, day.unwrap_or(1));
    if !(0..12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    if let Some(pm) = pm {
        if hour > 12 {
            return None;
        }
        hour = hour % 12 + if pm { 12 } else { 0 };
    }
    if hour > 24 || minute > 59 || second > 59 {
        return None;
    }
    let value = make_date(
        days_from_civil(year, month + 1, day) as f64,
        make_time(hour as f64, minute as f64, second as f64, 0.0),
    );
    Some(match offset {
        Some(minutes) => value - minutes as f64 * 60_000.0,
        None => utc_from_local(value),
    })
}

fn parse_offset(text: &str) -> Option<i64> {
    if text.is_empty() {
        return Some(0);
    }
    let sign = match text.as_bytes()[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let digits: String = text[1..].chars().filter(|ch| *ch != ':').collect();
    if digits.len() != 4 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let hours: i64 = digits[..2].parse().ok()?;
    let minutes: i64 = digits[2..].parse().ok()?;
    Some(sign * (hours * 60 + minutes))
}

pub(super) fn parse_date(text: &str) -> f64 {
    let text = text.trim();
    let value = parse_iso(text).or_else(|| parse_informal(text));
    value.map_or(f64::NAN, time_clip)
}

fn current_time() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |duration| duration.as_millis() as f64)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Year,
    Month,
    Date,
    Hours,
    Minutes,
    Seconds,
    Milliseconds,
}

impl Evaluator<'_> {
    fn date_value(&self, this: &Value) -> Result<(ObjectId, f64), Error> {
        if let Value::Object(id) = this {
            if let ObjectKind::Date(time) = self.realm.objects[self.realm.check_object(*id)?].kind {
                return Ok((*id, time));
            }
        }
        Err(Error::type_error("this is not a Date object"))
    }

    fn store_time(&mut self, id: ObjectId, time: f64) -> Value {
        let time = time_clip(time);
        self.realm.objects[id.index].kind = ObjectKind::Date(time);
        Value::Number(time)
    }

    pub(super) fn date_to_string(&mut self) -> String {
        to_date_string(current_time())
    }

    pub(super) fn construct_date(&mut self, args: &[Value]) -> Result<Value, Error> {
        let time = match args {
            [] => current_time(),
            [single] => {
                let existing = match single {
                    Value::Object(id) => {
                        match self.realm.objects[self.realm.check_object(*id)?].kind {
                            ObjectKind::Date(time) => Some(time),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                match existing {
                    Some(time) => time,
                    None => {
                        let primitive = self.coerce_primitive(single, native::Hint::Default)?;
                        match primitive {
                            Value::String(text) => parse_date(&text),
                            other => time_clip(self.coerce_number(&other)?),
                        }
                    }
                }
            }
            _ => {
                let mut numbers = [f64::NAN, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0];
                for (slot, value) in numbers.iter_mut().zip(args) {
                    *slot = self.coerce_number(value)?;
                }
                let mut year = numbers[0];
                if !year.is_nan() {
                    let integer = to_integer(year);
                    if (0.0..=99.0).contains(&integer) {
                        year = 1900.0 + integer;
                    }
                }
                let local = make_date(
                    make_day(year, numbers[1], numbers[2]),
                    make_time(numbers[3], numbers[4], numbers[5], numbers[6]),
                );
                time_clip(utc_from_local(local))
            }
        };
        let date = self.realm.new_object(ObjectKind::Date(time_clip(time)))?;
        if let (Value::Object(id), Some(prototype)) =
            (&date, self.realm.intrinsics.get("Date.prototype"))
        {
            self.realm.objects[id.index].prototype = Some(*prototype);
        }
        Ok(date)
    }

    fn get_field(&mut self, this: &Value, field: Option<Field>, utc: bool) -> Result<Value, Error> {
        let (_, time) = self.date_value(this)?;
        if time.is_nan() {
            return Ok(Value::Number(f64::NAN));
        }
        let t = if utc { time } else { local_time(time) };
        let f = fields(t);
        Ok(Value::Number(match field {
            Some(Field::Year) => f.year,
            Some(Field::Month) => f.month,
            Some(Field::Date) => f.day,
            Some(Field::Hours) => f.hour,
            Some(Field::Minutes) => f.minute,
            Some(Field::Seconds) => f.second,
            Some(Field::Milliseconds) => f.millisecond,
            None => f.weekday,
        } as f64))
    }

    /// Implements the `set*` family: `first` is the first field the method replaces.
    fn set_field(
        &mut self,
        this: &Value,
        args: &[Value],
        first: Field,
        max_args: usize,
        utc: bool,
    ) -> Result<Value, Error> {
        let (id, time) = self.date_value(this)?;
        let mut numbers = Vec::new();
        for value in args.iter().take(max_args) {
            numbers.push(self.coerce_number(value)?);
        }
        if numbers.is_empty() {
            numbers.push(f64::NAN);
        }
        let mut time = time;
        if time.is_nan() {
            if first != Field::Year {
                return Ok(Value::Number(f64::NAN));
            }
            time = 0.0;
        } else if !utc {
            time = local_time(time);
        }
        let f = fields(time);
        let mut values = [
            f.year as f64,
            f.month as f64,
            f.day as f64,
            f.hour as f64,
            f.minute as f64,
            f.second as f64,
            f.millisecond as f64,
        ];
        let start = first as usize;
        for (offset, number) in numbers.into_iter().enumerate() {
            values[start + offset] = number;
        }
        let date = make_date(
            make_day(values[0], values[1], values[2]),
            make_time(values[3], values[4], values[5], values[6]),
        );
        let result = if utc { date } else { utc_from_local(date) };
        Ok(self.store_time(id, result))
    }

    pub(super) fn call_date_native(
        &mut self,
        native: Native,
        this: Value,
        args: &[Value],
    ) -> Result<Value, Error> {
        use Field::*;
        let argument = args.first().cloned().unwrap_or(Value::Undefined);
        match native {
            Native::DateUTC => {
                let mut numbers = [f64::NAN, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0];
                for (slot, value) in numbers.iter_mut().zip(args) {
                    *slot = self.coerce_number(value)?;
                }
                let mut year = numbers[0];
                if !year.is_nan() {
                    let integer = to_integer(year);
                    if (0.0..=99.0).contains(&integer) {
                        year = 1900.0 + integer;
                    }
                }
                Ok(Value::Number(time_clip(make_date(
                    make_day(year, numbers[1], numbers[2]),
                    make_time(numbers[3], numbers[4], numbers[5], numbers[6]),
                ))))
            }
            Native::DateParse => {
                let text = self.coerce_text(&argument)?;
                Ok(Value::Number(parse_date(&text)))
            }
            Native::DateGetTime | Native::DateValueOf => {
                Ok(Value::Number(self.date_value(&this)?.1))
            }
            Native::DateGetFullYear => self.get_field(&this, Some(Year), false),
            Native::DateGetMonth => self.get_field(&this, Some(Month), false),
            Native::DateGetDate => self.get_field(&this, Some(Date), false),
            Native::DateGetDay => self.get_field(&this, None, false),
            Native::DateGetHours => self.get_field(&this, Some(Hours), false),
            Native::DateGetMinutes => self.get_field(&this, Some(Minutes), false),
            Native::DateGetSeconds => self.get_field(&this, Some(Seconds), false),
            Native::DateGetMilliseconds => self.get_field(&this, Some(Milliseconds), false),
            Native::DateGetUTCFullYear => self.get_field(&this, Some(Year), true),
            Native::DateGetUTCMonth => self.get_field(&this, Some(Month), true),
            Native::DateGetUTCDate => self.get_field(&this, Some(Date), true),
            Native::DateGetUTCDay => self.get_field(&this, None, true),
            Native::DateGetUTCHours => self.get_field(&this, Some(Hours), true),
            Native::DateGetUTCMinutes => self.get_field(&this, Some(Minutes), true),
            Native::DateGetUTCSeconds => self.get_field(&this, Some(Seconds), true),
            Native::DateGetUTCMilliseconds => self.get_field(&this, Some(Milliseconds), true),
            Native::DateGetYear => {
                let year = self.get_field(&this, Some(Year), false)?;
                Ok(match year {
                    Value::Number(year) => Value::Number(year - 1900.0),
                    other => other,
                })
            }
            Native::DateGetTimezoneOffset => {
                let (_, time) = self.date_value(&this)?;
                Ok(Value::Number(if time.is_nan() {
                    f64::NAN
                } else {
                    -local_offset(time) / 60_000.0
                }))
            }
            Native::DateSetTime => {
                let (id, _) = self.date_value(&this)?;
                let time = self.coerce_number(&argument)?;
                Ok(self.store_time(id, time))
            }
            Native::DateSetMilliseconds => self.set_field(&this, args, Milliseconds, 1, false),
            Native::DateSetSeconds => self.set_field(&this, args, Seconds, 2, false),
            Native::DateSetMinutes => self.set_field(&this, args, Minutes, 3, false),
            Native::DateSetHours => self.set_field(&this, args, Hours, 4, false),
            Native::DateSetDate => self.set_field(&this, args, Date, 1, false),
            Native::DateSetMonth => self.set_field(&this, args, Month, 2, false),
            Native::DateSetFullYear => self.set_field(&this, args, Year, 3, false),
            Native::DateSetUTCMilliseconds => self.set_field(&this, args, Milliseconds, 1, true),
            Native::DateSetUTCSeconds => self.set_field(&this, args, Seconds, 2, true),
            Native::DateSetUTCMinutes => self.set_field(&this, args, Minutes, 3, true),
            Native::DateSetUTCHours => self.set_field(&this, args, Hours, 4, true),
            Native::DateSetUTCDate => self.set_field(&this, args, Date, 1, true),
            Native::DateSetUTCMonth => self.set_field(&this, args, Month, 2, true),
            Native::DateSetUTCFullYear => self.set_field(&this, args, Year, 3, true),
            Native::DateSetYear => {
                let (id, time) = self.date_value(&this)?;
                let year = self.coerce_number(&argument)?;
                if year.is_nan() {
                    return Ok(self.store_time(id, f64::NAN));
                }
                let integer = to_integer(year);
                let year = if (0.0..=99.0).contains(&integer) {
                    integer + 1900.0
                } else {
                    year
                };
                let base = if time.is_nan() { 0.0 } else { local_time(time) };
                let f = fields(base);
                let date = make_date(
                    make_day(year, f.month as f64, f.day as f64),
                    time_in_day(base),
                );
                Ok(self.store_time(id, utc_from_local(date)))
            }
            Native::DateToISOString => {
                let (_, time) = self.date_value(&this)?;
                if time.is_nan() {
                    return Err(Error::range("invalid time value"));
                }
                Ok(Value::String(to_iso_string(time)))
            }
            Native::DateToJSON => {
                let primitive = self.coerce_primitive(&this, native::Hint::Number)?;
                if let Value::Number(number) = primitive {
                    if !number.is_finite() {
                        return Ok(Value::Null);
                    }
                }
                let method = self.get_property(&this, "toISOString")?;
                if !self.is_callable(&method) {
                    return Err(Error::type_error("toISOString is not a function"));
                }
                self.invoke(method, this, &[])
            }
            Native::DateToString => {
                let (_, time) = self.date_value(&this)?;
                Ok(Value::String(to_date_string(time)))
            }
            Native::DateToDateString => {
                let (_, time) = self.date_value(&this)?;
                Ok(Value::String(if time.is_nan() {
                    "Invalid Date".into()
                } else {
                    date_text(local_time(time))
                }))
            }
            Native::DateToTimeString => {
                let (_, time) = self.date_value(&this)?;
                Ok(Value::String(if time.is_nan() {
                    "Invalid Date".into()
                } else {
                    time_text(time)
                }))
            }
            Native::DateToUTCString => {
                let (_, time) = self.date_value(&this)?;
                Ok(Value::String(to_utc_string(time)))
            }
            Native::DateToLocaleString => {
                let (_, time) = self.date_value(&this)?;
                Ok(Value::String(if time.is_nan() {
                    "Invalid Date".into()
                } else {
                    format!("{}, {}", locale_date(time), locale_time(time))
                }))
            }
            Native::DateToLocaleDateString => {
                let (_, time) = self.date_value(&this)?;
                Ok(Value::String(if time.is_nan() {
                    "Invalid Date".into()
                } else {
                    locale_date(time)
                }))
            }
            Native::DateToLocaleTimeString => {
                let (_, time) = self.date_value(&this)?;
                Ok(Value::String(if time.is_nan() {
                    "Invalid Date".into()
                } else {
                    locale_time(time)
                }))
            }
            Native::DateToPrimitive => {
                if !matches!(this, Value::Object(_)) {
                    return Err(Error::type_error(
                        "Date.prototype[Symbol.toPrimitive] requires an object",
                    ));
                }
                let hint = match &argument {
                    Value::String(hint) if hint == "string" || hint == "default" => "string",
                    Value::String(hint) if hint == "number" => "number",
                    _ => return Err(Error::type_error("invalid hint")),
                };
                let order: [&str; 2] = if hint == "string" {
                    ["toString", "valueOf"]
                } else {
                    ["valueOf", "toString"]
                };
                for name in order {
                    let method = self.get_property(&this, name)?;
                    if self.is_callable(&method) {
                        let result = self.invoke(method, this.clone(), &[])?;
                        if !matches!(result, Value::Object(_) | Value::HostObject(_)) {
                            return Ok(result);
                        }
                    }
                }
                Err(Error::type_error(
                    "cannot convert object to primitive value",
                ))
            }
            other => Err(Error::type_error(format_args!(
                "{other:?} is not a date function"
            ))),
        }
    }
}

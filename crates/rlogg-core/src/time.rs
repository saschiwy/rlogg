//! Timestamp parsing for profiles.
//!
//! All timestamps are converted to nanoseconds since the Unix epoch. Timestamps without a time
//! zone are treated as UTC, which keeps their relative order intact for merging.

use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, NaiveTime, Timelike};

/// A compiled timestamp format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TsFormat {
    /// ISO-8601-like (`2026-12-08 10:15:00.123`, `2026-12-08T10:15:00,5+01:00`, `2026/12/08 …`)
    /// or time-only (`10:15:00.123`).
    Auto,
    /// Integer seconds / milliseconds / microseconds / nanoseconds since the epoch.
    Epoch(u32),
    /// A chrono `strftime` format string.
    Strftime {
        format: String,
        has_tz: bool,
        has_year: bool,
        has_date: bool,
    },
}

impl TsFormat {
    /// Parse a format specification: `auto`, `epoch`, `epoch_ms`, `epoch_us`, `epoch_ns`, or a
    /// chrono format string such as `%d/%b/%Y:%H:%M:%S %z`.
    pub fn new(spec: &str) -> TsFormat {
        match spec.trim() {
            "" | "auto" => TsFormat::Auto,
            "epoch" | "epoch_s" => TsFormat::Epoch(0),
            "epoch_ms" => TsFormat::Epoch(3),
            "epoch_us" => TsFormat::Epoch(6),
            "epoch_ns" => TsFormat::Epoch(9),
            f => TsFormat::Strftime {
                format: f.to_string(),
                has_tz: ["%z", "%:z", "%#z", "%Z", "%+", "%s"]
                    .iter()
                    .any(|t| f.contains(t)),
                has_year: ["%Y", "%y", "%G", "%F", "%D", "%c", "%+", "%x", "%s"]
                    .iter()
                    .any(|t| f.contains(t)),
                has_date: ["%d", "%e", "%F", "%D", "%j", "%x", "%c", "%+", "%s"]
                    .iter()
                    .any(|t| f.contains(t)),
            },
        }
    }

    /// Parse a timestamp string into nanoseconds since the epoch.
    pub fn parse(&self, s: &str) -> Option<i64> {
        let s = s.trim();
        match self {
            TsFormat::Auto => parse_auto(s),
            TsFormat::Epoch(digits) => {
                let v: i64 = s.parse().ok()?;
                v.checked_mul(10i64.pow(9 - digits))
            }
            TsFormat::Strftime {
                format,
                has_tz,
                has_year,
                has_date,
            } => {
                if *has_tz {
                    return DateTime::parse_from_str(s, format)
                        .ok()
                        .and_then(|d| d.timestamp_nanos_opt());
                }
                if !*has_date {
                    return NaiveTime::parse_from_str(s, format).ok().map(time_nanos);
                }
                let dt = if *has_year {
                    NaiveDateTime::parse_from_str(s, format).ok()?
                } else {
                    let year = chrono::Local::now().year();
                    NaiveDateTime::parse_from_str(&format!("{year} {s}"), &format!("%Y {format}"))
                        .ok()?
                };
                dt.and_utc().timestamp_nanos_opt()
            }
        }
    }
}

fn time_nanos(t: NaiveTime) -> i64 {
    i64::from(t.num_seconds_from_midnight()) * 1_000_000_000 + i64::from(t.nanosecond())
}

struct Cursor<'a> {
    b: &'a [u8],
    i: usize,
}

impl Cursor<'_> {
    fn digits(&mut self, n: usize) -> Option<u32> {
        let end = self.i + n;
        let slice = self.b.get(self.i..end)?;
        let mut v = 0u32;
        for c in slice {
            if !c.is_ascii_digit() {
                return None;
            }
            v = v * 10 + u32::from(c - b'0');
        }
        self.i = end;
        Some(v)
    }

    fn eat(&mut self, options: &[u8]) -> Option<u8> {
        let c = *self.b.get(self.i)?;
        if options.contains(&c) {
            self.i += 1;
            Some(c)
        } else {
            None
        }
    }

    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }
}

fn parse_time(c: &mut Cursor<'_>) -> Option<NaiveTime> {
    let h = c.digits(2)?;
    c.eat(b":")?;
    let m = c.digits(2)?;
    c.eat(b":")?;
    let s = c.digits(2)?;
    let mut nanos = 0u32;
    if c.eat(b".,").is_some() {
        let mut scale = 100_000_000u32;
        let start = c.i;
        while let Some(d) = c.peek().filter(u8::is_ascii_digit) {
            nanos += u32::from(d - b'0') * scale;
            scale /= 10;
            c.i += 1;
        }
        if c.i == start {
            return None;
        }
    }
    NaiveTime::from_hms_nano_opt(h, m, s, nanos)
}

fn parse_auto(s: &str) -> Option<i64> {
    let mut c = Cursor {
        b: s.as_bytes(),
        i: 0,
    };
    if s.len() >= 8 && s.as_bytes().get(2) == Some(&b':') {
        let t = parse_time(&mut c)?;
        return Some(time_nanos(t));
    }
    let y = c.digits(4)?;
    let sep = c.eat(b"-/.")?;
    let mo = c.digits(2)?;
    c.eat(&[sep])?;
    let d = c.digits(2)?;
    c.eat(b"T ")?;
    let t = parse_time(&mut c)?;
    let date = NaiveDate::from_ymd_opt(y as i32, mo, d)?;
    let mut nanos = date.and_time(t).and_utc().timestamp_nanos_opt()?;
    // optional zone
    if c.peek() == Some(b' ') {
        c.i += 1;
    }
    match c.peek() {
        Some(b'Z') => {}
        Some(sign @ (b'+' | b'-')) => {
            c.i += 1;
            let oh = i64::from(c.digits(2)?);
            c.eat(b":");
            let om = i64::from(c.digits(2).unwrap_or(0));
            let offset = (oh * 3600 + om * 60) * 1_000_000_000;
            nanos = if sign == b'+' {
                nanos - offset
            } else {
                nanos + offset
            };
        }
        _ => {}
    }
    Some(nanos)
}

/// Format nanoseconds since the epoch as `YYYY-MM-DD HH:MM:SS.mmm` (UTC).
pub fn format_nanos(nanos: i64) -> String {
    DateTime::from_timestamp_nanos(nanos)
        .format("%Y-%m-%d %H:%M:%S%.3f")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: i64 = 1_796_724_900_000_000_000; // 2026-12-08 10:15:00 UTC

    #[test]
    fn auto_formats() {
        let f = TsFormat::Auto;
        assert_eq!(f.parse("2026-12-08 10:15:00"), Some(BASE));
        assert_eq!(f.parse("2026-12-08T10:15:00.123"), Some(BASE + 123_000_000));
        assert_eq!(f.parse("2026-12-08 10:15:00,5"), Some(BASE + 500_000_000));
        assert_eq!(f.parse("2026/12/08 10:15:00Z"), Some(BASE));
        assert_eq!(f.parse("2026-12-08T11:15:00+01:00"), Some(BASE));
        assert_eq!(f.parse("2026-12-08T09:15:00 -0100"), Some(BASE));
        assert_eq!(f.parse("00:00:01.5"), Some(1_500_000_000));
        assert_eq!(f.parse("garbage"), None);
        assert_eq!(f.parse("2026-13-08 10:15:00"), None);
    }

    #[test]
    fn strftime_formats() {
        let f = TsFormat::new("%d/%b/%Y:%H:%M:%S %z");
        assert_eq!(f.parse("08/Dec/2026:11:15:00 +0100"), Some(BASE));
        let f = TsFormat::new("%Y-%m-%d %H:%M:%S%.f");
        assert_eq!(f.parse("2026-12-08 10:15:00.250"), Some(BASE + 250_000_000));
        let f = TsFormat::new("%b %e %H:%M:%S");
        assert!(f.parse("Dec  8 10:15:00").is_some());
        let f = TsFormat::new("%H:%M:%S");
        assert_eq!(f.parse("00:01:00"), Some(60_000_000_000));
    }

    #[test]
    fn epoch_formats() {
        assert_eq!(TsFormat::new("epoch").parse("2"), Some(2_000_000_000));
        assert_eq!(TsFormat::new("epoch_ms").parse("1500"), Some(1_500_000_000));
        assert_eq!(format_nanos(BASE), "2026-12-08 10:15:00.000");
    }
}

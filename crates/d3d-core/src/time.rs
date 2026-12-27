//! CF time-axis parsing (`<unit> since <date>`, calendars) and ISO-8601 UTC helpers.
//!
//! Internal representation is `f64` seconds since `1970-01-01T00:00:00` in the layer's own
//! calendar (UTC). For `standard`/`gregorian`/`proleptic_gregorian` this is the Unix epoch;
//! `noleap`/`365_day`, `all_leap`/`366_day` and `360_day` use their fixed calendar day counts
//! so timestamps round-trip and format correctly (they cannot be converted to true UTC days).

use serde::{Deserialize, Serialize};

use crate::types::D3dError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Calendar {
    Standard,
    NoLeap,
    AllLeap,
    Day360,
}

impl Calendar {
    pub fn parse(name: Option<&str>) -> Result<Self, D3dError> {
        let raw = name.unwrap_or("standard").trim();
        if raw.is_empty() {
            return Ok(Self::Standard);
        }
        match raw.to_ascii_lowercase().as_str() {
            "standard" | "gregorian" | "proleptic_gregorian" | "none" => Ok(Self::Standard),
            "noleap" | "365_day" => Ok(Self::NoLeap),
            "all_leap" | "366_day" => Ok(Self::AllLeap),
            "360_day" => Ok(Self::Day360),
            other => Err(D3dError::UnsupportedFormat(format!(
                "unsupported CF calendar `{other}` (supported: standard, gregorian, proleptic_gregorian, noleap/365_day, all_leap/366_day, 360_day)"
            ))),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::NoLeap => "noleap",
            Self::AllLeap => "all_leap",
            Self::Day360 => "360_day",
        }
    }

    fn month_days(self, year: i64, month: u32) -> u32 {
        match self {
            Self::Standard => match month {
                1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
                4 | 6 | 9 | 11 => 30,
                2 => {
                    if is_leap_year(year) {
                        29
                    } else {
                        28
                    }
                }
                _ => 30,
            },
            Self::NoLeap => match month {
                2 => 28,
                4 | 6 | 9 | 11 => 30,
                _ => 31,
            },
            Self::AllLeap => match month {
                2 => 29,
                4 | 6 | 9 | 11 => 30,
                _ => 31,
            },
            Self::Day360 => 30,
        }
    }

    /// Days since 1970-01-01 in this calendar for a civil date.
    pub fn days_from_civil(self, year: i64, month: i64, day: i64) -> i64 {
        match self {
            Self::Standard => days_from_civil_gregorian(year, month, day),
            Self::NoLeap | Self::AllLeap | Self::Day360 => {
                let year_days = match self {
                    Self::NoLeap => 365,
                    Self::AllLeap => 366,
                    Self::Day360 => 360,
                    Self::Standard => unreachable!(),
                };
                let m = month.clamp(1, 12) as u32;
                let mut doy = 0i64;
                for mm in 1..m {
                    doy += self.month_days(year, mm) as i64;
                }
                (year - 1970) * year_days + doy + (day - 1)
            }
        }
    }

    /// Inverse of [`Self::days_from_civil`].
    pub fn civil_from_days(self, days: i64) -> (i64, u32, u32) {
        match self {
            Self::Standard => civil_from_days_gregorian(days),
            Self::NoLeap | Self::AllLeap | Self::Day360 => {
                let year_days = match self {
                    Self::NoLeap => 365,
                    Self::AllLeap => 366,
                    Self::Day360 => 360,
                    Self::Standard => unreachable!(),
                };
                let year = 1970 + days.div_euclid(year_days);
                let mut doy = days.rem_euclid(year_days) as u32;
                let mut month = 1u32;
                while month <= 12 {
                    let md = self.month_days(year, month);
                    if doy < md {
                        return (year, month, doy + 1);
                    }
                    doy -= md;
                    month += 1;
                }
                (year, 12, 31)
            }
        }
    }
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Howard Hinnant's algorithm: days since 1970-01-01 for proleptic Gregorian dates.
fn days_from_civil_gregorian(y: i64, m: i64, d: i64) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = m + if m > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days_gregorian(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    (y, m as u32, d as u32)
}

/// Parses a CF time reference like `2025-07-15 00:00:00`, `2025-07-15T00:00:00Z`,
/// `2025-07-15 00:00:00 +06:00`, returning seconds since 1970-01-01 in `cal`.
fn parse_reference(raw: &str, cal: Calendar) -> Result<f64, D3dError> {
    let s = raw.trim();
    // Split date and time.
    let (date_part, rest) = if let Some(idx) = s.find(['T', 't']) {
        (&s[..idx], &s[idx + 1..])
    } else if let Some(idx) = s.find(' ') {
        (&s[..idx], s[idx + 1..].trim_start())
    } else {
        (s, "")
    };
    let date_toks: Vec<&str> = date_part.split('-').collect();
    if date_toks.len() != 3 && !(date_part.starts_with('-') && date_toks.len() == 4) {
        return Err(D3dError::Corrupt(format!(
            "invalid CF time reference date `{raw}`"
        )));
    }
    let (year, month, day) = if date_part.starts_with('-') {
        (
            format!("-{}", date_toks[1]).parse::<i64>(),
            date_toks[2].parse::<i64>(),
            date_toks[3].parse::<i64>(),
        )
    } else {
        (
            date_toks[0].parse::<i64>(),
            date_toks[1].parse::<i64>(),
            date_toks[2].parse::<i64>(),
        )
    };
    let year = year.map_err(|_| D3dError::Corrupt(format!("invalid year in `{raw}`")))?;
    let month = month.map_err(|_| D3dError::Corrupt(format!("invalid month in `{raw}`")))?;
    let day = day.map_err(|_| D3dError::Corrupt(format!("invalid day in `{raw}`")))?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return Err(D3dError::Corrupt(format!("out-of-range date in `{raw}`")));
    }
    // Separate optional timezone suffix from the time-of-day part.
    let rest = rest.trim();
    let (time_part, tz_secs) = split_timezone(rest)?;
    let mut hms = time_part.split(':');
    let hh: i64 = hms
        .next()
        .filter(|t| !t.is_empty())
        .map(|t| t.trim().parse::<i64>())
        .transpose()
        .map_err(|_| D3dError::Corrupt(format!("invalid hour in `{raw}`")))?
        .unwrap_or(0);
    let mm: i64 = hms
        .next()
        .map(|t| t.trim().parse::<i64>())
        .transpose()
        .map_err(|_| D3dError::Corrupt(format!("invalid minute in `{raw}`")))?
        .unwrap_or(0);
    let ss_raw = hms.next().unwrap_or("0").trim();
    let ss: f64 = if ss_raw.is_empty() {
        0.0
    } else {
        ss_raw
            .parse::<f64>()
            .map_err(|_| D3dError::Corrupt(format!("invalid second in `{raw}`")))?
    };
    if !(0..=23).contains(&hh) || !(0..=59).contains(&mm) || !(0.0..60.5).contains(&ss) {
        return Err(D3dError::Corrupt(format!(
            "out-of-range time of day in `{raw}`"
        )));
    }
    let days = cal.days_from_civil(year, month, day);
    Ok(days as f64 * 86400.0 + hh as f64 * 3600.0 + mm as f64 * 60.0 + ss - tz_secs)
}

/// Splits a trailing `Z` / `UTC` / `+HH:MM` / `-HHMM` timezone and returns `(time, offset_secs)`
/// where the offset is east-positive (to subtract from local time to get UTC).
fn split_timezone(s: &str) -> Result<(&str, f64), D3dError> {
    let s = s.trim();
    if s.is_empty() {
        return Ok((s, 0.0));
    }
    if let Some(rest) = s.strip_suffix(['Z', 'z']) {
        return Ok((rest.trim(), 0.0));
    }
    if s.len() >= 3 {
        let upper = s.to_ascii_uppercase();
        if upper.ends_with("UTC") || upper.ends_with("GMT") {
            return Ok((s[..s.len() - 3].trim(), 0.0));
        }
    }
    // Look for +/- after the hour part (index >= 1 to avoid the sign of a negative year).
    if let Some(idx) = s.rfind(['+', '-'])
        && idx > 0
        && let Ok(off) = parse_tz_offset(s[idx..].trim())
    {
        return Ok((s[..idx].trim(), off));
    }
    Ok((s, 0.0))
}

fn parse_tz_offset(tok: &str) -> Result<f64, D3dError> {
    let sign = if tok.starts_with('-') { -1.0 } else { 1.0 };
    let body = tok.trim_start_matches(['+', '-']);
    let (h, m) = if let Some((h, m)) = body.split_once(':') {
        (h, m)
    } else if body.len() == 4 {
        (&body[..2], &body[2..])
    } else if body.len() == 2 {
        (body, "0")
    } else {
        return Err(D3dError::Corrupt(format!("invalid timezone `{tok}`")));
    };
    let hh: f64 = h
        .parse()
        .map_err(|_| D3dError::Corrupt(format!("invalid timezone `{tok}`")))?;
    let mm: f64 = m
        .parse()
        .map_err(|_| D3dError::Corrupt(format!("invalid timezone `{tok}`")))?;
    Ok(sign * (hh * 3600.0 + mm * 60.0))
}

/// Parses CF time `units` (e.g. `"hours since 2025-07-15 00:00:00"`) and values into a
/// [`TimeAxis`] using `calendar` (default `standard`).
pub fn parse_cf_time(
    units: &str,
    calendar: Option<&str>,
    values: &[f64],
) -> Result<TimeAxis, D3dError> {
    let cal = Calendar::parse(calendar)?;
    let lower = units.to_ascii_lowercase();
    let split_at = lower.find(" since ").ok_or_else(|| {
        D3dError::UnsupportedFormat(format!(
            "unsupported CF time units `{units}` (expected `<unit> since <date>`)"
        ))
    })?;
    let unit = units[..split_at].trim().to_ascii_lowercase();
    let reference = &units[split_at + 7..];
    let scale = match unit.as_str() {
        "seconds" | "second" | "sec" | "secs" | "s" => 1.0,
        "minutes" | "minute" | "min" | "mins" | "m" => 60.0,
        "hours" | "hour" | "hr" | "hrs" | "h" => 3600.0,
        "days" | "day" | "d" => 86400.0,
        "milliseconds" | "millisecond" | "msec" | "msecs" | "ms" => 0.001,
        other => {
            return Err(D3dError::UnsupportedFormat(format!(
                "unsupported CF time unit `{other}` (supported: seconds, minutes, hours, days, milliseconds)"
            )));
        }
    };
    let base = parse_reference(reference, cal)
        .map_err(|e| D3dError::Corrupt(format!("invalid CF time units `{units}`: {e}")))?;
    let values_secs: Vec<f64> = values
        .iter()
        .map(|v| base + v * scale)
        .collect::<Vec<f64>>();
    // Validate all values are finite; preserve length otherwise.
    if values_secs.iter().any(|v| !v.is_finite()) {
        return Err(D3dError::Corrupt(
            "CF time variable contains non-finite values".into(),
        ));
    }
    Ok(TimeAxis {
        values_secs,
        bnds_secs: None,
        units: units.trim().to_string(),
        calendar: match cal {
            Calendar::Standard => calendar
                .map(|c| c.trim().to_string())
                .filter(|c| !c.is_empty())
                .unwrap_or_else(|| "standard".into()),
            other => other.name().to_string(),
        },
    })
}

/// Formats seconds-since-epoch as ISO-8601 UTC (`YYYY-MM-DDTHH:MM:SSZ`, fractional seconds only
/// when needed) using the proleptic Gregorian calendar.
pub fn format_secs_utc(secs: f64) -> String {
    format_calendar_secs(secs, Calendar::Standard)
}

/// Formats seconds as ISO-8601 UTC using a specific calendar's civil date conversion.
pub fn format_calendar_secs(secs: f64, cal: Calendar) -> String {
    if !secs.is_finite() {
        return "invalid".into();
    }
    let rounded_ms = (secs * 1000.0).round();
    let whole = rounded_ms.div_euclid(1000.0);
    let ms = rounded_ms.rem_euclid(1000.0);
    let days = whole.div_euclid(86400.0) as i64;
    let sod = whole.rem_euclid(86400.0) as i64;
    let (y, m, d) = cal.civil_from_days(days);
    let hh = sod / 3600;
    let mm = (sod % 3600) / 60;
    let ss = sod % 60;
    if ms == 0.0 {
        format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
    } else {
        format!(
            "{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}.{:03}Z",
            ms as u32
        )
    }
}

/// Parses an ISO-8601 UTC timestamp (`YYYY-MM-DD[T ]HH:MM[:SS[.fff]][Z|±HH:MM]`) into Unix
/// seconds (proleptic Gregorian calendar). A trailing `Z`/offset is honoured.
pub fn parse_iso_utc(s: &str) -> Result<f64, D3dError> {
    parse_reference(s, Calendar::Standard)
}

/// A parsed CF time axis.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TimeAxis {
    /// Seconds since 1970-01-01T00:00:00 in the axis calendar (UTC), one per timestep.
    pub values_secs: Vec<f64>,
    /// Optional CF `time_bnds` converted to the same seconds representation.
    #[serde(default)]
    pub bnds_secs: Option<Vec<[f64; 2]>>,
    /// Original CF `units` attribute.
    pub units: String,
    /// Effective calendar name (`standard`, `noleap`, `all_leap`, `360_day`, …).
    pub calendar: String,
}

impl TimeAxis {
    pub fn len(&self) -> usize {
        self.values_secs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values_secs.is_empty()
    }

    pub fn calendar_kind(&self) -> Calendar {
        Calendar::parse(Some(&self.calendar)).unwrap_or(Calendar::Standard)
    }

    pub fn iso_utc(&self, idx: usize) -> Option<String> {
        let secs = *self.values_secs.get(idx)?;
        Some(format_calendar_secs(secs, self.calendar_kind()))
    }

    pub fn iso_all(&self) -> Vec<String> {
        let cal = self.calendar_kind();
        self.values_secs
            .iter()
            .map(|&s| format_calendar_secs(s, cal))
            .collect()
    }

    /// All timestamps in the axis formatted with `format_calendar_secs`.
    pub fn range_secs(&self) -> Option<(f64, f64)> {
        let lo = self
            .values_secs
            .iter()
            .copied()
            .fold(f64::INFINITY, f64::min);
        let hi = self
            .values_secs
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max);
        lo.is_finite().then_some((lo, hi))
    }

    /// Index of the timestep closest to `secs`.
    pub fn index_nearest_secs(&self, secs: f64) -> Option<usize> {
        if self.values_secs.is_empty() || !secs.is_finite() {
            return None;
        }
        let mut best = 0usize;
        let mut best_d = f64::INFINITY;
        for (i, &v) in self.values_secs.iter().enumerate() {
            let d = (v - secs).abs();
            if d < best_d {
                best_d = d;
                best = i;
            }
        }
        Some(best)
    }

    /// Resolves a CLI/GUI time selector: either a 0-based integer index or an ISO timestamp
    /// (nearest timestep). Returns an error for out-of-range indices or bad timestamps.
    pub fn resolve_selector(&self, raw: &str) -> Result<usize, D3dError> {
        let t = raw.trim();
        if t.is_empty() {
            return Err(D3dError::BadArgs("empty time selector".into()));
        }
        if let Ok(idx) = t.parse::<usize>() {
            if idx < self.len() {
                return Ok(idx);
            }
            return Err(D3dError::BadArgs(format!(
                "time index {idx} out of range (0..{})",
                self.len()
            )));
        }
        let secs = parse_iso_utc(t)
            .map_err(|_| D3dError::BadArgs(format!("invalid --time `{raw}` (index or ISO UTC)")))?;
        self.index_nearest_secs(secs)
            .ok_or_else(|| D3dError::BadArgs(format!("time Axis is empty; cannot resolve `{raw}`")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hours_since_standard() {
        let ax = parse_cf_time("hours since 2025-07-15 00:00:00", None, &[0.0, 6.0, 24.0]).unwrap();
        assert_eq!(ax.len(), 3);
        assert_eq!(ax.iso_utc(0).unwrap(), "2025-07-15T00:00:00Z");
        assert_eq!(ax.iso_utc(1).unwrap(), "2025-07-15T06:00:00Z");
        assert_eq!(ax.iso_utc(2).unwrap(), "2025-07-16T00:00:00Z");
        assert_eq!(ax.calendar, "standard");
        assert_eq!(ax.resolve_selector("1").unwrap(), 1);
        assert_eq!(ax.resolve_selector("2025-07-15T05:40:00Z").unwrap(), 1);
        assert!(ax.resolve_selector("9").is_err());
    }

    #[test]
    fn parses_seconds_since_with_timezone_and_fraction() {
        let ax = parse_cf_time(
            "seconds since 2025-07-15 00:00:00 +06:00",
            Some("proleptic_gregorian"),
            &[0.0, 30.5],
        )
        .unwrap();
        assert_eq!(ax.iso_utc(0).unwrap(), "2025-07-14T18:00:00Z");
        assert_eq!(ax.iso_utc(1).unwrap(), "2025-07-14T18:00:30.500Z");
    }

    #[test]
    fn parses_days_noleap_360_and_all_leap() {
        let noleap = parse_cf_time("days since 2000-01-01", Some("noleap"), &[59.0, 60.0]).unwrap();
        assert_eq!(noleap.iso_utc(0).unwrap(), "2000-03-01T00:00:00Z");
        assert_eq!(noleap.iso_utc(1).unwrap(), "2000-03-02T00:00:00Z");
        let d360 = parse_cf_time("days since 2025-01-01", Some("360_day"), &[59.0, 360.0]).unwrap();
        assert_eq!(d360.iso_utc(0).unwrap(), "2025-02-30T00:00:00Z");
        assert_eq!(d360.iso_utc(1).unwrap(), "2026-01-01T00:00:00Z");
        let aleap = parse_cf_time("days since 2024-02-28", Some("all_leap"), &[1.0]).unwrap();
        assert_eq!(aleap.iso_utc(0).unwrap(), "2024-02-29T00:00:00Z");
    }

    #[test]
    fn rejects_unsupported_and_bad_units() {
        assert!(matches!(
            parse_cf_time("months since 2000-01-01", None, &[1.0]),
            Err(D3dError::UnsupportedFormat(_))
        ));
        assert!(matches!(
            parse_cf_time("days since 2000-01-01", Some("julian"), &[1.0]),
            Err(D3dError::UnsupportedFormat(_))
        ));
        assert!(parse_cf_time("days since not-a-date", None, &[1.0]).is_err());
        assert!(parse_cf_time("garbage", None, &[1.0]).is_err());
    }

    #[test]
    fn iso_roundtrip_and_precision() {
        let s = parse_iso_utc("1970-01-01T00:00:00Z").unwrap();
        assert_eq!(s, 0.0);
        let s = parse_iso_utc("2025-07-15T12:34:56Z").unwrap();
        assert_eq!(parse_iso_utc(&format_secs_utc(s)).unwrap(), s);
        let s2 = parse_iso_utc("2025-07-15 12:34:56.25+02:00").unwrap();
        assert_eq!(format_secs_utc(s2), "2025-07-15T10:34:56.250Z");
    }
}

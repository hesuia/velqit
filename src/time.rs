//! Timestamps (seconds since the Unix epoch) and how they are shown.

use std::time::{SystemTime, UNIX_EPOCH};

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// `YYYYMMDD-HHMMSS` in UTC.
pub fn stamp(t: u64) -> String {
    chrono::DateTime::from_timestamp(t as i64, 0).unwrap_or_default().format("%Y%m%d-%H%M%S").to_string()
}

/// Local `YYYY-MM-DD HH:MM`, or "不明" for 0.
pub fn datetime(t: u64) -> String {
    use chrono::TimeZone;
    match (t, chrono::Local.timestamp_opt(t as i64, 0).single()) {
        (1.., Some(d)) => d.format("%Y-%m-%d %H:%M").to_string(),
        _ => "不明".into(),
    }
}

/// Start of the local day containing `t`.
pub fn local_midnight(t: u64) -> u64 {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_opt(t as i64, 0)
        .single()
        .and_then(|d| d.date_naive().and_hms_opt(0, 0, 0))
        .and_then(|m| chrono::Local.from_local_datetime(&m).earliest())
        .map_or(t.saturating_sub(86400), |m| m.timestamp().max(0) as u64)
}

/// Short human-readable age like "3分前".
pub fn ago(t: u64) -> String {
    ago_from(t, now())
}

/// Like [`ago`], relative to `now` (taken once when formatting many rows).
pub fn ago_from(t: u64, now: u64) -> String {
    let d = now.saturating_sub(t);
    match d {
        0..60 => "たった今".into(),
        60..3600 => format!("{}分前", d / 60),
        3600..86400 => format!("{}時間前", d / 3600),
        _ => format!("{}日前", d / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamp_formats_utc() {
        assert_eq!(stamp(0), "19700101-000000");
        assert_eq!(stamp(1_709_210_096), "20240229-123456");
    }
}

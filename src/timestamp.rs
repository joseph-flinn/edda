//! UTC timestamps, formatted the way migration header lines require (T300 grammar).
//!
//! The crate deliberately has no date/time dependency, so the civil-date conversion
//! lives here (Howard Hinnant's `days_from_civil` algorithm).

/// Seconds since the Unix epoch.
pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default()
}

/// `unix` seconds as `YYYY-MM-DDTHH:MM:SSZ` (UTC, second precision).
pub fn format_utc(unix: i64) -> String {
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

/// Now, in the format of [`format_utc`].
pub fn now_utc() -> String {
    format_utc(unix_now())
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_known_instants() {
        assert_eq!(format_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_utc(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(format_utc(-1), "1969-12-31T23:59:59Z");
        assert_eq!(format_utc(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(format_utc(2_147_483_647), "2038-01-19T03:14:07Z");
    }

    #[test]
    fn now_is_well_formed() {
        let now = now_utc();
        let (date, clock) = now.split_once('T').expect("date and time");
        assert!(clock.ends_with('Z'));
        let parts: Vec<u32> = date
            .split('-')
            .chain(clock.trim_end_matches('Z').split(':'))
            .map(|p| p.parse().expect("numeric field"))
            .collect();
        assert_eq!(parts.len(), 6);
        assert!(parts[0] >= 2024 && parts[0] < 3000);
        assert!(parts[1] >= 1 && parts[1] <= 12);
        assert!(parts[2] >= 1 && parts[2] <= 31);
        assert!(now >= format_utc(unix_now() - 60));
    }
}

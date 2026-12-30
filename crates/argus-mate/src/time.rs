//! Times as the API and the sentences for the user write them.

/// The offset of local time from UTC at `unix`, in seconds.
#[cfg(unix)]
pub(crate) fn offset(unix: i64) -> i64 {
    let t = unix as libc::time_t;
    // SAFETY: `tm` is plain data that `localtime_r` fills in; both pointers are valid for
    // the call, and the result is checked before use.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let filled = unsafe { !libc::localtime_r(&t, &mut tm).is_null() };
    match filled {
        true => tm.tm_gmtoff as i64,
        false => 0,
    }
}

#[cfg(not(unix))]
pub(crate) fn offset(_unix: i64) -> i64 {
    0
}

/// Hours and minutes of the user's clock: `14:02`.
pub(crate) fn clock(unix: i64, offset: i64) -> String {
    let seconds = (unix + offset).rem_euclid(86_400);
    format!("{:02}:{:02}", seconds / 3_600, seconds % 3_600 / 60)
}

/// Unix seconds as an RFC 3339 time in UTC, for example `2026-12-29T10:15:00Z`.
pub(crate) fn rfc3339(unix: i64) -> String {
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400);
    // Days to a date: Howard Hinnant's `civil_from_days`.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        secs / 3_600,
        secs % 3_600 / 60,
        secs % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_is_written_for_the_api_and_for_the_user() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(rfc3339(1_798_539_300), "2026-12-29T10:15:00Z");
        assert_eq!(clock(1_798_539_300, 0), "10:15");
        assert_eq!(clock(1_798_539_300, 8 * 3_600), "18:15");
        assert_eq!(clock(1_798_539_300, -11 * 3_600), "23:15");
    }
}

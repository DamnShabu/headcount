//! Timestamps as accounts.json keeps them, and as rows show them.

use jiff::Timestamp;

/// `now` as stored: ISO 8601 to the second, in UTC (`+00:00`, as the
/// Python app wrote them).
pub fn stamp(now: Timestamp) -> String {
    now.strftime("%Y-%m-%dT%H:%M:%S+00:00").to_string()
}

/// "3m ago", "never launched". For display only, never for ordering.
pub fn relative_time(iso: Option<&str>, now: Timestamp) -> String {
    let Some(then) = iso.and_then(parse) else {
        return "never launched".to_owned();
    };
    let secs = now.duration_since(then).as_secs();
    if secs < 0 {
        return "just now".to_owned();
    }
    for (limit, div, unit) in
        [(60, 1, "s"), (3600, 60, "m"), (86_400, 3600, "h"), (2_592_000, 86_400, "d")]
    {
        if secs < limit {
            return format!("{}{unit} ago", secs / div);
        }
    }
    then.strftime("%Y-%m-%d").to_string()
}

/// A stored time; one without a zone is taken as UTC.
fn parse(iso: &str) -> Option<Timestamp> {
    iso.parse::<Timestamp>().ok().or_else(|| {
        jiff::civil::DateTime::strptime("%Y-%m-%dT%H:%M:%S%.f", iso)
            .ok()
            .and_then(|t| t.to_zoned_datetime(jiff::tz::TimeZone::UTC).ok())
            .map(|z| z.timestamp())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    #[test]
    fn a_stamp_is_to_the_second_in_utc() {
        assert_eq!(stamp(at("2026-09-22T05:00:00Z")), "2026-09-22T05:00:00+00:00");
        assert_eq!(stamp(at("2026-09-22T05:00:00.987654321Z")), "2026-09-22T05:00:00+00:00");
        assert_eq!(parse(&stamp(at("2026-09-22T05:00:00Z"))), Some(at("2026-09-22T05:00:00Z")));
    }

    #[test]
    fn times_read_back_as_how_long_ago() {
        let now = at("2026-09-29T12:00:00+00:00");
        let cases = [
            (Some("2026-09-29T11:59:30+00:00"), "30s ago"),
            (Some("2026-09-29T11:59:30.123456+00:00"), "29s ago"),
            (Some("2026-09-29T11:59:30.123456789+00:00"), "29s ago"),
            (Some("2026-09-29T06:59:30-05:00"), "30s ago"),
            (Some("2026-09-29T11:57:00+00:00"), "3m ago"),
            (Some("2026-09-29T07:00:00+00:00"), "5h ago"),
            (Some("2026-09-27T12:00:00+00:00"), "2d ago"),
            (Some("2026-06-01T12:00:00+00:00"), "2026-06-01"),
            (Some("2026-09-29T12:05:00+00:00"), "just now"),
            (Some("2026-09-29T11:59:30Z"), "30s ago"),
            (Some("2026-09-29T11:59:30"), "30s ago"),
            (Some("2026-09-29T11:59:30.123456"), "29s ago"),
            (Some("yesterday"), "never launched"),
            (None, "never launched"),
        ];
        for (iso, want) in cases {
            assert_eq!(relative_time(iso, now), want, "{iso:?}");
        }
    }
}

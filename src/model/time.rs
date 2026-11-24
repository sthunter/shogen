//! Timestamps: stored as RFC 3339 UTC text with milliseconds, shown
//! relative ("3h ago") in text output and absolute in JSON.

use jiff::Timestamp;

pub fn now() -> String {
    format(Timestamp::now())
}

pub fn format(ts: Timestamp) -> String {
    ts.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// "3h ago" for a stored timestamp. Falls back to the raw text if it doesn't parse.
pub fn relative(then: &str, now: Timestamp) -> String {
    let Ok(then_ts) = then.parse::<Timestamp>() else {
        return then.to_string();
    };
    let secs = now.as_second() - then_ts.as_second();
    match secs {
        s if s < 60 => "just now".to_string(),
        s if s < 3600 => format!("{}m ago", s / 60),
        s if s < 86_400 => format!("{}h ago", s / 3600),
        s => format!("{}d ago", s / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_has_milliseconds_and_z() {
        let ts: Timestamp = "2026-11-24T10:20:30.123456Z".parse().unwrap();
        assert_eq!(format(ts), "2026-11-24T10:20:30.123Z");
        let ts: Timestamp = "2026-11-24T10:20:30Z".parse().unwrap();
        assert_eq!(format(ts), "2026-11-24T10:20:30.000Z");
    }

    #[test]
    fn relative_table() {
        let now: Timestamp = "2026-11-24T12:00:00Z".parse().unwrap();
        let cases = [
            ("2026-11-24T12:00:00.000Z", "just now"),
            ("2026-11-24T11:59:10.000Z", "just now"),
            ("2026-11-24T11:55:00.000Z", "5m ago"),
            ("2026-11-24T09:00:00.000Z", "3h ago"),
            ("2026-11-21T12:00:00.000Z", "3d ago"),
            ("2026-11-25T12:00:00.000Z", "just now"),
            ("garbage", "garbage"),
        ];
        for (then, want) in cases {
            assert_eq!(relative(then, now), want, "{then}");
        }
    }
}

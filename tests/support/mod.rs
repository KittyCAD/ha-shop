use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// Match the millisecond UTC timestamps emitted by Haas Stats.
pub fn last_seen() -> String {
    let now = OffsetDateTime::now_utc();
    now.replace_millisecond(now.millisecond())
        .unwrap()
        .format(&Rfc3339)
        .unwrap()
}

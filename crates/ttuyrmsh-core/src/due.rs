//! Due dates on saved messages: ours, kept only here (the cache's `own`
//! table, kind "due", key "conv/message id"). No notifications: a status
//! on each saved item, overdue ones first.

use chrono::{Datelike, Duration, NaiveDate, Weekday};

/// The cache key of a saved message's due date.
pub fn key(conv: &str, message_id: &str) -> String {
    format!("{conv}/{message_id}")
}

/// A date as typed: "today", "tomorrow", "+3" or "+3d" (days), "+2w",
/// a weekday ("fri", "sexta": the next one, today excluded), "20/12",
/// "20/12/2027" or "2027-12-20". `None` when it is not a date.
pub fn parse(s: &str, today: NaiveDate) -> Option<NaiveDate> {
    let s = s.trim().to_lowercase();
    match s.as_str() {
        "today" | "hoje" => return Some(today),
        "tomorrow" | "tmr" | "amanhã" | "amanha" => return Some(today + Duration::days(1)),
        _ => {}
    }
    if let Some(n) = s.strip_prefix('+') {
        let (num, unit) = n.split_at(n.find(|c: char| !c.is_ascii_digit()).unwrap_or(n.len()));
        let num: i64 = num.parse().ok()?;
        let days = match unit.trim() {
            "" | "d" => num,
            "w" => num * 7,
            _ => return None,
        };
        return Some(today + Duration::days(days));
    }
    if let Some(w) = weekday(&s) {
        let ahead = (7 + w.num_days_from_monday() as i64 - today.weekday().num_days_from_monday() as i64) % 7;
        return Some(today + Duration::days(if ahead == 0 { 7 } else { ahead }));
    }
    if let Ok(d) = NaiveDate::parse_from_str(&s, "%Y-%m-%d") {
        return Some(d);
    }
    if let Ok(d) = NaiveDate::parse_from_str(&s, "%d/%m/%Y") {
        return Some(d);
    }
    // "20/12": this year, or next if it has passed
    let (d, m) = s.split_once('/')?;
    let (d, m): (u32, u32) = (d.parse().ok()?, m.parse().ok()?);
    let this = NaiveDate::from_ymd_opt(today.year(), m, d)?;
    Some(if this < today { NaiveDate::from_ymd_opt(today.year() + 1, m, d)? } else { this })
}

fn weekday(s: &str) -> Option<Weekday> {
    let s = s.trim_end_matches(['.', ',']);
    Some(match s {
        "mon" | "monday" | "seg" | "segunda" => Weekday::Mon,
        "tue" | "tuesday" | "ter" | "terça" | "terca" => Weekday::Tue,
        "wed" | "wednesday" | "qua" | "quarta" => Weekday::Wed,
        "thu" | "thursday" | "qui" | "quinta" => Weekday::Thu,
        "fri" | "friday" | "sex" | "sexta" => Weekday::Fri,
        "sat" | "saturday" | "sab" | "sáb" | "sábado" | "sabado" => Weekday::Sat,
        "sun" | "sunday" | "dom" | "domingo" => Weekday::Sun,
        _ => return None,
    })
}

/// How pressing a due date is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Overdue,
    Today,
    /// within 3 days
    Soon,
    Later,
}

/// The status of a due date: its level and what to show.
pub fn status(due: NaiveDate, today: NaiveDate) -> (Level, String) {
    let days = (due - today).num_days();
    match days {
        d if d < 0 => (Level::Overdue, if d == -1 { "overdue since yesterday".into() } else { format!("overdue {} days", -d) }),
        0 => (Level::Today, "due today".into()),
        1 => (Level::Soon, "due tomorrow".into()),
        d if d <= 3 => (Level::Soon, format!("due in {d} days")),
        _ => (Level::Later, format!("due {}", due.format("%d/%m"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_as_typed_and_their_status() {
        // a Monday
        let today = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let d = |y, m, d| NaiveDate::from_ymd_opt(y, m, d);
        assert_eq!(parse("today", today), d(2026, 12, 14));
        assert_eq!(parse("amanhã", today), d(2026, 12, 15));
        assert_eq!(parse("+3", today), d(2026, 12, 17));
        assert_eq!(parse("+2w", today), d(2026, 12, 28));
        assert_eq!(parse("fri", today), d(2026, 12, 18));
        assert_eq!(parse("segunda", today), d(2026, 12, 21));
        assert_eq!(parse("20/12", today), d(2026, 12, 20));
        assert_eq!(parse("10/01", today), d(2027, 1, 10));
        assert_eq!(parse("2027-03-01", today), d(2027, 3, 1));
        assert_eq!(parse("soon", today), None);

        assert_eq!(status(today - Duration::days(2), today), (Level::Overdue, "overdue 2 days".into()));
        assert_eq!(status(today, today).0, Level::Today);
        assert_eq!(status(today + Duration::days(3), today), (Level::Soon, "due in 3 days".into()));
        assert_eq!(status(today + Duration::days(9), today), (Level::Later, "due 23/12".into()));
    }
}

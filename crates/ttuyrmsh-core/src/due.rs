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

/// A moment as typed, for scheduled send: "10:00" or "10h" (today, or
/// tomorrow once it has passed), a day as `parse` reads it and a time
/// ("tomorrow 9:30", "fri 14h", "20/12 8:00"), or "+30m", "+2h", "+1d"
/// from `now`. `None` when it is not one.
pub fn parse_when(s: &str, now: chrono::NaiveDateTime) -> Option<chrono::NaiveDateTime> {
    let s = s.trim().to_lowercase();
    if let Some(n) = s.strip_prefix('+') {
        let (num, unit) = n.split_at(n.find(|c: char| !c.is_ascii_digit()).unwrap_or(n.len()));
        let num: i64 = num.parse().ok()?;
        let d = match unit.trim() {
            "m" | "min" => Duration::minutes(num),
            "h" => Duration::hours(num),
            "d" => Duration::days(num),
            _ => return None,
        };
        return Some(now + d);
    }
    let (day, time) = match s.rsplit_once(' ') {
        Some((d, t)) => (Some(d.trim()), t),
        None => (None, s.as_str()),
    };
    let time = clock(time)?;
    match day {
        Some(d) => Some(parse(d, now.date())?.and_time(time)),
        None => {
            let today = now.date().and_time(time);
            Some(if today <= now { today + Duration::days(1) } else { today })
        }
    }
}

/// "10:00", "9:30", "10h", "10h30", "14".
fn clock(s: &str) -> Option<chrono::NaiveTime> {
    let s = s.trim().trim_end_matches('h');
    let (h, m) = s.split_once([':', 'h']).unwrap_or((s, "0"));
    chrono::NaiveTime::from_hms_opt(h.parse().ok()?, if m.is_empty() { 0 } else { m.parse().ok()? }, 0)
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

        let now = today.and_hms_opt(9, 45, 0).unwrap();
        let at = |d: u32, h: u32, m: u32| NaiveDate::from_ymd_opt(2026, 12, d).unwrap().and_hms_opt(h, m, 0);
        assert_eq!(parse_when("10:00", now), at(14, 10, 0));
        assert_eq!(parse_when("9:00", now), at(15, 9, 0));
        assert_eq!(parse_when("14h30", now), at(14, 14, 30));
        assert_eq!(parse_when("amanhã 8h", now), at(15, 8, 0));
        assert_eq!(parse_when("fri 14:00", now), at(18, 14, 0));
        assert_eq!(parse_when("+30m", now), at(14, 10, 15));
        assert_eq!(parse_when("+2h", now), at(14, 11, 45));
        assert_eq!((parse_when("25:00", now), parse_when("soon", now)), (None, None));
    }
}

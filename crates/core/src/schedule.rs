//! A schedule's rule as plain data: when it next comes due in a time zone, and the rule in words.
//!
//! Times are local wall-clock times. Every function takes the time zone, so callers decide which
//! one applies and tests can pin it.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

use jiff::Timestamp;
use jiff::civil::{Date, Time};
use jiff::tz::AmbiguousOffset;
pub use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// The most schedules Mosspit keeps.
pub const MAX_SCHEDULES: usize = 50;
pub const NAME_LENGTH: usize = 60;
pub const MESSAGE_LENGTH: usize = 20_000;
pub const MIN_MINUTES: u16 = 5;
pub const MAX_MINUTES: u16 = 720;
pub const MAX_HOURS: u8 = 24;

const MINUTE_MS: i64 = 60_000;
const DAY_NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const DAYS_PLURAL: [&str; 7] = [
    "Mondays",
    "Tuesdays",
    "Wednesdays",
    "Thursdays",
    "Fridays",
    "Saturdays",
    "Sundays",
];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// A time of day on the local clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TimeOfDay {
    pub hour: u8,
    pub minute: u8,
}

/// A date on the local calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Day {
    pub year: i16,
    pub month: u8,
    pub day: u8,
}

/// When a schedule comes due.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum Repeat {
    Daily {
        at: TimeOfDay,
    },
    Weekdays {
        at: TimeOfDay,
    },
    /// On the chosen days of the week, Monday 1 to Sunday 7.
    Days {
        days: Vec<u8>,
        at: TimeOfDay,
    },
    /// At `minute` past every `every`th hour, counted from local midnight.
    Hours {
        every: u8,
        minute: u8,
    },
    /// Every `every` minutes, counted from when the schedule was last saved or resumed.
    Minutes {
        every: u16,
    },
    Once {
        on: Day,
        at: TimeOfDay,
    },
}

/// What to do with an occurrence that came due while Mosspit wasn't running.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum CatchUp {
    /// Run once, late, when Mosspit next runs.
    RunLate,
    /// Record it as missed.
    Skip,
}

impl Repeat {
    /// Checks the rule, saying what to change when it can't be used.
    pub fn check(&self) -> Result<(), String> {
        let time = |at: &TimeOfDay| {
            if at.hour > 23 || at.minute > 59 {
                Err("Choose a time of day.".to_owned())
            } else {
                Ok(())
            }
        };
        match self {
            Self::Daily { at } | Self::Weekdays { at } => time(at),
            Self::Days { days, at } => {
                if days.is_empty() {
                    return Err("Choose at least one day.".into());
                }
                if days.iter().any(|d| !(1..=7).contains(d)) {
                    return Err("Choose days from Monday to Sunday.".into());
                }
                time(at)
            }
            Self::Hours { every, minute } => {
                if !(1..=MAX_HOURS).contains(every) {
                    return Err("Choose every 1 to 24 hours.".into());
                }
                if *minute > 59 {
                    return Err("Choose 0 to 59 minutes past the hour.".into());
                }
                Ok(())
            }
            Self::Minutes { every } => {
                if *every < MIN_MINUTES {
                    return Err(format!("The shortest is {MIN_MINUTES} minutes."));
                }
                if *every > MAX_MINUTES {
                    return Err(format!(
                        "The longest is {MAX_MINUTES} minutes. For longer, use every few hours."
                    ));
                }
                Ok(())
            }
            Self::Once { on, at } => {
                date_of(*on).ok_or_else(|| "Choose a date that exists.".to_owned())?;
                time(at)
            }
        }
    }

    /// The rule with its days in order and each once.
    pub fn tidy(self) -> Self {
        match self {
            Self::Days { mut days, at } => {
                days.sort_unstable();
                days.dedup();
                Self::Days { days, at }
            }
            other => other,
        }
    }

    pub fn is_once(&self) -> bool {
        matches!(self, Self::Once { .. })
    }
}

/// The first time the rule comes due strictly after `after_ms`, in Unix milliseconds, or none
/// when it never will again. `anchor_ms` is when an every-few-minutes rule counts from. A time
/// skipped when clocks go forward comes due just after the gap, and a repeated one only once.
pub fn next_after(repeat: &Repeat, after_ms: i64, anchor_ms: i64, zone: &TimeZone) -> Option<i64> {
    let start = local_date(after_ms, zone)?;
    let on_days = |matches: &dyn Fn(Date) -> bool, at: TimeOfDay| {
        // A week and a day of candidates always holds the next one, whatever the days chosen.
        let mut date = start.yesterday().ok()?;
        for _ in 0..9 {
            if matches(date)
                && let Some(due) = resolve(date, at.hour, at.minute, zone)
                && due > after_ms
            {
                return Some(due);
            }
            date = date.tomorrow().ok()?;
        }
        None
    };
    match repeat {
        Repeat::Daily { at } => on_days(&|_| true, *at),
        Repeat::Weekdays { at } => on_days(&|date| weekday(date) <= 5, *at),
        Repeat::Days { days, at } => on_days(&|date| days.contains(&weekday(date)), *at),
        Repeat::Hours { every, minute } => {
            let every = usize::from((*every).clamp(1, MAX_HOURS));
            let mut date = start.yesterday().ok()?;
            for _ in 0..4 {
                for hour in (0..24u8).step_by(every) {
                    if let Some(due) = resolve(date, hour, *minute, zone)
                        && due > after_ms
                    {
                        return Some(due);
                    }
                }
                date = date.tomorrow().ok()?;
            }
            None
        }
        Repeat::Minutes { every } => {
            let step = i64::from((*every).max(1)) * MINUTE_MS;
            if after_ms < anchor_ms {
                return Some(anchor_ms + step);
            }
            let passed = (after_ms - anchor_ms) / step;
            Some(anchor_ms + (passed + 1) * step)
        }
        Repeat::Once { on, at } => {
            let due = resolve(date_of(*on)?, at.hour, at.minute, zone)?;
            (due > after_ms).then_some(due)
        }
    }
}

/// The rule in words, such as "Weekdays at 09:00" or "Every 30 minutes". A date in another year
/// than `this_year` says its year.
pub fn describe(repeat: &Repeat, hour12: bool, this_year: i16) -> String {
    match repeat {
        Repeat::Daily { at } => format!("Every day at {}", clock(*at, hour12)),
        Repeat::Weekdays { at } => format!("Weekdays at {}", clock(*at, hour12)),
        Repeat::Days { days, at } => {
            let mut days = days.clone();
            days.sort_unstable();
            days.dedup();
            let when = match days.as_slice() {
                [1, 2, 3, 4, 5, 6, 7] => "Every day".to_owned(),
                [1, 2, 3, 4, 5] => "Weekdays".to_owned(),
                [6, 7] => "Weekends".to_owned(),
                [one] => day_name(*one, &DAYS_PLURAL).to_owned(),
                many => {
                    let names: Vec<&str> = many.iter().map(|d| day_name(*d, &DAY_NAMES)).collect();
                    match names.split_last() {
                        Some((last, rest)) if !rest.is_empty() => {
                            format!("{} and {last}", rest.join(", "))
                        }
                        _ => names.join(""),
                    }
                }
            };
            format!("{when} at {}", clock(*at, hour12))
        }
        Repeat::Hours { every, minute } => {
            let past = if *minute == 0 {
                "on the hour".to_owned()
            } else {
                format!("at {minute} past")
            };
            match every {
                24 => format!(
                    "Every day at {}",
                    clock(
                        TimeOfDay {
                            hour: 0,
                            minute: *minute
                        },
                        hour12
                    )
                ),
                1 => format!("Every hour, {past}"),
                n => format!("Every {n} hours, {past}"),
            }
        }
        Repeat::Minutes { every } => format!("Every {every} minutes"),
        Repeat::Once { on, at } => {
            let month = MONTHS
                .get(usize::from(on.month.saturating_sub(1)))
                .copied()
                .unwrap_or("");
            let year = if on.year == this_year {
                String::new()
            } else {
                format!(" {}", on.year)
            };
            format!("Once on {} {month}{year} at {}", on.day, clock(*at, hour12))
        }
    }
}

/// A time of day on a 24-hour clock, such as "09:00", or a 12-hour one, such as "9:00 AM".
pub fn clock(at: TimeOfDay, hour12: bool) -> String {
    if !hour12 {
        return format!("{:02}:{:02}", at.hour, at.minute);
    }
    let half = if at.hour < 12 { "AM" } else { "PM" };
    let hour = match at.hour % 12 {
        0 => 12,
        h => h,
    };
    format!("{hour}:{:02} {half}", at.minute)
}

/// The system's time zone as it is now.
pub fn system_zone() -> TimeZone {
    TimeZone::system()
}

/// The local year at an instant.
pub fn year_at(ms: i64, zone: &TimeZone) -> i16 {
    local_date(ms, zone).map_or(1970, Date::year)
}

/// Held while this copy of Mosspit runs schedules. The system lets go of it when the process
/// ends, however it ends.
#[derive(Debug)]
pub struct SchedulerLock {
    _file: File,
}

impl SchedulerLock {
    /// Takes the lock file at `path`, or returns none when another process holds it.
    pub fn take(path: &Path) -> io::Result<Option<Self>> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self { _file: file })),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(error)) => Err(error),
        }
    }
}

fn day_name(day: u8, names: &[&'static str; 7]) -> &'static str {
    names
        .get(usize::from(day.saturating_sub(1)))
        .copied()
        .unwrap_or("")
}

/// Monday 1 to Sunday 7.
fn weekday(date: Date) -> u8 {
    u8::try_from(date.weekday().to_monday_one_offset()).unwrap_or(1)
}

fn date_of(day: Day) -> Option<Date> {
    Date::new(
        day.year,
        i8::try_from(day.month).ok()?,
        i8::try_from(day.day).ok()?,
    )
    .ok()
}

fn local_date(ms: i64, zone: &TimeZone) -> Option<Date> {
    Some(
        zone.to_datetime(Timestamp::from_millisecond(ms).ok()?)
            .date(),
    )
}

/// The instant a local date and time stand for. In a gap it is the moment the clocks land on,
/// and in a fold the first of the two.
fn resolve(date: Date, hour: u8, minute: u8, zone: &TimeZone) -> Option<i64> {
    let time = Time::new(i8::try_from(hour).ok()?, i8::try_from(minute).ok()?, 0, 0).ok()?;
    let local = date.to_datetime(time);
    let instant = match zone.to_ambiguous_timestamp(local).offset() {
        AmbiguousOffset::Unambiguous { offset } => offset.to_timestamp(local).ok()?,
        AmbiguousOffset::Fold { before, .. } => before.to_timestamp(local).ok()?,
        AmbiguousOffset::Gap { after, .. } => {
            // Read with the later offset the time falls just before the gap, so the next
            // transition is where the clocks land.
            let early = after.to_timestamp(local).ok()?;
            zone.following(early).next()?.timestamp()
        }
    };
    Some(instant.as_millisecond())
}

#[cfg(test)]
mod tests;

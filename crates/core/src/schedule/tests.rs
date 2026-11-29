//! When a rule comes due, pinned to zones that change their clocks, and the rule in words.

use super::*;

fn zone(name: &str) -> TimeZone {
    TimeZone::get(name).unwrap()
}

fn melbourne() -> TimeZone {
    zone("Australia/Melbourne")
}

fn new_york() -> TimeZone {
    zone("America/New_York")
}

/// An instant written with its offset, such as "2026-10-04T03:00+11:00".
fn ms(text: &str) -> i64 {
    text.parse::<Timestamp>().unwrap().as_millisecond()
}

fn at(hour: u8, minute: u8) -> TimeOfDay {
    TimeOfDay { hour, minute }
}

fn daily(hour: u8, minute: u8) -> Repeat {
    Repeat::Daily {
        at: at(hour, minute),
    }
}

/// Each due time after `from`, the next counted from the one before.
fn series(repeat: &Repeat, from: i64, zone: &TimeZone, count: usize) -> Vec<i64> {
    let mut out = Vec::new();
    let mut after = from;
    for _ in 0..count {
        let Some(due) = next_after(repeat, after, from, zone) else {
            break;
        };
        out.push(due);
        after = due;
    }
    out
}

#[test]
fn a_daily_time_keeps_its_place_on_the_clock_across_both_of_melbourne_s_changes() {
    let z = melbourne();
    let nine = daily(9, 0);
    // Clocks go forward at 02:00 on 4 October 2026.
    assert_eq!(
        series(&nine, ms("2026-10-03T08:00+10:00"), &z, 3),
        [
            ms("2026-10-03T09:00+10:00"),
            ms("2026-10-04T09:00+11:00"),
            ms("2026-10-05T09:00+11:00"),
        ]
    );
    // Clocks go back at 03:00 on 5 April 2026.
    assert_eq!(
        series(&nine, ms("2026-04-04T10:00+11:00"), &z, 2),
        [ms("2026-04-05T09:00+10:00"), ms("2026-04-06T09:00+10:00")]
    );
}

#[test]
fn a_daily_time_keeps_its_place_on_the_clock_across_both_of_new_york_s_changes() {
    let z = new_york();
    let nine = daily(9, 0);
    // Clocks go forward at 02:00 on 8 March 2026.
    assert_eq!(
        series(&nine, ms("2026-03-07T10:00-05:00"), &z, 2),
        [ms("2026-03-08T09:00-04:00"), ms("2026-03-09T09:00-04:00")]
    );
    // Clocks go back at 02:00 on 1 November 2026.
    assert_eq!(
        series(&nine, ms("2026-10-31T10:00-04:00"), &z, 2),
        [ms("2026-11-01T09:00-05:00"), ms("2026-11-02T09:00-05:00")]
    );
}

#[test]
fn a_time_in_the_skipped_hour_runs_when_the_clocks_land() {
    let z = melbourne();
    // 02:30 doesn't exist on 4 October, so it comes due at 03:00, the first moment that does.
    assert_eq!(
        series(&daily(2, 30), ms("2026-10-03T12:00+10:00"), &z, 2),
        [ms("2026-10-04T03:00+11:00"), ms("2026-10-05T02:30+11:00")]
    );
    let z = new_york();
    assert_eq!(
        series(&daily(2, 30), ms("2026-03-07T12:00-05:00"), &z, 2),
        [ms("2026-03-08T03:00-04:00"), ms("2026-03-09T02:30-04:00")]
    );
}

#[test]
fn a_time_in_the_repeated_hour_runs_once_the_first_time() {
    let z = melbourne();
    // 02:30 happens twice on 5 April: first at +11, then at +10. Only the first counts.
    assert_eq!(
        series(&daily(2, 30), ms("2026-04-04T12:00+11:00"), &z, 2),
        [ms("2026-04-05T02:30+11:00"), ms("2026-04-06T02:30+10:00")]
    );
    let z = new_york();
    assert_eq!(
        series(&daily(1, 30), ms("2026-10-31T12:00-04:00"), &z, 2),
        [ms("2026-11-01T01:30-04:00"), ms("2026-11-02T01:30-05:00")]
    );
}

#[test]
fn every_hour_skips_nothing_and_repeats_nothing_when_the_clocks_change() {
    let z = melbourne();
    let half_past = Repeat::Hours {
        every: 1,
        minute: 30,
    };
    assert_eq!(
        series(&half_past, ms("2026-10-04T01:00+10:00"), &z, 3),
        [
            ms("2026-10-04T01:30+10:00"),
            ms("2026-10-04T03:00+11:00"),
            ms("2026-10-04T03:30+11:00"),
        ]
    );
    assert_eq!(
        series(&half_past, ms("2026-04-05T01:00+11:00"), &z, 3),
        [
            ms("2026-04-05T01:30+11:00"),
            ms("2026-04-05T02:30+11:00"),
            ms("2026-04-05T03:30+10:00"),
        ]
    );
    let on_the_hour = Repeat::Hours {
        every: 1,
        minute: 0,
    };
    let z = new_york();
    assert_eq!(
        series(&on_the_hour, ms("2026-03-08T00:30-05:00"), &z, 3),
        [
            ms("2026-03-08T01:00-05:00"),
            ms("2026-03-08T03:00-04:00"),
            ms("2026-03-08T04:00-04:00"),
        ]
    );
}

#[test]
fn every_few_hours_counts_from_midnight() {
    let z = melbourne();
    let five = Repeat::Hours {
        every: 5,
        minute: 15,
    };
    assert_eq!(
        series(&five, ms("2026-06-10T21:00+10:00"), &z, 6),
        [
            ms("2026-06-11T00:15+10:00"),
            ms("2026-06-11T05:15+10:00"),
            ms("2026-06-11T10:15+10:00"),
            ms("2026-06-11T15:15+10:00"),
            ms("2026-06-11T20:15+10:00"),
            ms("2026-06-12T00:15+10:00"),
        ]
    );
    let day = Repeat::Hours {
        every: 24,
        minute: 0,
    };
    assert_eq!(
        series(&day, ms("2026-06-10T21:00+10:00"), &z, 2),
        [ms("2026-06-11T00:00+10:00"), ms("2026-06-12T00:00+10:00")]
    );
}

#[test]
fn every_few_minutes_counts_from_when_it_was_saved_and_ignores_the_clock_changing() {
    let z = melbourne();
    let thirty = Repeat::Minutes { every: 30 };
    let saved = ms("2026-10-04T01:07+10:00");
    assert_eq!(
        next_after(&thirty, saved, saved, &z),
        Some(ms("2026-10-04T01:37+10:00"))
    );
    // Thirty minutes later on the clock that just jumped forward an hour.
    assert_eq!(
        next_after(&thirty, ms("2026-10-04T01:40+10:00"), saved, &z),
        Some(ms("2026-10-04T03:07+11:00"))
    );
    // Long after, the next is still on the same half-hour steps.
    assert_eq!(
        next_after(&thirty, saved + 10 * 60 * 60_000 + 1, saved, &z),
        Some(saved + 10 * 60 * 60_000 + 30 * 60_000)
    );
}

#[test]
fn weekdays_and_chosen_days_skip_the_others() {
    let z = new_york();
    let weekdays = Repeat::Weekdays { at: at(9, 0) };
    // Friday 10:00, so the next is Monday.
    assert_eq!(
        next_after(&weekdays, ms("2026-06-12T10:00-04:00"), 0, &z),
        Some(ms("2026-06-15T09:00-04:00"))
    );
    let wednesdays = Repeat::Days {
        days: vec![3],
        at: at(17, 45),
    };
    assert_eq!(
        series(&wednesdays, ms("2026-06-12T10:00-04:00"), &z, 2),
        [ms("2026-06-17T17:45-04:00"), ms("2026-06-24T17:45-04:00")]
    );
}

#[test]
fn month_ends_leap_days_and_midnight_come_due_where_they_should() {
    let z = melbourne();
    assert_eq!(
        series(&daily(23, 30), ms("2026-04-30T23:00+10:00"), &z, 2),
        [ms("2026-04-30T23:30+10:00"), ms("2026-05-01T23:30+10:00")]
    );
    assert_eq!(
        series(&daily(0, 0), ms("2026-12-31T23:59+11:00"), &z, 2),
        [ms("2027-01-01T00:00+11:00"), ms("2027-01-02T00:00+11:00")]
    );
    // Exactly at midnight the next one is the following midnight.
    assert_eq!(
        next_after(&daily(0, 0), ms("2027-01-01T00:00+11:00"), 0, &z),
        Some(ms("2027-01-02T00:00+11:00"))
    );
    // 2028 has a 29 February and 2027 doesn't.
    assert_eq!(
        series(&daily(12, 0), ms("2028-02-28T13:00+11:00"), &z, 2),
        [ms("2028-02-29T12:00+11:00"), ms("2028-03-01T12:00+11:00")]
    );
    let leap = Repeat::Once {
        on: Day {
            year: 2028,
            month: 2,
            day: 29,
        },
        at: at(8, 0),
    };
    assert!(leap.check().is_ok());
    assert_eq!(
        next_after(&leap, ms("2028-01-01T00:00+11:00"), 0, &z),
        Some(ms("2028-02-29T08:00+11:00"))
    );
    let not_leap = Repeat::Once {
        on: Day {
            year: 2027,
            month: 2,
            day: 29,
        },
        at: at(8, 0),
    };
    assert_eq!(not_leap.check().unwrap_err(), "Choose a date that exists.");
    assert_eq!(next_after(&not_leap, 0, 0, &z), None);
}

#[test]
fn once_comes_due_once_and_then_never() {
    let z = new_york();
    let once = Repeat::Once {
        on: Day {
            year: 2026,
            month: 12,
            day: 3,
        },
        at: at(14, 0),
    };
    let due = ms("2026-12-03T14:00-05:00");
    assert_eq!(next_after(&once, due - 1, 0, &z), Some(due));
    assert_eq!(next_after(&once, due, 0, &z), None);
}

#[test]
fn the_same_rule_follows_the_zone_it_is_given() {
    let nine = daily(9, 0);
    let after = ms("2026-06-09T20:00Z");
    assert_eq!(
        next_after(&nine, after, 0, &melbourne()),
        Some(ms("2026-06-10T09:00+10:00"))
    );
    assert_eq!(
        next_after(&nine, after, 0, &new_york()),
        Some(ms("2026-06-10T09:00-04:00"))
    );
}

#[test]
fn a_rule_that_can_t_be_used_says_what_to_change() {
    let bad = |repeat: Repeat| repeat.check().unwrap_err();
    assert_eq!(
        bad(Repeat::Days {
            days: vec![],
            at: at(9, 0)
        }),
        "Choose at least one day."
    );
    assert_eq!(bad(daily(24, 0)), "Choose a time of day.");
    assert_eq!(
        bad(Repeat::Minutes { every: 4 }),
        "The shortest is 5 minutes."
    );
    assert_eq!(
        bad(Repeat::Minutes { every: 721 }),
        "The longest is 720 minutes. For longer, use every few hours."
    );
    assert_eq!(
        bad(Repeat::Hours {
            every: 0,
            minute: 0
        }),
        "Choose every 1 to 24 hours."
    );
    assert_eq!(
        bad(Repeat::Hours {
            every: 2,
            minute: 60
        }),
        "Choose 0 to 59 minutes past the hour."
    );
    assert!(Repeat::Minutes { every: 5 }.check().is_ok());
    assert!(Repeat::Minutes { every: 720 }.check().is_ok());
    assert_eq!(
        Repeat::Days {
            days: vec![5, 1, 5, 3],
            at: at(9, 0)
        }
        .tidy(),
        Repeat::Days {
            days: vec![1, 3, 5],
            at: at(9, 0)
        }
    );
}

#[test]
fn the_rule_reads_as_a_person_would_say_it() {
    let words = |repeat: Repeat| describe(&repeat, false, 2026);
    assert_eq!(words(daily(9, 0)), "Every day at 09:00");
    assert_eq!(
        words(Repeat::Weekdays { at: at(9, 0) }),
        "Weekdays at 09:00"
    );
    assert_eq!(
        words(Repeat::Days {
            days: vec![1, 3, 5],
            at: at(7, 5)
        }),
        "Mon, Wed and Fri at 07:05"
    );
    assert_eq!(
        words(Repeat::Days {
            days: vec![2],
            at: at(18, 0)
        }),
        "Tuesdays at 18:00"
    );
    assert_eq!(
        words(Repeat::Days {
            days: vec![6, 7],
            at: at(10, 0)
        }),
        "Weekends at 10:00"
    );
    assert_eq!(
        words(Repeat::Days {
            days: vec![1, 2, 3, 4, 5],
            at: at(10, 0)
        }),
        "Weekdays at 10:00"
    );
    assert_eq!(words(Repeat::Minutes { every: 30 }), "Every 30 minutes");
    assert_eq!(
        words(Repeat::Hours {
            every: 1,
            minute: 0
        }),
        "Every hour, on the hour"
    );
    assert_eq!(
        words(Repeat::Hours {
            every: 3,
            minute: 15
        }),
        "Every 3 hours, at 15 past"
    );
    let once = |year| Repeat::Once {
        on: Day {
            year,
            month: 12,
            day: 3,
        },
        at: at(14, 0),
    };
    assert_eq!(words(once(2026)), "Once on 3 Dec at 14:00");
    assert_eq!(words(once(2027)), "Once on 3 Dec 2027 at 14:00");
}

#[test]
fn hours_follow_a_twelve_hour_habit_when_asked() {
    assert_eq!(
        describe(&Repeat::Weekdays { at: at(9, 0) }, true, 2026),
        "Weekdays at 9:00 AM"
    );
    assert_eq!(clock(at(0, 5), true), "12:05 AM");
    assert_eq!(clock(at(12, 0), true), "12:00 PM");
    assert_eq!(clock(at(23, 59), true), "11:59 PM");
    assert_eq!(clock(at(23, 59), false), "23:59");
}

#[test]
fn only_one_holder_of_the_lock_file_at_a_time() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db.lock");
    let first = SchedulerLock::take(&path).unwrap();
    assert!(first.is_some());
    assert!(SchedulerLock::take(&path).unwrap().is_none());
    drop(first);
    assert!(SchedulerLock::take(&path).unwrap().is_some());
}

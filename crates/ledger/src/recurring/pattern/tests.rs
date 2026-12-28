use super::*;

fn date(iso: &str) -> Date {
    Date::from_iso(iso).unwrap()
}

fn paid(days: &[(&str, i128)]) -> Vec<Paid> {
    days.iter()
        .map(|&(on, minor)| Paid {
            on: date(on),
            minor,
        })
        .collect()
}

fn same_price(days: &[&str]) -> Vec<Paid> {
    let days: Vec<(&str, i128)> = days.iter().map(|&on| (on, -1_099)).collect();
    paid(&days)
}

fn on_working_days(due: impl Iterator<Item = Date>) -> Vec<Paid> {
    due.map(|mut on| {
        while on.is_weekend() {
            on = on.plus_days(1).unwrap();
        }
        Paid { on, minor: -1_099 }
    })
    .collect()
}

fn monthly_on(day: u8, first: &str, months: i32) -> impl Iterator<Item = Date> {
    let first = Month::from(date(first));
    (0..months).map(move |n| first.plus(n).unwrap().day_or_last(day))
}

fn every(days: usize, first: &str, times: i32) -> Vec<Paid> {
    let first = date(first);
    (0..times)
        .map(|n| Paid {
            on: first.plus_days(n * i32::try_from(days).unwrap()).unwrap(),
            minor: -340,
        })
        .collect()
}

fn next(cadence: Cadence, paid: &[Paid], today: &str) -> NextDue {
    let newest = paid.last().unwrap().on;
    match cadence.state(paid, newest, date(today)) {
        PaymentState::Expected { next: Some(next) } => next,
        other => panic!("{other:?}"),
    }
}

fn exactly(on: &str) -> NextDue {
    NextDue {
        on: date(on),
        exact: true,
    }
}

fn about(on: &str) -> NextDue {
    NextDue {
        on: date(on),
        exact: false,
    }
}

#[test]
fn each_cadence_is_found_from_three_payments() {
    for (days, cadence) in [
        (["2026-11-04", "2026-11-11", "2026-11-18"], Cadence::Weekly),
        (["2026-09-18", "2026-10-18", "2026-11-18"], Cadence::Monthly),
        (
            ["2026-03-02", "2026-06-02", "2026-09-02"],
            Cadence::Quarterly,
        ),
        (["2024-02-29", "2025-02-28", "2026-02-28"], Cadence::Yearly),
    ] {
        let paid = same_price(&days);
        assert_eq!(Cadence::found_in(&paid), Some(cadence));
        assert_eq!(
            Cadence::found_in(&paid[1..]).is_some(),
            cadence == Cadence::Yearly
        );
    }
    assert_eq!(Cadence::found_in(&[]), None);
}

#[test]
fn payments_moved_off_weekends_are_found_whichever_day_they_fall_on() {
    for day in 1..=31 {
        for length in [3, 6, 24] {
            for first in 1..=12 {
                let first = format!("2024-{first:02}-01");
                let paid = on_working_days(monthly_on(day, &first, length));
                assert_eq!(
                    Cadence::found_in(&paid),
                    Some(Cadence::Monthly),
                    "{length} from {first} on the {day}"
                );
                assert_eq!(Cadence::Monthly.on_schedule(&paid), paid);
            }
        }
        for (step, cadence) in [(3, Cadence::Quarterly), (12, Cadence::Yearly)] {
            let due = monthly_on(day, "2020-01-01", 72).step_by(step);
            let paid = on_working_days(due);
            assert_eq!(Cadence::found_in(&paid), Some(cadence), "on the {day}");
        }
    }
}

#[test]
fn a_weekly_payment_moved_by_bank_holidays_is_found() {
    let paid = same_price(&[
        "2026-03-20",
        "2026-03-27",
        "2026-04-07",
        "2026-04-10",
        "2026-04-17",
        "2026-04-24",
        "2026-05-01",
        "2026-05-08",
        "2026-05-15",
    ]);
    assert_eq!(Cadence::found_in(&paid), Some(Cadence::Weekly));
    assert_eq!(
        next(Cadence::Weekly, &paid, "2026-05-16"),
        exactly("2026-05-22")
    );
}

#[test]
fn two_payments_a_year_apart_need_the_same_amount_and_three_do_not() {
    let same = paid(&[("2025-03-04", -5_999), ("2026-03-05", -5_999)]);
    assert_eq!(Cadence::found_in(&same), Some(Cadence::Yearly));
    let rising = paid(&[
        ("2024-03-04", -30_000),
        ("2025-03-04", -32_000),
        ("2026-03-04", -34_500),
    ]);
    assert_eq!(Cadence::found_in(&rising), Some(Cadence::Yearly));
    assert_eq!(Cadence::found_in(&rising[1..]), None);
}

#[test]
fn shopping_is_not_a_pattern_whether_its_amounts_or_its_days_change() {
    let weekly_shop = paid(&[
        ("2026-11-07", -6_120),
        ("2026-11-14", -4_875),
        ("2026-11-21", -7_002),
        ("2026-11-28", -5_518),
    ]);
    assert_eq!(Cadence::found_in(&weekly_shop), None);
    let monthly_shop = paid(&[
        ("2026-09-07", -6_120),
        ("2026-10-07", -4_875),
        ("2026-11-07", -7_002),
    ]);
    assert_eq!(Cadence::found_in(&monthly_shop), None);
    let coffees = same_price(&[
        "2026-10-01",
        "2026-10-02",
        "2026-10-06",
        "2026-10-16",
        "2026-10-19",
        "2026-10-20",
        "2026-11-04",
        "2026-11-11",
        "2026-11-18",
    ]);
    assert_eq!(Cadence::found_in(&coffees), None);
}

#[test]
fn a_payment_every_day_two_weeks_or_four_weeks_is_none_of_the_four() {
    for days in [1, 14, 28, 45, 60, 180] {
        for times in 3..16 {
            assert_eq!(
                Cadence::found_in(&every(days, "2025-01-03", times)),
                None,
                "{times} payments {days} days apart"
            );
        }
    }
    for times in 3..40 {
        let thirty = every(30, "2025-01-03", times);
        assert_eq!(Cadence::found_in(&thirty), Some(Cadence::Monthly));
    }
}

#[test]
fn a_price_rise_keeps_one_pattern_and_says_when() {
    let mut payments = same_price(&["2026-07-18", "2026-08-18", "2026-09-18", "2026-10-18"]);
    payments[3].minor = -1_299;
    for later in ["2026-11-18", "2026-12-18"] {
        assert_eq!(Cadence::found_in(&payments), Some(Cadence::Monthly));
        assert_eq!(
            last_change(&payments),
            Some(Changed {
                on: date("2026-10-18"),
                before: -1_099
            })
        );
        payments.extend(paid(&[(later, -1_299)]));
    }
    assert_eq!(last_change(&payments[..3]), None);
}

#[test]
fn a_payment_between_two_due_dates_is_not_part_of_the_schedule() {
    let paid = paid(&[
        ("2026-09-18", -1_099),
        ("2026-10-18", -1_099),
        ("2026-10-25", -4_000),
        ("2026-11-18", -1_099),
    ]);
    let kept = Cadence::Monthly.on_schedule(&paid);
    assert_eq!(kept, [paid[0], paid[1], paid[3]]);
    assert_eq!(last_change(&kept), None);
}

#[test]
fn a_date_is_exact_only_when_the_days_hold() {
    let first = same_price(&["2026-09-01", "2026-10-01", "2026-12-01"]);
    assert_eq!(
        next(Cadence::Monthly, &first, "2026-12-02"),
        exactly("2027-01-01")
    );
    let moved = same_price(&["2026-06-01", "2026-07-01", "2026-08-03", "2026-09-01"]);
    assert_eq!(
        next(Cadence::Monthly, &moved, "2026-09-02"),
        exactly("2026-10-01")
    );
    assert_eq!(
        next(Cadence::Monthly, &moved, "2026-10-02"),
        about("2026-11-01")
    );
    let wandering = same_price(&["2026-08-20", "2026-09-17", "2026-10-19", "2026-11-18"]);
    assert_eq!(
        next(Cadence::Monthly, &wandering, "2026-11-19"),
        about("2026-12-18")
    );
    let twice = same_price(&["2025-03-04", "2026-03-04"]);
    assert_eq!(
        next(Cadence::Yearly, &twice, "2026-12-15"),
        about("2027-03-04")
    );
}

#[test]
fn a_payment_on_the_last_day_of_the_month_stays_on_it() {
    let paid = same_price(&["2025-12-31", "2026-01-31", "2026-02-28"]);
    for (today, due) in [
        ("2026-03-01", "2026-03-31"),
        ("2026-04-01", "2026-04-30"),
        ("2027-02-01", "2027-02-28"),
        ("2028-02-29", "2028-02-29"),
    ] {
        assert_eq!(next(Cadence::Monthly, &paid, today), exactly(due));
    }
    let moved_into_march = same_price(&["2026-01-30", "2026-03-02", "2026-03-30"]);
    assert_eq!(
        Cadence::Monthly.on_schedule(&moved_into_march),
        moved_into_march
    );
    assert_eq!(
        next(Cadence::Monthly, &moved_into_march[..2], "2026-03-03"),
        about("2026-04-02")
    );
}

#[test]
fn it_looks_stopped_after_two_misses_and_not_after_one() {
    let paid = same_price(&["2026-07-03", "2026-08-03", "2026-09-03"]);
    let today = date("2026-12-28");
    for (newest, stopped) in [
        ("2026-09-03", false),
        ("2026-10-31", false),
        ("2026-11-08", false),
        ("2026-11-09", true),
        ("2027-06-01", true),
    ] {
        let state = Cadence::Monthly.state(&paid, date(newest), today);
        let expected = if stopped {
            PaymentState::LooksStopped {
                missed: [date("2026-10-03"), date("2026-11-03")],
            }
        } else {
            PaymentState::Expected {
                next: Some(exactly("2027-01-03")),
            }
        };
        assert_eq!(state, expected, "{newest}");
    }
}

#[test]
fn paid_again_on_another_day_it_is_due_on_the_new_day() {
    let paid = same_price(&["2026-04-03", "2026-05-03", "2026-06-03", "2026-10-20"]);
    assert_eq!(Cadence::Monthly.on_schedule(&paid), paid);
    assert_eq!(
        next(Cadence::Monthly, &paid, "2026-10-21"),
        about("2026-11-20")
    );
}

#[test]
fn the_end_of_the_calendar_gives_no_next_date() {
    let paid = same_price(&["9999-10-20", "9999-11-20", "9999-12-20"]);
    assert_eq!(Cadence::found_in(&paid), Some(Cadence::Monthly));
    let state = Cadence::Monthly.state(&paid, Date::MAX, Date::MAX);
    assert_eq!(state, PaymentState::Expected { next: None });
    let paid = same_price(&["9999-12-27", "9999-12-31"]);
    assert_eq!(Cadence::Weekly.on_schedule(&paid), paid[..1]);
}

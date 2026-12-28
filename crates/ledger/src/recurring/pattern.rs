use stacktite_core::{Date, Month};

const LOOK_BACK: usize = 12;

const FEWEST_PAYMENTS: usize = 3;

const FEWEST_YEARLY_PAYMENTS_OF_ONE_AMOUNT: usize = 2;

const DATES_TO_LEARN_FROM: usize = 6;

const FEWEST_DATES_TO_BE_SURE: usize = 3;

const DAYS_A_WEEKEND_MOVES: i32 = 3;

const FOUR_WEEKS: i32 = 28;

const MOST_DAYS_FROM_WHOLE_MONTHS: i32 = 9;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Cadence {
    Weekly,
    Monthly,
    Quarterly,
    Yearly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NextDue {
    pub on: Date,
    pub exact: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaymentState {
    Expected { next: Option<NextDue> },
    LooksStopped { missed: [Date; 2] },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Paid {
    pub(super) on: Date,
    pub(super) minor: i128,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Changed {
    pub(super) on: Date,
    pub(super) before: i128,
}

impl Cadence {
    const ALL: [Cadence; 4] = [
        Cadence::Weekly,
        Cadence::Monthly,
        Cadence::Quarterly,
        Cadence::Yearly,
    ];

    pub fn times_a_year(self) -> u8 {
        match self {
            Cadence::Weekly => 52,
            Cadence::Monthly => 12,
            Cadence::Quarterly => 4,
            Cadence::Yearly => 1,
        }
    }

    pub(super) fn code(self) -> &'static str {
        match self {
            Cadence::Weekly => "weekly",
            Cadence::Monthly => "monthly",
            Cadence::Quarterly => "quarterly",
            Cadence::Yearly => "yearly",
        }
    }

    pub(super) fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|cadence| cadence.code() == code)
    }

    pub(super) fn found_in(paid: &[Paid]) -> Option<Self> {
        let recent = newest(paid, LOOK_BACK);
        Self::ALL
            .into_iter()
            .find(|cadence| cadence.is_steady(recent))
    }

    pub(super) fn on_schedule(self, paid: &[Paid]) -> Vec<Paid> {
        let mut kept: Vec<Paid> = Vec::new();
        for &payment in paid {
            let too_soon = kept.last().is_some_and(|last| {
                self.after(last.on)
                    .is_none_or(|due| payment.on.days_until(due) > self.leeway())
            });
            if !too_soon {
                kept.push(payment);
            }
        }
        kept
    }

    pub(super) fn state(self, paid: &[Paid], newest_day: Date, today: Date) -> PaymentState {
        let Some(schedule) = Schedule::learn(self, paid) else {
            return PaymentState::Expected { next: None };
        };
        let mut missed = schedule
            .due_dates()
            .take_while(|due| due.days_until(newest_day) > self.leeway());
        if let (Some(first), Some(second)) = (missed.next(), missed.next()) {
            return PaymentState::LooksStopped {
                missed: [first, second],
            };
        }
        let next = schedule
            .due_dates()
            .find(|&due| due >= today)
            .map(|on| NextDue {
                on,
                exact: schedule.is_exact_on(on),
            });
        PaymentState::Expected { next }
    }

    fn leeway(self) -> i32 {
        match self {
            Cadence::Weekly => 3,
            Cadence::Monthly => 5,
            Cadence::Quarterly => 7,
            Cadence::Yearly => 10,
        }
    }

    fn steady_leeway(self) -> i32 {
        match self {
            Cadence::Weekly => 2,
            _ => self.leeway(),
        }
    }

    fn months(self) -> Option<i32> {
        match self {
            Cadence::Weekly => None,
            Cadence::Monthly => Some(1),
            Cadence::Quarterly => Some(3),
            Cadence::Yearly => Some(12),
        }
    }

    fn after(self, day: Date) -> Option<Date> {
        match self.months() {
            None => day.plus_days(7),
            Some(months) => Some(Month::from(day).plus(months)?.day_or_last(day.day())),
        }
    }

    fn is_steady(self, paid: &[Paid]) -> bool {
        let gaps = paid.len().saturating_sub(1);
        let price_changes = pairs(paid)
            .filter(|(before, after)| before.minor != after.minor)
            .count();
        let enough = paid.len() >= FEWEST_PAYMENTS
            || (self == Cadence::Yearly
                && paid.len() >= FEWEST_YEARLY_PAYMENTS_OF_ONE_AMOUNT
                && price_changes == 0);
        let price_holds = self == Cadence::Yearly || price_changes <= (gaps / 4).max(1);
        if !enough || !price_holds {
            return false;
        }
        let fits: Vec<bool> = pairs(paid)
            .map(|(before, after)| {
                self.after(before.on)
                    .is_some_and(|due| due.days_until(after.on).abs() <= self.steady_leeway())
            })
            .collect();
        let fitting = fits.iter().filter(|&&fits| fits).count();
        if fitting * 4 < gaps * 3 || !fits.iter().rev().take(2).all(|&fits| fits) {
            return false;
        }
        let days: Vec<i32> = pairs(paid)
            .zip(&fits)
            .filter(|&(_, &fits)| fits)
            .map(|((before, after), _)| before.on.days_until(after.on))
            .collect();
        self != Cadence::Monthly || !is_four_weekly(&days)
    }
}

fn is_four_weekly(gaps: &[i32]) -> bool {
    const DAYS_IN_FOUR_YEARS: i32 = 1_461;
    const MONTHS_IN_FOUR_YEARS: i32 = 48;

    let total: i32 = gaps.iter().sum();
    let count = i32::try_from(gaps.len()).unwrap_or(i32::MAX);
    let short_by = count * DAYS_IN_FOUR_YEARS - total * MONTHS_IN_FOUR_YEARS;
    gaps.iter().all(|&days| days == FOUR_WEEKS)
        || short_by > MOST_DAYS_FROM_WHOLE_MONTHS * MONTHS_IN_FOUR_YEARS
}

pub(super) fn last_change(paid: &[Paid]) -> Option<Changed> {
    pairs(paid)
        .rev()
        .find(|(before, after)| before.minor != after.minor)
        .map(|(before, after)| Changed {
            on: after.on,
            before: before.minor,
        })
}

fn pairs(paid: &[Paid]) -> impl DoubleEndedIterator<Item = (Paid, Paid)> + '_ {
    paid.windows(2).map(|pair| (pair[0], pair[1]))
}

fn newest(paid: &[Paid], most: usize) -> &[Paid] {
    &paid[paid.len().saturating_sub(most)..]
}

struct Schedule {
    slots: Slots,
    last: Date,
    dates_hold: bool,
    weekends_move: bool,
}

#[derive(Clone, Copy)]
enum Slots {
    Weekday(Date),
    DayOfMonth { day: u8, months: i32 },
}

impl Schedule {
    fn learn(cadence: Cadence, paid: &[Paid]) -> Option<Self> {
        let dates: Vec<Date> = newest(paid, DATES_TO_LEARN_FROM)
            .iter()
            .map(|paid| paid.on)
            .collect();
        let last = *dates.last()?;
        let usual = Slots::usual(cadence, &dates, last);
        let moved_for_good = usual.nearest(last).days_until(last).abs() > cadence.leeway();
        let (slots, dates) = if moved_for_good {
            (Slots::usual(cadence, &[last], last), vec![last])
        } else {
            (usual, dates)
        };
        let moves: Vec<(Date, i32)> = dates
            .iter()
            .map(|&date| {
                let slot = slots.nearest(date);
                (slot, slot.days_until(date))
            })
            .collect();
        Some(Schedule {
            slots,
            last: slots.nearest(last),
            dates_hold: dates.len() >= FEWEST_DATES_TO_BE_SURE
                && moves.iter().all(|&(slot, days)| {
                    days == 0 || (slot.is_weekend() && days.abs() <= DAYS_A_WEEKEND_MOVES)
                }),
            weekends_move: moves.iter().any(|&(_, days)| days != 0),
        })
    }

    fn due_dates(&self) -> impl Iterator<Item = Date> + '_ {
        (1..).map_while(|times| self.slots.later(self.last, times))
    }

    fn is_exact_on(&self, due: Date) -> bool {
        self.dates_hold && !(self.weekends_move && due.is_weekend())
    }
}

impl Slots {
    fn usual(cadence: Cadence, dates: &[Date], last: Date) -> Self {
        let held_by = |slots: Slots| {
            dates
                .iter()
                .filter(|&&date| slots.nearest(date) == date)
                .count()
        };
        match cadence.months() {
            None => dates
                .iter()
                .map(|&date| Slots::Weekday(date))
                .max_by_key(|&slots| held_by(slots))
                .unwrap_or(Slots::Weekday(last)),
            Some(months) => (1..=31)
                .map(|day| (day, Slots::DayOfMonth { day, months }))
                .max_by_key(|&(day, slots)| (held_by(slots), day == last.day()))
                .map_or(
                    Slots::DayOfMonth {
                        day: last.day(),
                        months,
                    },
                    |(_, slots)| slots,
                ),
        }
    }

    fn nearest(self, date: Date) -> Date {
        match self {
            Slots::Weekday(sample) => {
                let past = sample.days_until(date).rem_euclid(7);
                let by = if past > 3 { 7 - past } else { -past };
                date.plus_days(by).unwrap_or(date)
            }
            Slots::DayOfMonth { day, .. } => (-1..=1)
                .filter_map(|months| Month::from(date).plus(months))
                .map(|month| month.day_or_last(day))
                .min_by_key(|slot| slot.days_until(date).abs())
                .unwrap_or(date),
        }
    }

    fn later(self, slot: Date, times: i32) -> Option<Date> {
        match self {
            Slots::Weekday(_) => slot.plus_days(times.checked_mul(7)?),
            Slots::DayOfMonth { day, months } => {
                let month = Month::from(slot).plus(times.checked_mul(months)?)?;
                Some(month.day_or_last(day))
            }
        }
    }
}

#[cfg(test)]
mod tests;

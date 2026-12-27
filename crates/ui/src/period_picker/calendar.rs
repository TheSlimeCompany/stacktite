use stacktite_core::Month;

use crate::period::months::{Months, Shortcut, Step};

const COLUMNS: u8 = 4;
const LAST_ROW_STARTS: u8 = 9;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Arrow {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Highlight {
    Month(Month),
    Shortcut(Shortcut),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Calendar {
    month: Month,
    shortcut: Option<Shortcut>,
}

impl Calendar {
    pub(super) fn open(months: Months) -> Self {
        Self::at(months.shown().last())
    }

    fn at(month: Month) -> Self {
        Calendar {
            month,
            shortcut: None,
        }
    }

    pub(super) fn year(self) -> u16 {
        self.month.year()
    }

    pub(super) fn months(self) -> impl Iterator<Item = Month> {
        (1..=12).filter_map(move |number| Month::new(self.year(), number).ok())
    }

    pub(super) fn highlight(self) -> Highlight {
        match self.shortcut {
            Some(shortcut) => Highlight::Shortcut(shortcut),
            None => Highlight::Month(self.month),
        }
    }

    pub(super) fn point_at(self, highlight: Highlight) -> Self {
        match highlight {
            Highlight::Month(month) => Self::at(month),
            Highlight::Shortcut(shortcut) => Calendar {
                shortcut: Some(shortcut),
                ..self
            },
        }
    }

    pub(super) fn turned(self, step: Step, months: Months) -> Option<Self> {
        let covered = months.covered();
        let year = match step {
            Step::Back => self.year().checked_sub(1)?,
            Step::Forward => self.year().checked_add(1)?,
        };
        if !(covered.first().year()..=covered.last().year()).contains(&year) {
            return None;
        }
        let month = Month::new(year, self.month.number()).ok()?;
        Some(Self::at(month.clamp(covered.first(), covered.last())))
    }

    pub(super) fn moved(self, arrow: Arrow, months: Months, today: Month) -> Self {
        match self.shortcut {
            Some(shortcut) => self.moved_from_shortcut(shortcut, arrow, months, today),
            None => self.moved_from_month(arrow, months, today),
        }
    }

    fn moved_from_month(self, arrow: Arrow, months: Months, today: Month) -> Self {
        let columns = i32::from(COLUMNS);
        let number = self.month.number();
        let by = match arrow {
            Arrow::Left => Some(-1),
            Arrow::Right => Some(1),
            Arrow::Up => (number > COLUMNS).then_some(-columns),
            Arrow::Down => (number < LAST_ROW_STARTS).then_some(columns),
        };
        let month = by
            .and_then(|by| self.month.plus(by))
            .filter(|month| months.covered().contains(*month));
        match month {
            Some(month) => Self::at(month),
            None if arrow == Arrow::Down => Calendar {
                shortcut: pickable(months, today).next(),
                ..self
            },
            None => self,
        }
    }

    fn moved_from_shortcut(
        self,
        shortcut: Shortcut,
        arrow: Arrow,
        months: Months,
        today: Month,
    ) -> Self {
        let place = |wanted: Shortcut| Shortcut::ALL.iter().position(|each| *each == wanted);
        let mut pickable = pickable(months, today);
        let shortcut = match arrow {
            Arrow::Left | Arrow::Right => Some(shortcut),
            Arrow::Up => pickable
                .take_while(|each| place(*each) < place(shortcut))
                .last(),
            Arrow::Down => pickable
                .find(|each| place(*each) > place(shortcut))
                .or(Some(shortcut)),
        };
        Calendar { shortcut, ..self }
    }
}

fn pickable(months: Months, today: Month) -> impl Iterator<Item = Shortcut> {
    Shortcut::ALL
        .into_iter()
        .filter(move |shortcut| shortcut.period(months.covered(), today).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::period::months::tests::{chosen, month, months};

    const COVERED: (&str, &str) = ("2024-03", "2026-10");

    fn at(iso: &str) -> Calendar {
        Calendar::at(month(iso))
    }

    fn after(from: Calendar, arrows: &[Arrow], today: &str) -> Highlight {
        let months = months(COVERED, None);
        arrows
            .iter()
            .fold(from, |calendar, arrow| {
                calendar.moved(*arrow, months, month(today))
            })
            .highlight()
    }

    #[test]
    fn it_opens_on_the_last_month_shown() {
        let months = months(COVERED, chosen("2025-11", "2026-02"));
        let calendar = Calendar::open(months);
        assert_eq!(calendar.year(), 2026);
        assert_eq!(calendar.highlight(), Highlight::Month(month("2026-02")));
        assert_eq!(calendar.months().count(), 12);
    }

    #[test]
    fn left_and_right_cross_into_the_next_year_and_stop_at_the_months_covered() {
        for (from, arrow, to) in [
            ("2025-12", Arrow::Right, "2026-01"),
            ("2026-01", Arrow::Left, "2025-12"),
            ("2026-10", Arrow::Right, "2026-10"),
            ("2024-03", Arrow::Left, "2024-03"),
        ] {
            assert_eq!(
                after(at(from), &[arrow], "2026-10"),
                Highlight::Month(month(to)),
                "{from} {arrow:?}"
            );
        }
    }

    #[test]
    fn up_and_down_move_a_row_and_never_land_on_a_month_without_transactions() {
        for (from, arrow, to) in [
            ("2025-02", Arrow::Down, "2025-06"),
            ("2025-06", Arrow::Up, "2025-02"),
            ("2025-02", Arrow::Up, "2025-02"),
            ("2024-05", Arrow::Up, "2024-05"),
        ] {
            assert_eq!(
                after(at(from), &[arrow], "2026-10"),
                Highlight::Month(month(to)),
                "{from} {arrow:?}"
            );
        }
        for from in ["2025-10", "2026-07", "2026-10"] {
            assert_eq!(
                after(at(from), &[Arrow::Down], "2026-10"),
                Highlight::Shortcut(Shortcut::ThisMonth),
                "{from}"
            );
        }
    }

    #[test]
    fn arrows_go_through_the_shortcuts_and_back_to_the_month_they_left() {
        use Arrow::{Down, Left, Right, Up};
        let from = at("2026-10");
        assert_eq!(
            after(from, &[Down, Down, Left, Right], "2026-10"),
            Highlight::Shortcut(Shortcut::LastThreeMonths)
        );
        assert_eq!(
            after(from, &[Down; 9], "2026-10"),
            Highlight::Shortcut(Shortcut::AllTime)
        );
        assert_eq!(
            after(from, &[Down, Down, Up, Up], "2026-10"),
            Highlight::Month(month("2026-10"))
        );
    }

    #[test]
    fn arrows_skip_this_month_when_the_transactions_do_not_reach_it() {
        use Arrow::{Down, Up};
        let from = at("2026-10");
        assert_eq!(
            after(from, &[Down], "2026-12"),
            Highlight::Shortcut(Shortcut::LastThreeMonths)
        );
        assert_eq!(
            after(from, &[Down, Up], "2026-12"),
            Highlight::Month(month("2026-10"))
        );
    }

    #[test]
    fn a_year_turns_only_to_one_with_a_month_to_pick() {
        let months = months(COVERED, None);
        let turned = |from: &str, step| {
            at(from)
                .turned(step, months)
                .map(|calendar| calendar.highlight())
        };
        for (from, step, to) in [
            ("2025-12", Step::Forward, Some("2026-10")),
            ("2025-01", Step::Back, Some("2024-03")),
            ("2025-06", Step::Back, Some("2024-06")),
            ("2026-10", Step::Forward, None),
            ("2024-03", Step::Back, None),
        ] {
            let to = to.map(|iso| Highlight::Month(month(iso)));
            assert_eq!(turned(from, step), to, "{from} {step:?}");
        }
    }
}

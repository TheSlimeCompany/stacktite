use std::collections::HashSet;
use std::hash::Hash;

pub(super) trait Keyed {
    type Id: Copy + Eq + Hash;

    fn id(&self) -> Self::Id;
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Selection<Id: Eq + Hash> {
    cursor: Option<Id>,
    selected: HashSet<Id>,
    stretched_from: Option<Id>,
}

impl<Id: Eq + Hash> Default for Selection<Id> {
    fn default() -> Self {
        Selection {
            cursor: None,
            selected: HashSet::new(),
            stretched_from: None,
        }
    }
}

impl<Id: Copy + Eq + Hash> Selection<Id> {
    pub(super) fn cursor(&self) -> Option<Id> {
        self.cursor
    }

    pub(super) fn len(&self) -> usize {
        self.selected.len()
    }

    pub(super) fn contains(&self, id: Id) -> bool {
        self.selected.contains(&id)
    }

    pub(super) fn index<R: Keyed<Id = Id>>(&self, rows: &[R]) -> Option<usize> {
        self.cursor.and_then(|cursor| index_of(rows, cursor))
    }

    pub(super) fn move_to(&mut self, id: Id) {
        self.cursor = Some(id);
        self.stretched_from = None;
    }

    pub(super) fn step<R: Keyed<Id = Id>>(
        &mut self,
        rows: &[R],
        down: bool,
        first_shown: usize,
    ) -> Option<usize> {
        let next = self.beside(rows, down, first_shown)?;
        self.move_to(rows[next].id());
        Some(next)
    }

    pub(super) fn toggle(&mut self, id: Id) {
        self.move_to(id);
        if !self.selected.remove(&id) {
            self.selected.insert(id);
        }
    }

    pub(super) fn stretch<R: Keyed<Id = Id>>(
        &mut self,
        rows: &[R],
        down: bool,
        first_shown: usize,
    ) -> Option<usize> {
        let next = self.beside(rows, down, first_shown)?;
        self.stretch_to(rows, next);
        Some(next)
    }

    pub(super) fn stretch_to<R: Keyed<Id = Id>>(&mut self, rows: &[R], to: usize) {
        let was = self.index(rows).unwrap_or(to);
        let from = self
            .stretched_from
            .and_then(|from| index_of(rows, from))
            .inspect(|&from| {
                for row in &rows[from.min(was)..=from.max(was)] {
                    self.selected.remove(&row.id());
                }
            })
            .unwrap_or(was);
        self.selected
            .extend(rows[from.min(to)..=from.max(to)].iter().map(Keyed::id));
        self.stretched_from = Some(rows[from].id());
        self.cursor = Some(rows[to].id());
    }

    pub(super) fn deselect_all(&mut self) -> bool {
        self.stretched_from = None;
        let any = !self.selected.is_empty();
        self.selected.clear();
        any
    }

    pub(super) fn deselect(&mut self, ids: &[Id]) {
        self.stretched_from = None;
        for id in ids {
            self.selected.remove(id);
        }
    }

    pub(super) fn row_to_edit<R: Keyed<Id = Id>>(&self, rows: &[R]) -> Option<usize> {
        let cursor = self.index(rows);
        if self.selected.is_empty() || self.cursor.is_some_and(|cursor| self.contains(cursor)) {
            return cursor;
        }
        let cursor = cursor.unwrap_or(0);
        rows.iter()
            .enumerate()
            .filter(|(_, row)| self.contains(row.id()))
            .map(|(index, _)| index)
            .min_by_key(|index| index.abs_diff(cursor))
    }

    pub(super) fn with(&self, id: Id) -> Vec<Id> {
        if self.contains(id) {
            self.selected.iter().copied().collect()
        } else {
            vec![id]
        }
    }

    pub(super) fn reloaded<R: Keyed<Id = Id>>(&mut self, before: &[R], after: &[R]) {
        if self.cursor.is_none() && self.selected.is_empty() {
            return;
        }
        let was = self.index(before);
        let listed: HashSet<Id> = after.iter().map(Keyed::id).collect();
        self.selected.retain(|id| listed.contains(id));
        self.stretched_from = self.stretched_from.filter(|id| listed.contains(id));
        if self.cursor.is_some_and(|cursor| !listed.contains(&cursor)) {
            self.cursor = was
                .and_then(|was| after.get(was.min(after.len().checked_sub(1)?)))
                .map(Keyed::id);
        }
    }

    fn beside<R: Keyed<Id = Id>>(
        &self,
        rows: &[R],
        down: bool,
        first_shown: usize,
    ) -> Option<usize> {
        let last = rows.len().checked_sub(1)?;
        Some(match (self.index(rows), down) {
            (None, _) => first_shown.min(last),
            (Some(index), true) => (index + 1).min(last),
            (Some(index), false) => index.saturating_sub(1),
        })
    }
}

pub(super) fn index_of<R: Keyed>(rows: &[R], id: R::Id) -> Option<usize> {
    rows.iter().position(|row| row.id() == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Keyed for u32 {
        type Id = u32;

        fn id(&self) -> u32 {
            *self
        }
    }

    const ROWS: [u32; 6] = [90, 80, 70, 60, 50, 40];

    fn at(cursor: u32) -> Selection<u32> {
        let mut selection = Selection::default();
        selection.move_to(cursor);
        selection
    }

    fn selected(selection: &Selection<u32>) -> Vec<u32> {
        ROWS.into_iter()
            .filter(|&row| selection.contains(row))
            .collect()
    }

    #[test]
    fn the_first_step_lands_on_the_first_row_in_view() {
        for down in [true, false] {
            let mut selection = Selection::default();
            assert_eq!(selection.step(&ROWS, down, 3), Some(3));
            assert_eq!(selection.cursor(), Some(60));
        }
        let mut selection = Selection::default();
        assert_eq!(selection.step(&ROWS[..2], true, 9), Some(1));
        assert_eq!(selection.step::<u32>(&[], true, 0), None);
    }

    #[test]
    fn steps_move_one_row_and_stop_at_the_ends() {
        let mut selection = at(50);
        assert_eq!(selection.step(&ROWS, true, 0), Some(5));
        assert_eq!(selection.step(&ROWS, true, 0), Some(5));
        assert_eq!(selection.step(&ROWS, false, 0), Some(4));
        let mut selection = at(90);
        assert_eq!(selection.step(&ROWS, false, 0), Some(0));
    }

    #[test]
    fn rows_are_selected_one_at_a_time_and_moving_keeps_them() {
        let mut selection = Selection::default();
        selection.toggle(80);
        selection.step(&ROWS, true, 0);
        selection.step(&ROWS, true, 0);
        selection.toggle(60);
        assert_eq!(selected(&selection), [80, 60]);
        selection.toggle(80);
        assert_eq!(selected(&selection), [60]);
        assert_eq!(selection.cursor(), Some(80));
    }

    #[test]
    fn stretching_selects_from_where_it_began_and_gives_rows_back_on_the_way_home() {
        let mut selection = at(70);
        selection.stretch(&ROWS, true, 0);
        selection.stretch(&ROWS, true, 0);
        assert_eq!(selected(&selection), [70, 60, 50]);
        selection.stretch(&ROWS, false, 0);
        assert_eq!(selected(&selection), [70, 60]);
        for _ in 0..3 {
            selection.stretch(&ROWS, false, 0);
        }
        assert_eq!(selected(&selection), [90, 80, 70]);
        assert_eq!(selection.cursor(), Some(90));
    }

    #[test]
    fn stretching_after_a_plain_move_begins_again_and_keeps_what_was_selected() {
        let mut selection = Selection::default();
        selection.toggle(90);
        selection.move_to(60);
        selection.stretch_to(&ROWS, 4);
        assert_eq!(selected(&selection), [90, 60, 50]);
        selection.move_to(40);
        selection.stretch_to(&ROWS, 5);
        assert_eq!(selected(&selection), [90, 60, 50, 40]);
    }

    #[test]
    fn stretching_with_no_row_focused_selects_the_one_reached() {
        let mut selection = Selection::default();
        selection.stretch_to(&ROWS, 2);
        assert_eq!(selected(&selection), [70]);
        assert_eq!(selection.cursor(), Some(70));
    }

    #[test]
    fn editing_uses_the_focused_row_or_else_the_nearest_selected_one() {
        assert_eq!(Selection::default().row_to_edit(&ROWS), None);
        let mut selection = at(70);
        assert_eq!(selection.row_to_edit(&ROWS), Some(2));
        selection.toggle(90);
        selection.toggle(50);
        selection.move_to(60);
        assert_eq!(selection.row_to_edit(&ROWS), Some(4));
        selection.move_to(90);
        assert_eq!(selection.row_to_edit(&ROWS), Some(0));
    }

    #[test]
    fn a_selected_row_brings_the_others_and_any_other_row_stands_alone() {
        let mut selection = Selection::default();
        selection.toggle(90);
        selection.toggle(50);
        let mut together = selection.with(50);
        together.sort_unstable();
        assert_eq!(together, [50, 90]);
        assert_eq!(selection.with(70), [70]);
    }

    #[test]
    fn a_reload_keeps_the_focus_and_the_selection_on_their_rows() {
        let mut selection = Selection::default();
        selection.toggle(80);
        selection.toggle(50);
        let after = [95, 90, 80, 70, 65, 60, 50];
        selection.reloaded(&ROWS, &after);
        assert_eq!(selection.index(&after), Some(6));
        assert_eq!(selected(&selection), [80, 50]);
    }

    #[test]
    fn a_row_that_is_gone_leaves_the_selection_and_hands_the_focus_to_the_next() {
        let mut selection = Selection::default();
        selection.toggle(80);
        selection.toggle(70);
        selection.reloaded(&ROWS, &[90, 80, 60, 50, 40]);
        assert_eq!(selected(&selection), [80]);
        assert_eq!(selection.cursor(), Some(60));

        let mut selection = at(40);
        selection.reloaded(&ROWS, &[90, 80]);
        assert_eq!(selection.cursor(), Some(80));
        selection.reloaded(&[90, 80], &[]);
        assert_eq!(selection.cursor(), None);
    }

    #[test]
    fn deselecting_leaves_the_focus_where_it_is() {
        let mut selection = Selection::default();
        selection.toggle(80);
        selection.toggle(70);
        selection.deselect(&[80]);
        assert_eq!(selected(&selection), [70]);
        assert!(selection.deselect_all());
        assert!(!selection.deselect_all());
        assert_eq!((selection.len(), selection.cursor()), (0, Some(70)));
    }
}

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

pub(super) trait Entry {
    type Key: Copy + Eq + Hash;
    type Place: Ord;

    fn key(&self) -> Self::Key;
    fn place(&self) -> Self::Place;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Write {
    Waiting,
    MadeDuring(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Leaving<Key> {
    write: Write,
    instead: Vec<Key>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held<Key> {
    Listed(Key),
    Gone(Key),
}

impl<Key: Copy> Held<Key> {
    fn key(self) -> Key {
        match self {
            Held::Listed(key) | Held::Gone(key) => key,
        }
    }
}

#[derive(Debug)]
pub(super) struct List<T: Entry> {
    rows: Vec<T>,
    cursor: Option<T::Key>,
    held: Option<Held<T::Key>>,
    leaving: HashMap<T::Key, Leaving<T::Key>>,
}

impl<T: Entry> Default for List<T> {
    fn default() -> Self {
        List {
            rows: Vec::new(),
            cursor: None,
            held: None,
            leaving: HashMap::new(),
        }
    }
}

impl<T: Entry> List<T> {
    pub(super) fn rows(&self) -> &[T] {
        &self.rows
    }

    pub(super) fn waiting(&self) -> usize {
        self.rows.len() - usize::from(matches!(self.held, Some(Held::Gone(_))))
    }

    pub(super) fn index_of(&self, key: T::Key) -> Option<usize> {
        self.rows.iter().position(|row| row.key() == key)
    }

    pub(super) fn get(&self, key: T::Key) -> Option<&T> {
        self.rows.get(self.index_of(key)?)
    }

    pub(super) fn cursor(&self) -> Option<T::Key> {
        self.cursor
    }

    pub(super) fn cursor_index(&self) -> Option<usize> {
        self.index_of(self.cursor?)
    }

    pub(super) fn at_cursor(&self) -> Option<&T> {
        self.get(self.cursor?)
    }

    pub(super) fn move_to(&mut self, key: T::Key) {
        self.cursor = Some(key);
    }

    pub(super) fn step(&mut self, down: bool) -> Option<usize> {
        let last = self.rows.len().checked_sub(1)?;
        let next = match (self.cursor_index(), down) {
            (None, _) => 0,
            (Some(index), true) => (index + 1).min(last),
            (Some(index), false) => index.saturating_sub(1),
        };
        self.cursor = Some(self.rows[next].key());
        Some(next)
    }

    pub(super) fn next_after(&self, key: T::Key, wanted: impl Fn(&T) -> bool) -> Option<T::Key> {
        let from = self.index_of(key)? + 1;
        self.rows[from..]
            .iter()
            .find(|row| wanted(row))
            .map(Entry::key)
    }

    pub(super) fn hold(&mut self, key: T::Key) {
        if self.held.is_none_or(|held| held.key() != key) {
            self.let_go();
            self.held = Some(Held::Listed(key));
        }
        self.cursor = Some(key);
    }

    pub(super) fn let_go(&mut self) {
        if let Some(Held::Gone(key)) = self.held.take() {
            self.take(key);
        }
    }

    pub(super) fn finish(&mut self, key: T::Key, instead: Vec<T>) -> Option<T::Key> {
        if self.held.is_some_and(|held| held.key() == key) {
            self.held = None;
        }
        let below = self.take(key);
        let leaving = Leaving {
            write: Write::Waiting,
            instead: instead.iter().map(Entry::key).collect(),
        };
        self.leaving.insert(key, leaving);
        let Some(first) = instead.first().map(Entry::key) else {
            return below;
        };
        for row in instead {
            self.insert(row);
        }
        self.cursor = Some(first);
        Some(first)
    }

    pub(super) fn written(&mut self, made: impl Fn(T::Key) -> bool, load: u64) {
        for (key, leaving) in &mut self.leaving {
            if made(*key) {
                leaving.write = Write::MadeDuring(load);
            }
        }
    }

    pub(super) fn come_back(&mut self, back: impl Fn(T::Key) -> bool) {
        self.leaving.retain(|key, _| !back(*key));
    }

    pub(super) fn reload(&mut self, rows: Vec<T>, load: u64) {
        self.leaving.retain(
            |_, leaving| !matches!(leaving.write, Write::MadeDuring(during) if during < load),
        );
        let before: Vec<T::Key> = self.rows.iter().map(Entry::key).collect();
        let was = self.cursor_index();
        let old = std::mem::replace(&mut self.rows, rows);
        self.rows
            .retain(|row| !self.leaving.contains_key(&row.key()));
        let not_read_yet: HashSet<T::Key> = self
            .leaving
            .values()
            .flat_map(|leaving| &leaving.instead)
            .filter(|key| !self.leaving.contains_key(key))
            .copied()
            .collect();
        let listed: HashSet<T::Key> = self.rows.iter().map(Entry::key).collect();
        let held = self.held.map(Held::key);
        let mut held_is_gone = false;
        for row in old {
            let key = row.key();
            let expected = not_read_yet.contains(&key);
            if (expected || held == Some(key)) && !listed.contains(&key) {
                held_is_gone |= !expected;
                self.insert(row);
            }
        }
        self.held = held.map(|key| {
            if held_is_gone {
                Held::Gone(key)
            } else {
                Held::Listed(key)
            }
        });
        if self.cursor_index().is_none() {
            let listed: HashSet<T::Key> = self.rows.iter().map(Entry::key).collect();
            let survivor = was.and_then(|was| {
                let (above, below) = before.split_at(was);
                below
                    .iter()
                    .chain(above.iter().rev())
                    .find(|key| listed.contains(key))
                    .copied()
            });
            self.cursor = survivor.or_else(|| self.rows.first().map(Entry::key));
        }
    }

    fn insert(&mut self, row: T) {
        let at = self
            .rows
            .partition_point(|other| other.place() < row.place());
        self.rows.insert(at, row);
    }

    fn take(&mut self, key: T::Key) -> Option<T::Key> {
        let index = self.index_of(key)?;
        self.rows.remove(index);
        let below = self.rows.get(index).map(Entry::key);
        if self.cursor == Some(key) {
            self.cursor = below.or_else(|| self.rows.last().map(Entry::key));
        }
        below
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Entry for u32 {
        type Key = u32;
        type Place = u32;

        fn key(&self) -> u32 {
            *self
        }

        fn place(&self) -> u32 {
            *self
        }
    }

    fn list(rows: &[u32]) -> List<u32> {
        let mut list = List::default();
        list.reload(rows.to_vec(), 1);
        list
    }

    #[test]
    fn a_fresh_list_starts_on_its_first_row_and_steps_stop_at_the_ends() {
        let mut list = list(&[10, 20, 30]);
        assert_eq!(list.cursor(), Some(10));
        assert_eq!(list.step(false), Some(0));
        assert_eq!(list.step(true), Some(1));
        assert_eq!(list.step(true), Some(2));
        assert_eq!(list.step(true), Some(2));
        assert_eq!(list.cursor(), Some(30));
        assert_eq!(List::<u32>::default().step(true), None);
    }

    #[test]
    fn a_finished_row_leaves_at_once_and_hands_on_to_the_one_below() {
        let mut list = list(&[10, 20, 30]);
        list.move_to(20);
        assert_eq!(list.finish(20, Vec::new()), Some(30));
        assert_eq!(list.rows(), [10, 30]);
        assert_eq!(list.cursor(), Some(30));
        assert_eq!(list.finish(30, Vec::new()), None);
        assert_eq!(list.cursor(), Some(10));
        assert_eq!(list.finish(10, Vec::new()), None);
        assert_eq!((list.waiting(), list.cursor()), (0, None));
    }

    #[test]
    fn a_read_from_before_the_write_does_not_bring_a_finished_row_back() {
        let mut list = list(&[10, 20, 30]);
        list.finish(10, Vec::new());
        list.reload(vec![10, 20, 30], 2);
        assert_eq!(list.rows(), [20, 30]);
        list.written(|key| key == 10, 3);
        list.reload(vec![10, 20, 30], 3);
        assert_eq!(list.rows(), [20, 30]);
        list.reload(vec![20, 30], 4);
        assert_eq!(list.rows(), [20, 30]);
        list.reload(vec![10, 20, 30], 5);
        assert_eq!(list.rows(), [10, 20, 30]);
        assert_eq!(list.cursor(), Some(20));
    }

    #[test]
    fn a_row_whose_write_failed_or_was_undone_comes_back_to_its_place() {
        let mut list = list(&[10, 20, 30]);
        list.finish(20, Vec::new());
        list.come_back(|key| key == 20);
        list.reload(vec![10, 20, 30], 2);
        assert_eq!(list.rows(), [10, 20, 30]);
    }

    #[test]
    fn a_row_gone_from_elsewhere_leaves_the_cursor_where_it_was() {
        let mut list = list(&[10, 20, 30, 40]);
        list.move_to(30);
        list.reload(vec![5, 20, 30, 40], 2);
        assert_eq!(list.cursor(), Some(30));
        list.reload(vec![5, 40], 3);
        assert_eq!(list.cursor(), Some(40));
        list.reload(vec![5], 4);
        assert_eq!(list.cursor(), Some(5));
        list.reload(Vec::new(), 5);
        assert_eq!(list.cursor(), None);
        list.reload(vec![7, 8], 6);
        assert_eq!(list.cursor(), Some(7));
    }

    #[test]
    fn a_row_being_edited_stays_until_it_is_let_go() {
        let mut list = list(&[10, 20, 30]);
        list.hold(20);
        list.reload(vec![5, 10, 30], 2);
        assert_eq!(list.rows(), [5, 10, 20, 30]);
        assert_eq!((list.cursor(), list.waiting()), (Some(20), 3));
        list.let_go();
        assert_eq!(list.rows(), [5, 10, 30]);
        assert_eq!((list.cursor(), list.waiting()), (Some(30), 3));

        list.hold(10);
        list.reload(vec![5, 30], 3);
        list.reload(vec![5, 10, 30], 4);
        list.let_go();
        assert_eq!(list.rows(), [5, 10, 30]);

        list.hold(10);
        list.reload(vec![5, 30], 5);
        assert_eq!(list.finish(10, Vec::new()), Some(30));
        assert_eq!((list.rows().len(), list.waiting()), (2, 2));
    }

    #[test]
    fn a_row_can_be_replaced_by_others_in_their_own_places() {
        let mut list = list(&[10, 20, 30]);
        list.move_to(20);
        assert_eq!(list.finish(20, vec![21, 5]), Some(21));
        assert_eq!(list.rows(), [5, 10, 21, 30]);
        assert_eq!(list.cursor(), Some(21));
    }

    #[test]
    fn rows_that_replaced_another_stay_through_a_read_from_before_the_write() {
        let mut list = list(&[10, 20, 30]);
        list.move_to(20);
        list.finish(20, vec![21, 22]);
        list.reload(vec![10, 20, 30], 2);
        assert_eq!(list.rows(), [10, 21, 22, 30]);
        assert_eq!((list.cursor(), list.waiting()), (Some(21), 4));

        list.hold(21);
        list.written(|key| key == 20, 2);
        list.reload(vec![10, 20, 30], 2);
        assert_eq!((list.rows().len(), list.waiting()), (4, 4));
        list.finish(21, Vec::new());
        list.reload(vec![10, 20, 30], 2);
        assert_eq!(list.rows(), [10, 22, 30]);
        list.reload(vec![10, 21, 22, 30], 3);
        assert_eq!(list.rows(), [10, 22, 30]);
        list.written(|key| key == 21, 3);
        list.reload(vec![10, 30], 4);
        assert_eq!(list.rows(), [10, 30]);
    }

    #[test]
    fn holding_a_held_row_again_keeps_it_even_when_it_is_gone() {
        let mut list = list(&[10, 20, 30]);
        list.hold(20);
        list.reload(vec![10, 30], 2);
        list.hold(20);
        assert_eq!(list.rows(), [10, 20, 30]);
        list.hold(30);
        assert_eq!(list.rows(), [10, 30]);
        assert_eq!(list.cursor(), Some(30));
    }

    #[test]
    fn the_next_wanted_row_is_only_looked_for_below() {
        let list = list(&[10, 21, 30, 41]);
        let odd = |row: &u32| row % 2 == 1;
        assert_eq!(list.next_after(10, odd), Some(21));
        assert_eq!(list.next_after(21, odd), Some(41));
        assert_eq!(list.next_after(41, odd), None);
    }
}

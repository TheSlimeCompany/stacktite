use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet, VecDeque};

use stacktite_core::{Fingerprint, Statement};

use super::LineMatch;
use crate::{Error, Result, TransactionId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Content<'a> {
    Numbered(&'a str),
    Unnumbered(&'a str),
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Line<'a> {
    pub(super) bank_id: Option<&'a str>,
    pub(super) content: Content<'a>,
    occurrence: u64,
}

impl Line<'_> {
    pub(super) fn all(statement: &Statement) -> Vec<Line<'_>> {
        statement
            .entries()
            .map(|(line, print)| {
                let (content, occurrence) = match split_occurrence(print) {
                    Some((stem, occurrence)) => (Content::Numbered(stem), occurrence),
                    None => (Content::Unnumbered(print.as_str()), 0),
                };
                Line {
                    bank_id: line.bank_transaction_id.as_deref(),
                    content,
                    occurrence,
                }
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Stored {
    pub(super) id: TransactionId,
    pub(super) occurrence: u64,
    pub(super) has_bank_id: bool,
}

#[derive(Debug, Default)]
pub(super) struct Candidates<'a> {
    by_bank_id: HashMap<&'a str, TransactionId>,
    by_content: HashMap<Content<'a>, Vec<Stored>>,
}

impl<'a> Candidates<'a> {
    pub(super) fn load(
        lines: &[Line<'a>],
        mut with_bank_id: impl FnMut(&str) -> Result<Option<TransactionId>>,
        mut with_content: impl FnMut(Content<'a>) -> Result<Vec<Stored>>,
    ) -> Result<Self> {
        let mut candidates = Candidates::default();
        for line in lines {
            if let Some(bank_id) = line.bank_id
                && let Some(id) = with_bank_id(bank_id)?
            {
                candidates.by_bank_id.insert(bank_id, id);
            } else if let Entry::Vacant(entry) = candidates.by_content.entry(line.content) {
                let mut stored = with_content(line.content)?;
                stored.sort_unstable_by_key(|stored| (stored.occurrence, stored.id));
                entry.insert(stored);
            }
        }
        Ok(candidates)
    }

    fn with_content(&self, content: Content<'a>) -> &[Stored] {
        self.by_content.get(&content).map_or(&[], Vec::as_slice)
    }

    fn holds(&self, line: &Line<'a>) -> bool {
        self.with_content(line.content)
            .binary_search_by_key(&line.occurrence, |stored| stored.occurrence)
            .is_ok()
    }
}

#[derive(Debug, Default)]
struct Unclaimed {
    without_bank_id: VecDeque<Stored>,
    with_bank_id: VecDeque<Stored>,
}

impl Unclaimed {
    fn take_without_bank_id(&mut self) -> Option<TransactionId> {
        self.without_bank_id.pop_front().map(|stored| stored.id)
    }

    fn take_lowest(&mut self) -> Option<Stored> {
        let from = match (self.without_bank_id.front(), self.with_bank_id.front()) {
            (Some(without), Some(with)) if with.occurrence < without.occurrence => {
                &mut self.with_bank_id
            }
            (Some(_), _) => &mut self.without_bank_id,
            (None, _) => &mut self.with_bank_id,
        };
        from.pop_front()
    }
}

#[derive(Debug)]
pub(super) struct Matches<'a> {
    pub(super) lines: Vec<LineMatch>,
    pub(super) bank_ids_to_save: Vec<(TransactionId, &'a str)>,
}

pub(super) fn match_lines<'a>(lines: &[Line<'a>], candidates: &Candidates<'a>) -> Matches<'a> {
    let mut found: Vec<Option<LineMatch>> = lines
        .iter()
        .map(|line| {
            let id = candidates.by_bank_id.get(line.bank_id?)?;
            Some(LineMatch::AlreadyImported(*id))
        })
        .collect();

    let claimed: HashSet<TransactionId> = candidates.by_bank_id.values().copied().collect();
    let mut unclaimed: HashMap<Content<'a>, Unclaimed> = HashMap::new();
    for (&content, stored) in &candidates.by_content {
        let (with_bank_id, without_bank_id) = stored
            .iter()
            .filter(|stored| !claimed.contains(&stored.id))
            .partition(|stored| stored.has_bank_id);
        unclaimed.insert(
            content,
            Unclaimed {
                without_bank_id,
                with_bank_id,
            },
        );
    }

    let repeats = repeated_lines(lines);
    let mut bank_ids_to_save = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if found[index].is_none()
            && repeats[index].is_none()
            && let Some(bank_id) = line.bank_id
            && let Some(id) = unclaimed
                .get_mut(&line.content)
                .and_then(Unclaimed::take_without_bank_id)
        {
            bank_ids_to_save.push((id, bank_id));
            found[index] = Some(LineMatch::AlreadyImported(id));
        }
    }

    for (line, found) in lines.iter().zip(&mut found) {
        if found.is_none()
            && line.bank_id.is_none()
            && let Some(stored) = unclaimed
                .get_mut(&line.content)
                .and_then(Unclaimed::take_lowest)
        {
            *found = Some(LineMatch::AlreadyImported(stored.id));
        }
    }

    for (line, repeat) in lines.iter().zip(&repeats) {
        if let Some(first) = *repeat
            && found[first].is_none()
            && let Some(bank_id) = line.bank_id
            && let Some(id) = unclaimed
                .get_mut(&line.content)
                .and_then(Unclaimed::take_without_bank_id)
        {
            bank_ids_to_save.push((id, bank_id));
            found[first] = Some(LineMatch::AlreadyImported(id));
        }
    }

    for (index, line) in lines.iter().enumerate() {
        if found[index].is_none()
            && repeats[index].is_none()
            && line.bank_id.is_some()
            && let Some(stored) = unclaimed
                .get_mut(&line.content)
                .and_then(|unclaimed| unclaimed.with_bank_id.pop_front())
        {
            found[index] = Some(LineMatch::PossibleDuplicate(stored.id));
        }
    }

    Matches {
        lines: repeats
            .iter()
            .enumerate()
            .map(|(index, repeat)| {
                let found = found[repeat.unwrap_or(index)].unwrap_or(LineMatch::New);
                match (repeat, found) {
                    (None, _) | (_, LineMatch::AlreadyImported(_)) => found,
                    (Some(first), _) => LineMatch::RepeatsLine(*first),
                }
            })
            .collect(),
        bank_ids_to_save,
    }
}

fn repeated_lines(lines: &[Line<'_>]) -> Vec<Option<usize>> {
    let mut first_with: HashMap<&str, usize> = HashMap::new();
    lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            let first = *first_with.entry(line.bank_id?).or_insert(index);
            (first != index).then_some(first)
        })
        .collect()
}

pub(super) fn renumber<'a>(
    lines: &[Line<'a>],
    kept: &[bool],
    candidates: &Candidates<'a>,
) -> Result<HashMap<usize, Fingerprint>> {
    let (to_renumber, unchanged): (Vec<usize>, Vec<usize>) = (0..lines.len())
        .filter(|&index| kept[index])
        .partition(|&index| candidates.holds(&lines[index]));

    let mut taken: HashMap<Content<'a>, HashSet<u64>> = HashMap::new();
    for &index in &to_renumber {
        let content = lines[index].content;
        taken.entry(content).or_insert_with(|| {
            candidates
                .with_content(content)
                .iter()
                .map(|stored| stored.occurrence)
                .collect()
        });
    }
    if !taken.is_empty() {
        for index in unchanged {
            if let Some(taken) = taken.get_mut(&lines[index].content) {
                taken.insert(lines[index].occurrence);
            }
        }
    }

    let mut next: HashMap<Content<'a>, u64> = HashMap::new();
    let mut renumbered = HashMap::with_capacity(to_renumber.len());
    for index in to_renumber {
        let content = lines[index].content;
        let stem = match content {
            Content::Numbered(stem) => stem,
            Content::Unnumbered(text) => {
                return Err(Error::MalformedFingerprint {
                    fingerprint: text.to_owned(),
                });
            }
        };
        let next = next.entry(content).or_insert(0);
        while taken[&content].contains(next) {
            *next += 1;
        }
        renumbered.insert(index, Fingerprint::from_text(format!("{stem}|{next}")));
        *next += 1;
    }
    Ok(renumbered)
}

fn split_occurrence(print: &Fingerprint) -> Option<(&str, u64)> {
    let (stem, occurrence) = print.as_str().rsplit_once('|')?;
    Some((stem, parse_occurrence(occurrence)?))
}

pub(super) fn parse_occurrence(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_a_fingerprint_at_its_last_separator() {
        let split = |text: &str| {
            split_occurrence(&Fingerprint::from_text(text.to_owned()))
                .map(|(stem, n)| (stem.to_owned(), n))
        };
        assert_eq!(
            split("2026-12-12|-4.50|costa coffee|12"),
            Some(("2026-12-12|-4.50|costa coffee".to_owned(), 12))
        );
        assert_eq!(
            split("2026-12-12|-4.50|a\\|b\\\\|0"),
            Some(("2026-12-12|-4.50|a\\|b\\\\".to_owned(), 0))
        );
        for bad in [
            "",
            "costa",
            "x|",
            "x|1a",
            "x|-1",
            "x| 1",
            "x|99999999999999999999999",
        ] {
            assert_eq!(split(bad), None, "{bad:?}");
        }
    }
}

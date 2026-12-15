//! The text, selection and composition state of a single-line text input,
//! with every edit it supports, and nothing to do with drawing it.
//!
//! Offsets here are UTF-8 byte offsets into the text, and always fall on
//! `char` boundaries. The platform's input method speaks UTF-16, so
//! [`EditState`] converts at that boundary and nowhere else. Cursor movement
//! and deletion step over whole grapheme clusters, so an accented letter, a
//! flag or a family emoji moves and deletes as one.
//!
//! This module must not depend on GPUI's windowing or drawing, so that every
//! edit can be tested without opening a window.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

/// The contents of a single-line input: its text, its selection and any text
/// the input method is still composing.
///
/// The text never holds a control character: anything that arrives with one,
/// such as a pasted line break or tab, has it replaced by a space, so the
/// input stays on one line.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct EditState {
    text: String,
    /// The selected range, `start <= end`. An empty range is the caret.
    selection: Range<usize>,
    /// True when the caret is at the start of the selection, as after
    /// selecting leftwards.
    reversed: bool,
    /// Text the input method is composing, if any, which it may still replace.
    marked: Option<Range<usize>>,
}

impl EditState {
    /// A state holding `text`, with the caret at its end.
    pub fn new(text: &str) -> Self {
        let text = single_line(text);
        let end = text.len();
        EditState {
            text,
            selection: end..end,
            reversed: false,
            marked: None,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn selection(&self) -> Range<usize> {
        self.selection.clone()
    }

    pub fn is_reversed(&self) -> bool {
        self.reversed
    }

    pub fn marked(&self) -> Option<Range<usize>> {
        self.marked.clone()
    }

    /// The selected text, empty when nothing is selected.
    pub fn selected_text(&self) -> &str {
        &self.text[self.selection.clone()]
    }

    /// Where the caret is: the moving end of the selection.
    pub fn cursor(&self) -> usize {
        if self.reversed {
            self.selection.start
        } else {
            self.selection.end
        }
    }

    /// Puts the caret at `offset` and selects nothing.
    pub fn move_to(&mut self, offset: usize) {
        let offset = self.clamp(offset);
        self.selection = offset..offset;
        self.reversed = false;
    }

    /// Moves the caret to `offset`, keeping the other end of the selection where it is.
    pub fn select_to(&mut self, offset: usize) {
        let offset = self.clamp(offset);
        if self.reversed {
            self.selection.start = offset;
        } else {
            self.selection.end = offset;
        }
        if self.selection.end < self.selection.start {
            self.reversed = !self.reversed;
            self.selection = self.selection.end..self.selection.start;
        }
    }

    /// Selects `range`, with the caret at its end.
    pub fn select_range(&mut self, range: Range<usize>) {
        let start = self.clamp(range.start.min(range.end));
        let end = self.clamp(range.start.max(range.end));
        self.selection = start..end;
        self.reversed = false;
    }

    pub fn select_all(&mut self) {
        self.select_range(0..self.text.len());
    }

    /// Left arrow: collapses a selection to its start, or moves back one grapheme.
    pub fn move_left(&mut self) {
        if self.selection.is_empty() {
            self.move_to(self.previous_grapheme(self.cursor()));
        } else {
            self.move_to(self.selection.start);
        }
    }

    /// Right arrow: collapses a selection to its end, or moves on one grapheme.
    pub fn move_right(&mut self) {
        if self.selection.is_empty() {
            self.move_to(self.next_grapheme(self.cursor()));
        } else {
            self.move_to(self.selection.end);
        }
    }

    /// Replaces `range`, or the composing text, or else the selection, with
    /// `new_text`, and puts the caret after it. Ends any composition.
    pub fn replace(&mut self, range: Option<Range<usize>>, new_text: &str) {
        let new_text = single_line(new_text);
        let range = self.target_range(range);
        self.text.replace_range(range.clone(), &new_text);
        self.move_to(range.start + new_text.len());
        self.marked = None;
    }

    /// Replaces `range`, or the composing text, or else the selection, with
    /// `new_text` that the input method is still composing, and marks it.
    ///
    /// `selected_utf16` is where to put the selection, in UTF-16 units
    /// relative to the start of `new_text`; without it the caret goes after
    /// the new text. Empty `new_text` ends the composition.
    pub fn replace_and_mark(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        selected_utf16: Option<Range<usize>>,
    ) {
        let new_text = single_line(new_text);
        let range = self.target_range(range);
        self.text.replace_range(range.clone(), &new_text);
        let inserted = range.start..range.start + new_text.len();
        self.marked = (!inserted.is_empty()).then(|| inserted.clone());
        match selected_utf16 {
            Some(selected) => {
                let start = range.start + utf8_offset(&new_text, selected.start);
                let end = range.start + utf8_offset(&new_text, selected.end);
                self.select_range(start..end);
            }
            None => self.move_to(inserted.end),
        }
    }

    /// Ends the composition, keeping the composed text as typed text.
    pub fn unmark(&mut self) {
        self.marked = None;
    }

    /// Backspace: deletes the selection, or the grapheme before the caret.
    /// Returns false, and changes nothing, when there is nothing to delete.
    pub fn delete_backward(&mut self) -> bool {
        self.delete_towards(self.previous_grapheme(self.cursor()))
    }

    /// Delete: deletes the selection, or the grapheme after the caret.
    /// Returns false, and changes nothing, when there is nothing to delete.
    pub fn delete_forward(&mut self) -> bool {
        self.delete_towards(self.next_grapheme(self.cursor()))
    }

    /// Deletes the selection, or the word before the caret.
    /// Returns false, and changes nothing, when there is nothing to delete.
    pub fn delete_word_backward(&mut self) -> bool {
        self.delete_towards(self.previous_word_start(self.cursor()))
    }

    /// Deletes the selection, or the word after the caret.
    /// Returns false, and changes nothing, when there is nothing to delete.
    pub fn delete_word_forward(&mut self) -> bool {
        self.delete_towards(self.next_word_end(self.cursor()))
    }

    /// Deletes the selection if there is one, otherwise the text between the
    /// caret and `offset`.
    fn delete_towards(&mut self, offset: usize) -> bool {
        if self.selection.is_empty() {
            if offset == self.cursor() {
                return false;
            }
            self.select_to(offset);
        }
        self.replace(None, "");
        true
    }

    /// The start of the grapheme before `offset`, or 0.
    pub fn previous_grapheme(&self, offset: usize) -> usize {
        self.text
            .grapheme_indices(true)
            .rev()
            .map(|(index, _)| index)
            .find(|&index| index < offset)
            .unwrap_or(0)
    }

    /// The end of the grapheme after `offset`, or the end of the text.
    pub fn next_grapheme(&self, offset: usize) -> usize {
        self.text
            .grapheme_indices(true)
            .map(|(index, _)| index)
            .find(|&index| index > offset)
            .unwrap_or(self.text.len())
    }

    /// The start of the word before `offset`, skipping any spaces and
    /// punctuation in between, or 0.
    pub fn previous_word_start(&self, offset: usize) -> usize {
        self.words()
            .rev()
            .find(|word| word.start < offset)
            .map_or(0, |word| word.start)
    }

    /// The end of the word after `offset`, skipping any spaces and
    /// punctuation in between, or the end of the text.
    pub fn next_word_end(&self, offset: usize) -> usize {
        self.words()
            .find(|word| word.end > offset)
            .map_or(self.text.len(), |word| word.end)
    }

    /// The word, run of spaces or punctuation mark at `offset`, as a
    /// double-click selects it. At the very end of the text it is the last one.
    pub fn segment_at(&self, offset: usize) -> Range<usize> {
        let offset = self.clamp(offset);
        let mut last = 0..0;
        for (start, segment) in self.text.split_word_bound_indices() {
            let range = start..start + segment.len();
            if range.contains(&offset) {
                return range;
            }
            last = range;
        }
        last
    }

    /// The words of the text: Unicode word segments with a letter or digit in them.
    fn words(&self) -> impl DoubleEndedIterator<Item = Range<usize>> + '_ {
        self.text
            .split_word_bound_indices()
            .filter(|(_, segment)| segment.chars().any(char::is_alphanumeric))
            .map(|(start, segment)| start..start + segment.len())
    }

    /// `range` if given, otherwise the composing text, otherwise the selection.
    fn target_range(&self, range: Option<Range<usize>>) -> Range<usize> {
        let range = range
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selection.clone());
        let start = self.clamp(range.start.min(range.end));
        let end = self.clamp(range.start.max(range.end));
        start..end
    }

    /// `offset`, moved back to a `char` boundary and into the text.
    fn clamp(&self, offset: usize) -> usize {
        let mut offset = offset.min(self.text.len());
        while !self.text.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    }

    /// The UTF-16 length of the text, as the input method counts it.
    pub fn len_utf16(&self) -> usize {
        self.text.encode_utf16().count()
    }

    pub fn offset_to_utf16(&self, offset: usize) -> usize {
        self.text[..self.clamp(offset)].encode_utf16().count()
    }

    /// The UTF-8 offset at the UTF-16 `offset`. An offset inside a surrogate
    /// pair, or past the end, moves to the end of that character or of the text.
    pub fn offset_from_utf16(&self, offset: usize) -> usize {
        utf8_offset(&self.text, offset)
    }

    pub fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    pub fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range.start)..self.offset_from_utf16(range.end)
    }
}

/// The UTF-8 offset in `text` at UTF-16 `offset`, rounded up to a `char`
/// boundary and capped at the end of `text`.
fn utf8_offset(text: &str, offset: usize) -> usize {
    let mut utf16 = 0;
    for (index, ch) in text.char_indices() {
        if utf16 >= offset {
            return index;
        }
        utf16 += ch.len_utf16();
    }
    text.len()
}

/// `text` with every control character, line breaks and tabs included,
/// replaced by a space. A space is one byte and one UTF-16 unit, like every C0
/// control, so offsets into the rest of the text stay valid.
fn single_line(text: &str) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

/// How far to scroll a single line of text, of width `text_width`, so that
/// the caret at `cursor_x` (and `caret_width` after it) shows in a box
/// `visible_width` wide, moving as little as possible from `scroll`.
///
/// The result never scrolls past the end of the text, so deleting from the
/// end of a long line pulls the text back rather than leaving a gap.
pub fn scroll_to_show(
    scroll: f32,
    cursor_x: f32,
    caret_width: f32,
    text_width: f32,
    visible_width: f32,
) -> f32 {
    let max_scroll = (text_width + caret_width - visible_width).max(0.0);
    let mut scroll = scroll.clamp(0.0, max_scroll);
    if cursor_x < scroll {
        scroll = cursor_x;
    } else if cursor_x + caret_width > scroll + visible_width {
        scroll = cursor_x + caret_width - visible_width;
    }
    scroll.clamp(0.0, max_scroll)
}

/// How far right to move a line of right-aligned text, `content_width` wide,
/// so that it and the caret (`caret_width` after it) end at the right edge of
/// a box `visible_width` wide. Text too wide to fit isn't moved: it scrolls
/// instead, as left-aligned text does.
pub fn right_align_offset(content_width: f32, caret_width: f32, visible_width: f32) -> f32 {
    (visible_width - content_width - caret_width).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn right_aligned_text_ends_against_the_caret_at_the_right_edge() {
        assert_eq!(right_align_offset(40.0, 1.0, 100.0), 59.0);
        // An empty field puts its caret at the right edge.
        assert_eq!(right_align_offset(0.0, 1.0, 100.0), 99.0);
    }

    #[test]
    fn right_aligned_text_too_wide_to_fit_is_not_moved() {
        assert_eq!(right_align_offset(99.0, 1.0, 100.0), 0.0);
        assert_eq!(right_align_offset(250.0, 1.0, 100.0), 0.0);
    }

    /// A state holding `text` with `selection` selected, caret at its end.
    fn state(text: &str, selection: Range<usize>) -> EditState {
        let mut state = EditState::new(text);
        state.select_range(selection);
        state
    }

    #[test]
    fn new_state_puts_the_caret_at_the_end() {
        let state = EditState::new("Rent");
        assert_eq!(state.selection(), 4..4);
        assert_eq!(state.cursor(), 4);
    }

    #[test]
    fn typing_replaces_the_selection_and_moves_the_caret_after_it() {
        let mut state = state("Joint saver", 0..5);
        state.replace(None, "Easy");
        assert_eq!(state.text(), "Easy saver");
        assert_eq!(state.selection(), 4..4);
    }

    #[test]
    fn line_breaks_and_tabs_become_spaces() {
        let mut state = EditState::new("");
        state.replace(None, "Current\r\naccount\tGBP");
        assert_eq!(state.text(), "Current  account GBP");
        assert_eq!(EditState::new("a\nb").text(), "a b");
    }

    #[test]
    fn arrows_step_over_whole_graphemes() {
        // "e" plus a combining acute accent, then a flag made of two regional indicators.
        let text = "ae\u{301}🇬🇧z";
        let mut state = EditState::new(text);
        state.move_left();
        assert_eq!(&text[state.cursor()..], "z");
        state.move_left();
        assert_eq!(&text[state.cursor()..], "🇬🇧z");
        state.move_left();
        assert_eq!(&text[state.cursor()..], "e\u{301}🇬🇧z");
        state.move_right();
        assert_eq!(&text[state.cursor()..], "🇬🇧z");
    }

    #[test]
    fn backspace_deletes_a_whole_grapheme() {
        let mut state = EditState::new("Café 👨‍👩‍👧");
        assert!(state.delete_backward());
        assert_eq!(state.text(), "Café ");
        assert!(state.delete_backward());
        assert!(state.delete_backward());
        assert_eq!(state.text(), "Caf");
    }

    #[test]
    fn delete_removes_the_grapheme_after_the_caret() {
        let mut state = state("ae\u{301}b", 1..1);
        assert!(state.delete_forward());
        assert_eq!(state.text(), "ab");
        assert_eq!(state.cursor(), 1);
    }

    #[test]
    fn deleting_with_nothing_to_delete_changes_nothing() {
        let mut state = state("ab", 0..0);
        assert!(!state.delete_backward());
        state.move_to(2);
        assert!(!state.delete_forward());
        assert_eq!(state.text(), "ab");
    }

    #[test]
    fn deleting_with_a_selection_deletes_just_the_selection() {
        let mut state = state("Groceries", 1..4);
        assert!(state.delete_forward());
        assert_eq!(state.text(), "Geries");
        assert_eq!(state.selection(), 1..1);
    }

    #[test]
    fn arrows_collapse_a_selection_to_its_edge() {
        let mut selected = state("abcdef", 2..4);
        selected.move_left();
        assert_eq!(selected.selection(), 2..2);
        let mut selected = state("abcdef", 2..4);
        selected.move_right();
        assert_eq!(selected.selection(), 4..4);
    }

    #[test]
    fn selecting_back_past_the_anchor_reverses_the_selection() {
        let mut state = state("abcdef", 3..3);
        state.select_to(5);
        assert_eq!((state.selection(), state.is_reversed()), (3..5, false));
        state.select_to(1);
        assert_eq!((state.selection(), state.is_reversed()), (1..3, true));
        assert_eq!(state.cursor(), 1);
        state.select_to(2);
        assert_eq!((state.selection(), state.is_reversed()), (2..3, true));
    }

    #[test]
    fn select_all_selects_the_whole_text() {
        let mut state = EditState::new("Holiday fund");
        state.select_all();
        assert_eq!(state.selected_text(), "Holiday fund");
    }

    #[test]
    fn word_movement_skips_spaces_and_punctuation() {
        let state = EditState::new("Joint, saver  account");
        assert_eq!(state.previous_word_start(21), 14);
        assert_eq!(state.previous_word_start(14), 7);
        assert_eq!(state.previous_word_start(7), 0);
        assert_eq!(state.previous_word_start(0), 0);
        assert_eq!(state.next_word_end(0), 5);
        assert_eq!(state.next_word_end(5), 12);
        assert_eq!(state.next_word_end(12), 21);
        assert_eq!(state.next_word_end(21), 21);
    }

    #[test]
    fn deleting_a_word_back_keeps_the_space_before_it() {
        let mut state = EditState::new("Joint saver");
        assert!(state.delete_word_backward());
        assert_eq!(state.text(), "Joint ");
        assert!(state.delete_word_backward());
        assert_eq!(state.text(), "");
        assert!(!state.delete_word_backward());
    }

    #[test]
    fn deleting_a_word_forward_takes_the_space_before_it() {
        let mut state = state("Joint saver", 5..5);
        assert!(state.delete_word_forward());
        assert_eq!(state.text(), "Joint");
    }

    #[test]
    fn double_click_segment_is_the_word_or_run_of_spaces_under_the_pointer() {
        let state = EditState::new("Joint  saver");
        assert_eq!(state.segment_at(2), 0..5);
        assert_eq!(state.segment_at(5), 5..7);
        assert_eq!(state.segment_at(7), 7..12);
        assert_eq!(state.segment_at(12), 7..12);
        assert_eq!(EditState::new("").segment_at(0), 0..0);
    }

    #[test]
    fn utf16_offsets_round_trip_through_astral_characters() {
        // 'é' is two UTF-8 bytes and one UTF-16 unit; '🙂' is four and two.
        let state = EditState::new("é🙂z");
        assert_eq!(state.len_utf16(), 4);
        assert_eq!(state.offset_to_utf16(2), 1);
        assert_eq!(state.offset_to_utf16(6), 3);
        assert_eq!(state.offset_from_utf16(1), 2);
        assert_eq!(state.offset_from_utf16(3), 6);
        assert_eq!(state.range_from_utf16(&(1..3)), 2..6);
        assert_eq!(state.range_to_utf16(&(2..7)), 1..4);
    }

    #[test]
    fn utf16_offsets_past_the_end_or_inside_a_pair_stay_on_a_boundary() {
        let state = EditState::new("a🙂");
        assert_eq!(state.offset_from_utf16(2), 5);
        assert_eq!(state.offset_from_utf16(99), 5);
        assert_eq!(state.offset_to_utf16(99), 3);
        assert_eq!(state.offset_to_utf16(3), 1);
    }

    #[test]
    fn out_of_range_offsets_are_clamped_rather_than_panicking() {
        let mut state = EditState::new("é");
        state.move_to(1);
        assert_eq!(state.cursor(), 0);
        state.select_range(Range { start: 9, end: 0 });
        assert_eq!(state.selection(), 0..2);
        state.replace(Some(1..40), "x");
        assert_eq!(state.text(), "x");
    }

    #[test]
    fn composition_marks_the_text_until_it_is_committed() {
        let mut state = EditState::new("");
        state.replace_and_mark(None, "k", None);
        assert_eq!((state.text(), state.marked()), ("k", Some(0..1)));
        state.replace_and_mark(None, "ka", None);
        assert_eq!((state.text(), state.marked()), ("ka", Some(0..2)));
        state.replace(None, "か");
        assert_eq!((state.text(), state.marked()), ("か", None));
        assert_eq!(state.selection(), 3..3);
    }

    #[test]
    fn composition_selection_is_relative_to_the_new_text() {
        let mut state = EditState::new("A🙂Z");
        state.replace_and_mark(Some(1..5), "é🙂", Some(1..3));
        assert_eq!(state.text(), "Aé🙂Z");
        assert_eq!(state.marked(), Some(1..7));
        assert_eq!(state.selection(), 3..7);

        state.replace_and_mark(None, "漢", Some(1..1));
        assert_eq!(state.text(), "A漢Z");
        assert_eq!(state.marked(), Some(1..4));
        assert_eq!(state.selection(), 4..4);
    }

    #[test]
    fn an_empty_composition_ends_it() {
        let mut state = EditState::new("AZ");
        state.move_to(1);
        state.replace_and_mark(None, "漢", None);
        state.replace_and_mark(None, "", Some(0..0));
        assert_eq!((state.text(), state.marked()), ("AZ", None));
        assert_eq!(state.selection(), 1..1);
    }

    #[test]
    fn unmarking_keeps_the_composed_text() {
        let mut state = EditState::new("");
        state.replace_and_mark(None, "ü", None);
        state.unmark();
        assert_eq!((state.text(), state.marked()), ("ü", None));
    }

    #[test]
    fn scroll_stays_put_while_the_caret_is_visible() {
        assert_eq!(scroll_to_show(10.0, 50.0, 1.0, 300.0, 100.0), 10.0);
    }

    #[test]
    fn scroll_follows_the_caret_past_either_edge() {
        assert_eq!(scroll_to_show(0.0, 150.0, 1.0, 300.0, 100.0), 51.0);
        assert_eq!(scroll_to_show(80.0, 20.0, 1.0, 300.0, 100.0), 20.0);
    }

    #[test]
    fn scroll_never_runs_past_the_end_of_the_text() {
        assert_eq!(scroll_to_show(200.0, 40.0, 1.0, 120.0, 100.0), 21.0);
        assert_eq!(scroll_to_show(30.0, 10.0, 1.0, 50.0, 100.0), 0.0);
    }
}

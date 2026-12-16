//! The rules a name the user types must follow, shared by account and
//! category names, so the two can never drift apart.

/// Why a name was refused by [`check_name`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NameProblem {
    /// Nothing but whitespace and hidden characters.
    Empty,
    /// A hidden character somewhere in the name.
    Hidden(char),
}

/// `name` with surrounding whitespace trimmed, or why it can't be a name.
///
/// A name is refused if it holds nothing but whitespace and hidden
/// characters, or if it holds a hidden character anywhere else. Hidden
/// characters are control characters (Unicode category Cc, such as NUL, or a
/// tab or line feed inside the name), the line and paragraph separators
/// (U+2028, U+2029), and the invisible characters U+00AD soft hyphen, U+200B
/// zero-width space, U+2060 word joiner and U+FEFF byte-order mark. They are
/// refused rather than removed, so the stored name is what the user typed,
/// and two names that look the same can't differ by one.
///
/// Other format characters are allowed, because some writing relies on them:
/// the zero-width joiner and non-joiner (U+200D, U+200C) join emoji and shape
/// Persian and Indic text, and the bidirectional marks order mixed Arabic,
/// Hebrew and Latin text.
pub(crate) fn check_name(name: &str) -> Result<&str, NameProblem> {
    let name = name.trim();
    if name.chars().all(|c| c.is_whitespace() || is_hidden(c)) {
        return Err(NameProblem::Empty);
    }
    if let Some(hidden) = name.chars().find(|&c| is_hidden(c)) {
        return Err(NameProblem::Hidden(hidden));
    }
    Ok(name)
}

/// Whether `c` is refused in a name (see [`check_name`]).
///
/// The import fingerprint has a similar list of invisible characters, but
/// the two are kept apart on purpose: the fingerprint's list is fixed by
/// ADR-0003 and removes characters, while names refuse them and also refuse
/// U+2060 and line breaks.
fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{ad}' | '\u{200b}' | '\u{2028}' | '\u{2029}' | '\u{2060}' | '\u{feff}'
        )
}

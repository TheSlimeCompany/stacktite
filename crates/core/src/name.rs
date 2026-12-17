#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NameProblem {
    Empty,
    Hidden(char),
}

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

fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{ad}' | '\u{200b}' | '\u{2028}' | '\u{2029}' | '\u{2060}' | '\u{feff}'
        )
}

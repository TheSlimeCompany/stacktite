use crate::rules::comparable;

pub(super) fn without_digits(payee: &str) -> Option<String> {
    let whole = comparable(payee);
    let words = whole.replace(char::is_numeric, "");
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = if words.contains(char::is_alphabetic) {
        words
    } else {
        whole
    };
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reference_that_changes_leaves_the_same_text() {
        for payee in [
            "STREAMLINE TV",
            "STREAMLINE TV 8841",
            "Streamline  TV 8842",
            "STREAMLINE 07 TV",
            "STREAMLINE TV８８",
        ] {
            assert_eq!(
                without_digits(payee).as_deref(),
                Some("streamline tv"),
                "{payee}"
            );
        }
        assert_ne!(
            without_digits("STREAMLINE TV"),
            without_digits("STREAMLINE FILMS")
        );
    }

    #[test]
    fn a_payee_with_no_letters_keeps_its_digits() {
        assert_eq!(without_digits("4417 / 002").as_deref(), Some("4417 / 002"));
        assert_ne!(without_digits("4417"), without_digits("4418"));
        assert_eq!(without_digits("  \t"), None);
    }
}

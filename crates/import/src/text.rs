//! Turns a bank file's bytes into text, for every text format we parse.
//!
//! Bank files come in UTF-8, with or without a byte-order mark, or in the
//! Windows code page older exports still use. This module tries UTF-8 first
//! and falls back to Windows-1252, which gives every byte a character, so a
//! file in that code page never fails to decode. It knows nothing about CSV
//! or OFX.
//!
//! What this returns is part of the fingerprint format (ADR-0003): the
//! payee is decoded here, so a change to how a byte decodes changes
//! fingerprints. The recorded-fingerprint tests of each parser guard it.

/// The character encoding a file was decoded from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextEncoding {
    /// UTF-8, with or without a leading byte-order mark.
    Utf8,
    /// Windows-1252, the Western European Windows code page. Its first 128
    /// characters are ASCII.
    Windows1252,
}

/// Why a file's bytes could not be read as text.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DecodeError {
    /// The file starts with a UTF-16 byte-order mark. UTF-16 isn't read yet,
    /// and reading it as a single-byte code page would give nonsense.
    #[error("the file is in UTF-16, which can't be read yet; save it as UTF-8 and try again")]
    Utf16,
    /// The file holds a zero byte, which no text file in a supported
    /// encoding does: it is likely UTF-16 without a byte-order mark, or not
    /// text at all.
    #[error(
        "the file holds a zero byte at offset {offset}, so it isn't text in UTF-8 or Windows-1252"
    )]
    ZeroByte {
        /// Where the first zero byte is, counted in bytes from the start.
        offset: usize,
    },
    /// The file starts with a UTF-8 byte-order mark but is not valid UTF-8.
    /// The mark says what the encoding is, so the bytes are not guessed at.
    #[error("the file is marked as UTF-8 but byte {offset} isn't valid UTF-8")]
    InvalidUtf8 {
        /// Where the first invalid byte is, counted in bytes from the start
        /// of the file, byte-order mark included.
        offset: usize,
    },
}

/// A file's text and the encoding it was read in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decoded {
    /// The file's text, without its byte-order mark.
    pub text: String,
    /// The encoding the text was read in.
    pub encoding: TextEncoding,
}

const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";

/// Reads `bytes` as text: UTF-8 if they are valid UTF-8, with any leading
/// byte-order mark removed, and Windows-1252 otherwise.
///
/// Fails rather than guess for UTF-16 files, files holding a zero byte, and
/// files marked as UTF-8 that aren't. A Windows-1252 file whose bytes happen
/// to be valid UTF-8 is read as UTF-8; outside ASCII, that takes byte pairs
/// that would read as nonsense such as `Ã©` in Windows-1252, which bank
/// payees don't hold.
pub fn decode(bytes: &[u8]) -> Result<Decoded, DecodeError> {
    if bytes.starts_with(b"\xFF\xFE") || bytes.starts_with(b"\xFE\xFF") {
        return Err(DecodeError::Utf16);
    }
    if let Some(offset) = bytes.iter().position(|&b| b == 0) {
        return Err(DecodeError::ZeroByte { offset });
    }
    if let Some(rest) = bytes.strip_prefix(UTF8_BOM) {
        return match std::str::from_utf8(rest) {
            Ok(text) => Ok(Decoded {
                text: text.to_owned(),
                encoding: TextEncoding::Utf8,
            }),
            Err(error) => Err(DecodeError::InvalidUtf8 {
                offset: UTF8_BOM.len() + error.valid_up_to(),
            }),
        };
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => Ok(Decoded {
            text: text.to_owned(),
            encoding: TextEncoding::Utf8,
        }),
        Err(_) => Ok(Decoded {
            text: bytes.iter().map(|&b| windows_1252(b)).collect(),
            encoding: TextEncoding::Windows1252,
        }),
    }
}

/// The character a Windows-1252 byte stands for.
///
/// Bytes 0x80 to 0x9F hold typographic characters such as `€` and `’`; the
/// five that Windows-1252 leaves undefined become the C1 control character
/// with the same number, as the WHATWG Encoding Standard decodes them. Every
/// other byte is the Latin-1 character with the same number.
fn windows_1252(byte: u8) -> char {
    const HIGH: [char; 32] = [
        '\u{20AC}', '\u{0081}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}',
        '\u{2021}', '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{008D}',
        '\u{017D}', '\u{008F}', '\u{0090}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}',
        '\u{2022}', '\u{2013}', '\u{2014}', '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}',
        '\u{0153}', '\u{009D}', '\u{017E}', '\u{0178}',
    ];
    match byte {
        0x80..=0x9F => HIGH[usize::from(byte - 0x80)],
        _ => char::from(byte),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(bytes: &[u8]) -> (String, TextEncoding) {
        let decoded = decode(bytes).unwrap();
        (decoded.text, decoded.encoding)
    }

    #[test]
    fn reads_utf8_as_it_is() {
        assert_eq!(
            text("Café,-4.50".as_bytes()),
            ("Café,-4.50".to_owned(), TextEncoding::Utf8)
        );
    }

    #[test]
    fn drops_a_leading_utf8_byte_order_mark() {
        assert_eq!(
            text(b"\xEF\xBB\xBFDate,Amount"),
            ("Date,Amount".to_owned(), TextEncoding::Utf8)
        );
    }

    #[test]
    fn keeps_a_byte_order_mark_that_is_not_at_the_start() {
        assert_eq!(text(b"a\xEF\xBB\xBFb").0, "a\u{feff}b");
    }

    #[test]
    fn falls_back_to_windows_1252_for_bytes_that_are_not_utf8() {
        assert_eq!(
            text(b"Caf\xE9 \x80 \x93quoted\x94"),
            (
                "Café € \u{201c}quoted\u{201d}".to_owned(),
                TextEncoding::Windows1252
            )
        );
    }

    #[test]
    fn decodes_every_windows_1252_byte_to_one_character() {
        let all: Vec<u8> = (1..=255).collect();
        let decoded = text(&all).0;
        assert_eq!(decoded.chars().count(), 255);
        assert_eq!(decoded.chars().nth(0x81 - 1), Some('\u{0081}'));
        assert_eq!(decoded.chars().nth(0x9F - 1), Some('\u{0178}'));
        assert_eq!(decoded.chars().nth(0xFF - 1), Some('ÿ'));
    }

    #[test]
    fn reads_an_empty_file_as_empty_text() {
        assert_eq!(text(b""), (String::new(), TextEncoding::Utf8));
        assert_eq!(text(UTF8_BOM), (String::new(), TextEncoding::Utf8));
    }

    #[test]
    fn refuses_utf16_rather_than_misreading_it() {
        assert_eq!(decode(b"\xFF\xFED\x00a\x00"), Err(DecodeError::Utf16));
        assert_eq!(decode(b"\xFE\xFF\x00D\x00a"), Err(DecodeError::Utf16));
    }

    #[test]
    fn refuses_a_file_holding_a_zero_byte() {
        assert_eq!(
            decode(b"D\x00a\x00"),
            Err(DecodeError::ZeroByte { offset: 1 })
        );
    }

    #[test]
    fn refuses_a_file_marked_as_utf8_that_is_not() {
        assert_eq!(
            decode(b"\xEF\xBB\xBFCaf\xE9"),
            Err(DecodeError::InvalidUtf8 { offset: 6 })
        );
    }
}

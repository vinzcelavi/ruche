//! The colors of `settings.json` in a draft: JSON with comments, cut into the
//! kinds of tokens Zed colors, each named after the key of its color in a
//! theme's `syntax`.

use std::ops::Range;

/// What a piece of JSON is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Token {
    /// A string before a colon: an object's key.
    Property,
    String,
    Number,
    Boolean,
    Null,
    Comment,
    Bracket,
    /// A comma or a colon.
    Delimiter,
}

impl Token {
    /// The key of its color in a theme's `syntax`, as Zed's JSON highlighting
    /// names it.
    pub fn capture(self) -> &'static str {
        match self {
            Token::Property => "property",
            Token::String => "string",
            Token::Number => "number",
            Token::Boolean => "boolean",
            Token::Null => "constant.builtin",
            Token::Comment => "comment",
            Token::Bracket => "punctuation.bracket",
            Token::Delimiter => "punctuation.delimiter",
        }
    }
}

/// The tokens of `text` that have a color, in order. Text as it is typed is
/// often not JSON yet: it is cut all the same, and a string left open ends
/// with its line.
pub fn jsonc(text: &str) -> Vec<(Range<usize>, Token)> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut at = 0;
    // Every slice starts and ends on an ASCII byte: always a char boundary.
    while at < bytes.len() {
        let start = at;
        let token = match bytes[at] {
            b'/' if bytes.get(at + 1) == Some(&b'/') => {
                at = text[at..].find('\n').map_or(bytes.len(), |end| at + end);
                Token::Comment
            }
            b'/' if bytes.get(at + 1) == Some(&b'*') => {
                at = text[at + 2..]
                    .find("*/")
                    .map_or(bytes.len(), |end| at + 2 + end + 2);
                Token::Comment
            }
            b'"' => {
                at = string_end(bytes, at);
                if bytes[at..]
                    .iter()
                    .find(|byte| !byte.is_ascii_whitespace())
                    .is_some_and(|byte| *byte == b':')
                {
                    Token::Property
                } else {
                    Token::String
                }
            }
            b'{' | b'}' | b'[' | b']' => {
                at += 1;
                Token::Bracket
            }
            b',' | b':' => {
                at += 1;
                Token::Delimiter
            }
            b'-' | b'0'..=b'9' => {
                at += 1;
                while bytes.get(at).is_some_and(|byte| {
                    matches!(byte, b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')
                }) {
                    at += 1;
                }
                Token::Number
            }
            byte if byte.is_ascii_alphabetic() => {
                while bytes.get(at).is_some_and(u8::is_ascii_alphanumeric) {
                    at += 1;
                }
                match &text[start..at] {
                    "true" | "false" => Token::Boolean,
                    "null" => Token::Null,
                    _ => continue,
                }
            }
            _ => {
                at += 1;
                continue;
            }
        };
        tokens.push((start..at, token));
    }
    tokens
}

/// Just after the string that opens at `start`: past its closing quote, or
/// at the end of its line when it has none.
fn string_end(bytes: &[u8], start: usize) -> usize {
    let mut at = start + 1;
    while let Some(byte) = bytes.get(at) {
        match byte {
            b'"' => return at + 1,
            b'\n' => return at,
            b'\\' => at += 2,
            _ => at += 1,
        }
    }
    bytes.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(text: &str) -> Vec<(&str, Token)> {
        jsonc(text)
            .into_iter()
            .map(|(range, token)| (&text[range], token))
            .collect()
    }

    #[test]
    fn settings_are_cut_as_zed_colors_them() {
        use Token::*;
        let text = "{\n  // Font size.\n  \"size\": 12, \"on\": true,\n  \"list\": [null, -1.5e3, \"a\"]\n}";
        assert_eq!(
            cut(text),
            [
                ("{", Bracket),
                ("// Font size.", Comment),
                ("\"size\"", Property),
                (":", Delimiter),
                ("12", Number),
                (",", Delimiter),
                ("\"on\"", Property),
                (":", Delimiter),
                ("true", Boolean),
                (",", Delimiter),
                ("\"list\"", Property),
                (":", Delimiter),
                ("[", Bracket),
                ("null", Null),
                (",", Delimiter),
                ("-1.5e3", Number),
                (",", Delimiter),
                ("\"a\"", String),
                ("]", Bracket),
                ("}", Bracket),
            ]
        );
    }

    #[test]
    fn text_being_typed_is_cut_all_the_same() {
        use Token::*;
        // A key whose colon is on the next line, an escaped quote, a block
        // comment, accented letters, words that mean nothing.
        let text = "\"k\\\"é\"\n: /* a\nb */ yes \"open\n\"é\"";
        assert_eq!(
            cut(text),
            [
                ("\"k\\\"é\"", Property),
                (":", Delimiter),
                ("/* a\nb */", Comment),
                ("\"open", String),
                ("\"é\"", String),
            ]
        );
        // Unfinished at the very end.
        assert_eq!(cut("/* a"), [("/* a", Comment)]);
        assert_eq!(cut("\"a\\"), [("\"a\\", String)]);
        assert_eq!(cut(""), []);
    }
}

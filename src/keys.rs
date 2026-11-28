//! Key presses → the bytes a terminal sends for them (xterm conventions).
//!
//! Only keys that do not simply type text are handled here. Printable keys
//! return `None`: their text reaches the terminal through the platform's text
//! input, which is what makes dead keys, option-characters and input methods
//! work.

use gpui::Keystroke;

use crate::protocol::Mode;

/// Encodes a key press, or returns `None` when the key types text or means
/// nothing to a terminal.
///
/// With `option_as_meta`, option-letter sends ESC + letter instead of typing
/// the character the layout puts there.
pub fn encode_keystroke(
    keystroke: &Keystroke,
    mode: &Mode,
    option_as_meta: bool,
) -> Option<Vec<u8>> {
    let modifiers = keystroke.modifiers;
    let key = keystroke.key.as_str();
    let (shift, alt, control) = (modifiers.shift, modifiers.alt, modifiers.control);

    if modifiers.platform {
        // macOS line-editing habits, as the shell's own shortcuts.
        let only_cmd = !shift && !alt && !control;
        return match key {
            "left" if only_cmd => Some(vec![0x01]),
            "right" if only_cmd => Some(vec![0x05]),
            "backspace" if only_cmd => Some(vec![0x15]),
            _ => None,
        };
    }

    // xterm's modifier parameter: 1 + shift(1) + alt(2) + control(4).
    let code = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(control);
    let modified = code != 1;
    let cursor_key = |letter: char| {
        if modified {
            format!("\x1b[1;{code}{letter}")
        } else if mode.app_cursor {
            format!("\x1bO{letter}")
        } else {
            format!("\x1b[{letter}")
        }
    };
    let tilde_key = |number: u8| {
        if modified {
            format!("\x1b[{number};{code}~")
        } else {
            format!("\x1b[{number}~")
        }
    };
    let function_key = |letter: char| {
        if modified {
            format!("\x1b[1;{code}{letter}")
        } else {
            format!("\x1bO{letter}")
        }
    };

    let sequence = match key {
        "enter" if alt => "\x1b\r".to_string(),
        // A bare line feed: what programs read as "new line, do not submit".
        "enter" if shift => "\n".to_string(),
        "enter" => "\r".to_string(),
        "tab" if shift => "\x1b[Z".to_string(),
        "tab" => "\t".to_string(),
        "escape" => "\x1b".to_string(),
        "backspace" if alt => "\x1b\x7f".to_string(),
        "backspace" if control => "\x08".to_string(),
        "backspace" => "\x7f".to_string(),
        // Word motion, the way macOS terminals send it.
        "left" if alt && !shift && !control => "\x1bb".to_string(),
        "right" if alt && !shift && !control => "\x1bf".to_string(),
        "up" => cursor_key('A'),
        "down" => cursor_key('B'),
        "right" => cursor_key('C'),
        "left" => cursor_key('D'),
        "home" => cursor_key('H'),
        "end" => cursor_key('F'),
        "insert" => tilde_key(2),
        "delete" => tilde_key(3),
        "pageup" => tilde_key(5),
        "pagedown" => tilde_key(6),
        "f1" => function_key('P'),
        "f2" => function_key('Q'),
        "f3" => function_key('R'),
        "f4" => function_key('S'),
        "f5" => tilde_key(15),
        "f6" => tilde_key(17),
        "f7" => tilde_key(18),
        "f8" => tilde_key(19),
        "f9" => tilde_key(20),
        "f10" => tilde_key(21),
        "f11" => tilde_key(23),
        "f12" => tilde_key(24),
        _ => return encode_character(key, shift, alt, control, option_as_meta),
    };
    Some(sequence.into_bytes())
}

/// Control and meta combinations of a character key.
fn encode_character(
    key: &str,
    shift: bool,
    alt: bool,
    control: bool,
    option_as_meta: bool,
) -> Option<Vec<u8>> {
    let character = match key {
        "space" => ' ',
        _ => {
            let mut chars = key.chars();
            let character = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            character
        }
    };
    let mut bytes = Vec::new();
    if control {
        let byte = match character.to_ascii_lowercase() {
            letter @ 'a'..='z' => letter as u8 - b'a' + 1,
            '@' | '2' | ' ' => 0x00,
            '[' | '3' => 0x1b,
            '\\' | '4' => 0x1c,
            ']' | '5' => 0x1d,
            '^' | '6' => 0x1e,
            '_' | '-' | '7' => 0x1f,
            '?' | '8' => 0x7f,
            _ => return None,
        };
        if alt {
            bytes.push(0x1b);
        }
        bytes.push(byte);
    } else if alt && option_as_meta {
        let character = if shift {
            character.to_ascii_uppercase()
        } else {
            character
        };
        bytes.push(0x1b);
        bytes.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes());
    } else {
        return None;
    }
    Some(bytes)
}

/// The bytes of a paste. In bracketed mode the text is wrapped in the paste
/// markers, with any escape character removed so that the text cannot close
/// the bracket itself; otherwise line ends become carriage returns, as if
/// typed.
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    if bracketed {
        let safe = text.replace('\x1b', "");
        format!("\x1b[200~{safe}\x1b[201~").into_bytes()
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode(keystroke: &str) -> Option<String> {
        encode_with(keystroke, &Mode::default(), false)
    }

    fn encode_with(keystroke: &str, mode: &Mode, option_as_meta: bool) -> Option<String> {
        let keystroke = Keystroke::parse(keystroke).unwrap();
        encode_keystroke(&keystroke, mode, option_as_meta)
            .map(|bytes| String::from_utf8(bytes).unwrap())
    }

    #[test]
    fn printable_keys_are_left_to_text_input() {
        assert_eq!(encode("a"), None);
        assert_eq!(encode("shift-a"), None);
        assert_eq!(encode("space"), None);
        assert_eq!(encode("alt-l"), None);
        assert_eq!(encode("cmd-t"), None);
    }

    #[test]
    fn editing_keys() {
        assert_eq!(encode("enter").as_deref(), Some("\r"));
        assert_eq!(encode("shift-enter").as_deref(), Some("\n"));
        assert_eq!(encode("alt-enter").as_deref(), Some("\x1b\r"));
        assert_eq!(encode("tab").as_deref(), Some("\t"));
        assert_eq!(encode("shift-tab").as_deref(), Some("\x1b[Z"));
        assert_eq!(encode("escape").as_deref(), Some("\x1b"));
        assert_eq!(encode("backspace").as_deref(), Some("\x7f"));
        assert_eq!(encode("alt-backspace").as_deref(), Some("\x1b\x7f"));
        assert_eq!(encode("delete").as_deref(), Some("\x1b[3~"));
        assert_eq!(encode("cmd-left").as_deref(), Some("\x01"));
        assert_eq!(encode("cmd-right").as_deref(), Some("\x05"));
        assert_eq!(encode("cmd-backspace").as_deref(), Some("\x15"));
    }

    #[test]
    fn cursor_keys_follow_the_application_mode_and_modifiers() {
        let app = Mode {
            app_cursor: true,
            ..Mode::default()
        };
        assert_eq!(encode("up").as_deref(), Some("\x1b[A"));
        assert_eq!(encode_with("up", &app, false).as_deref(), Some("\x1bOA"));
        assert_eq!(encode_with("home", &app, false).as_deref(), Some("\x1bOH"));
        assert_eq!(encode("end").as_deref(), Some("\x1b[F"));
        assert_eq!(encode("shift-right").as_deref(), Some("\x1b[1;2C"));
        assert_eq!(encode("ctrl-left").as_deref(), Some("\x1b[1;5D"));
        // Modified keys ignore the application mode.
        assert_eq!(
            encode_with("ctrl-up", &app, false).as_deref(),
            Some("\x1b[1;5A")
        );
        assert_eq!(encode("alt-left").as_deref(), Some("\x1bb"));
        assert_eq!(encode("alt-right").as_deref(), Some("\x1bf"));
        assert_eq!(encode("alt-shift-left").as_deref(), Some("\x1b[1;4D"));
        assert_eq!(encode("pageup").as_deref(), Some("\x1b[5~"));
        assert_eq!(encode("ctrl-pagedown").as_deref(), Some("\x1b[6;5~"));
    }

    #[test]
    fn function_keys() {
        assert_eq!(encode("f1").as_deref(), Some("\x1bOP"));
        assert_eq!(encode("f4").as_deref(), Some("\x1bOS"));
        assert_eq!(encode("shift-f2").as_deref(), Some("\x1b[1;2Q"));
        assert_eq!(encode("f5").as_deref(), Some("\x1b[15~"));
        assert_eq!(encode("f12").as_deref(), Some("\x1b[24~"));
        assert_eq!(encode("ctrl-f6").as_deref(), Some("\x1b[17;5~"));
    }

    #[test]
    fn control_and_meta_characters() {
        assert_eq!(encode("ctrl-c").as_deref(), Some("\x03"));
        assert_eq!(encode("ctrl-shift-c").as_deref(), Some("\x03"));
        assert_eq!(encode("ctrl-z").as_deref(), Some("\x1a"));
        assert_eq!(encode("ctrl-space").as_deref(), Some("\0"));
        assert_eq!(encode("ctrl-[").as_deref(), Some("\x1b"));
        assert_eq!(encode("ctrl-\\").as_deref(), Some("\x1c"));
        assert_eq!(encode("ctrl-_").as_deref(), Some("\x1f"));
        assert_eq!(encode("ctrl-alt-x").as_deref(), Some("\x1b\x18"));
        assert_eq!(encode("ctrl-1"), None);
        assert_eq!(
            encode_with("alt-b", &Mode::default(), true).as_deref(),
            Some("\x1bb")
        );
        assert_eq!(
            encode_with("alt-shift-b", &Mode::default(), true).as_deref(),
            Some("\x1bB")
        );
        assert_eq!(
            encode_with("alt-space", &Mode::default(), true).as_deref(),
            Some("\x1b ")
        );
    }

    #[test]
    fn paste_is_bracketed_only_when_asked() {
        assert_eq!(encode_paste("a\nb\r\nc", false), b"a\rb\rc");
        assert_eq!(encode_paste("a\nb", true), b"\x1b[200~a\nb\x1b[201~");
        // The paste cannot end the bracket early.
        assert_eq!(
            encode_paste("x\x1b[201~rm -rf", true),
            b"\x1b[200~x[201~rm -rf\x1b[201~"
        );
    }
}

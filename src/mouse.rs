//! Mouse events → the reports a program asked for (xterm mouse protocol).

use crate::protocol::Mode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
    Press(Button),
    Release(Button),
    /// Movement, with the button held if any.
    Move(Option<Button>),
    WheelUp,
    WheelDown,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MouseModifiers {
    pub shift: bool,
    pub alt: bool,
    pub control: bool,
}

/// Whether the program wants to hear about the mouse at all.
pub fn reports_mouse(mode: &Mode) -> bool {
    mode.mouse_report_click || mode.mouse_drag || mode.mouse_motion
}

/// Encodes a mouse event at a cell (0-based), or `None` when the program did
/// not ask for that kind of event.
pub fn encode_mouse(
    action: MouseAction,
    column: usize,
    row: usize,
    modifiers: MouseModifiers,
    mode: &Mode,
) -> Option<Vec<u8>> {
    if !reports_mouse(mode) {
        return None;
    }
    let button_code = |button: Button| match button {
        Button::Left => 0,
        Button::Middle => 1,
        Button::Right => 2,
    };
    let (mut code, release) = match action {
        MouseAction::Press(button) => (button_code(button), false),
        MouseAction::Release(button) => (button_code(button), true),
        MouseAction::Move(Some(button)) if mode.mouse_drag || mode.mouse_motion => {
            (button_code(button) + 32, false)
        }
        // 3 means "no button" in a motion report.
        MouseAction::Move(None) if mode.mouse_motion => (3 + 32, false),
        MouseAction::Move(_) => return None,
        MouseAction::WheelUp => (64, false),
        MouseAction::WheelDown => (65, false),
    };
    code += 4 * u32::from(modifiers.shift)
        + 8 * u32::from(modifiers.alt)
        + 16 * u32::from(modifiers.control);
    let (x, y) = (column as u32 + 1, row as u32 + 1);

    if mode.sgr_mouse {
        let end = if release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{code};{x};{y}{end}").into_bytes());
    }
    // The legacy encoding has no release per button and packs each value in
    // one byte (or one UTF-8 character in mode 1005), offset by 32.
    if release {
        code = code - code % 4 + 3;
    }
    let mut report = b"\x1b[M".to_vec();
    for value in [code, x, y] {
        let value = value + 32;
        if mode.utf8_mouse {
            let character = char::from_u32(value)?;
            report.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes());
        } else {
            report.push(u8::try_from(value).ok()?);
        }
    }
    Some(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sgr(mode: Mode) -> Mode {
        Mode {
            sgr_mouse: true,
            ..mode
        }
    }

    fn encode(action: MouseAction, mode: &Mode) -> Option<String> {
        encode_mouse(action, 4, 9, MouseModifiers::default(), mode)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
    }

    #[test]
    fn nothing_is_reported_unless_asked() {
        let mode = Mode::default();
        assert!(!reports_mouse(&mode));
        assert_eq!(encode(MouseAction::Press(Button::Left), &mode), None);
        assert_eq!(encode(MouseAction::WheelUp, &sgr(mode)), None);
    }

    #[test]
    fn sgr_reports() {
        let clicks = sgr(Mode {
            mouse_report_click: true,
            ..Mode::default()
        });
        assert_eq!(
            encode(MouseAction::Press(Button::Left), &clicks).as_deref(),
            Some("\x1b[<0;5;10M")
        );
        assert_eq!(
            encode(MouseAction::Release(Button::Left), &clicks).as_deref(),
            Some("\x1b[<0;5;10m")
        );
        assert_eq!(
            encode(MouseAction::Press(Button::Right), &clicks).as_deref(),
            Some("\x1b[<2;5;10M")
        );
        assert_eq!(
            encode(MouseAction::WheelUp, &clicks).as_deref(),
            Some("\x1b[<64;5;10M")
        );
        assert_eq!(
            encode(MouseAction::WheelDown, &clicks).as_deref(),
            Some("\x1b[<65;5;10M")
        );
        // Click-only mode: no motion.
        assert_eq!(encode(MouseAction::Move(Some(Button::Left)), &clicks), None);

        let drag = sgr(Mode {
            mouse_drag: true,
            ..Mode::default()
        });
        assert_eq!(
            encode(MouseAction::Move(Some(Button::Left)), &drag).as_deref(),
            Some("\x1b[<32;5;10M")
        );
        assert_eq!(encode(MouseAction::Move(None), &drag), None);
        let motion = sgr(Mode {
            mouse_motion: true,
            ..Mode::default()
        });
        assert_eq!(
            encode(MouseAction::Move(None), &motion).as_deref(),
            Some("\x1b[<35;5;10M")
        );

        let modifiers = MouseModifiers {
            shift: true,
            alt: false,
            control: true,
        };
        let with_modifiers =
            encode_mouse(MouseAction::Press(Button::Middle), 0, 0, modifiers, &clicks);
        assert_eq!(with_modifiers.unwrap(), b"\x1b[<21;1;1M");
    }

    #[test]
    fn legacy_reports() {
        let clicks = Mode {
            mouse_report_click: true,
            ..Mode::default()
        };
        assert_eq!(
            encode_mouse(
                MouseAction::Press(Button::Left),
                4,
                9,
                MouseModifiers::default(),
                &clicks
            )
            .unwrap(),
            [0x1b, b'[', b'M', 32, 32 + 5, 32 + 10]
        );
        assert_eq!(
            encode_mouse(
                MouseAction::Release(Button::Right),
                4,
                9,
                MouseModifiers::default(),
                &clicks
            )
            .unwrap(),
            [0x1b, b'[', b'M', 32 + 3, 32 + 5, 32 + 10]
        );
        // Too far right for one byte: dropped, unless UTF-8 mode is on.
        assert_eq!(
            encode_mouse(
                MouseAction::Press(Button::Left),
                300,
                0,
                MouseModifiers::default(),
                &clicks
            ),
            None
        );
        let utf8 = Mode {
            utf8_mouse: true,
            ..clicks
        };
        let report = encode_mouse(
            MouseAction::Press(Button::Left),
            300,
            0,
            MouseModifiers::default(),
            &utf8,
        )
        .unwrap();
        assert_eq!(String::from_utf8(report).unwrap(), "\x1b[M \u{14d}!");
    }
}

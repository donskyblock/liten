//! What key presses and mouse events look like to the program in the terminal.

use alacritty_terminal::term::TermMode;
use liten_win::{Button, Keysym, Modifiers};

/// xterm's number for the held modifiers; 1 is none.
fn modifier(m: Modifiers) -> u8 {
    1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.ctrl as u8
}

pub fn encode(key: Keysym, text: Option<&str>, m: Modifiers, mode: TermMode) -> Vec<u8> {
    let n = modifier(m);
    // Keys that end in a letter, then those that end in a number and ~.
    let letter = |c: char, application: bool| {
        if n > 1 {
            format!("\x1b[1;{n}{c}")
        } else {
            format!("\x1b{}{c}", if application { 'O' } else { '[' })
        }
        .into_bytes()
    };
    let number = |code: u8| if n > 1 { format!("\x1b[{code};{n}~") } else { format!("\x1b[{code}~") }.into_bytes();
    let app = mode.contains(TermMode::APP_CURSOR);
    match key {
        Keysym::Up | Keysym::KP_Up => letter('A', app),
        Keysym::Down | Keysym::KP_Down => letter('B', app),
        Keysym::Right | Keysym::KP_Right => letter('C', app),
        Keysym::Left | Keysym::KP_Left => letter('D', app),
        Keysym::Home | Keysym::KP_Home => letter('H', app),
        Keysym::End | Keysym::KP_End => letter('F', app),
        Keysym::F1 => letter('P', true),
        Keysym::F2 => letter('Q', true),
        Keysym::F3 => letter('R', true),
        Keysym::F4 => letter('S', true),
        Keysym::F5 => number(15),
        Keysym::F6 => number(17),
        Keysym::F7 => number(18),
        Keysym::F8 => number(19),
        Keysym::F9 => number(20),
        Keysym::F10 => number(21),
        Keysym::F11 => number(23),
        Keysym::F12 => number(24),
        Keysym::Insert | Keysym::KP_Insert => number(2),
        Keysym::Delete | Keysym::KP_Delete => number(3),
        Keysym::Page_Up | Keysym::KP_Page_Up => number(5),
        Keysym::Page_Down | Keysym::KP_Page_Down => number(6),
        Keysym::ISO_Left_Tab => b"\x1b[Z".to_vec(),
        Keysym::BackSpace => match (m.alt, m.ctrl) {
            (true, _) => vec![0x1b, 0x7f],
            (_, true) => vec![0x08],
            _ => vec![0x7f],
        },
        _ => {
            let mut bytes = text.unwrap_or_default().as_bytes().to_vec();
            if m.alt && !bytes.is_empty() {
                bytes.insert(0, 0x1b);
            }
            bytes
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Mouse {
    Press(Button),
    Release(Button),
    /// Movement, with the left button held or not.
    Move(bool),
    WheelUp,
    WheelDown,
}

/// The report for a mouse event in a cell counted from 0, if the program asked for such.
pub fn mouse(event: Mouse, column: usize, line: usize, m: Modifiers, mode: TermMode) -> Option<Vec<u8>> {
    if !mode.intersects(TermMode::MOUSE_MODE) {
        return None;
    }
    let button = |b| match b {
        Button::Left => Some(0),
        Button::Middle => Some(1),
        Button::Right => Some(2),
        _ => None,
    };
    let (code, up) = match event {
        Mouse::Press(b) => (button(b)?, false),
        Mouse::Release(b) => (button(b)?, true),
        Mouse::Move(true) if mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) => (32, false),
        Mouse::Move(false) if mode.contains(TermMode::MOUSE_MOTION) => (35, false),
        Mouse::Move(_) => return None,
        Mouse::WheelUp => (64, false),
        Mouse::WheelDown => (65, false),
    };
    let held = 4 * m.shift as u8 + 8 * m.alt as u8 + 16 * m.ctrl as u8;
    if mode.contains(TermMode::SGR_MOUSE) {
        return Some(format!("\x1b[<{};{};{}{}", code + held, column + 1, line + 1, if up { 'm' } else { 'M' }).into_bytes());
    }
    // The old form has a byte each and cannot say which button was released, or go past 223.
    let code = if up { 3 } else { code } + held;
    (column < 223 && line < 223).then(|| vec![0x1b, b'[', b'M', 32 + code, 33 + column as u8, 33 + line as u8])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_mouse_follow_xterm() {
        let (none, ctrl) = (Modifiers::default(), Modifiers { ctrl: true, ..Default::default() });
        let shift_alt = Modifiers { shift: true, alt: true, ..Default::default() };
        let e = |k, t, m, mode| String::from_utf8(encode(k, t, m, mode)).unwrap();
        assert_eq!(e(Keysym::Up, None, none, TermMode::NONE), "\x1b[A");
        assert_eq!(e(Keysym::Up, None, none, TermMode::APP_CURSOR), "\x1bOA");
        assert_eq!(e(Keysym::Left, None, ctrl, TermMode::APP_CURSOR), "\x1b[1;5D");
        assert_eq!(e(Keysym::F2, None, none, TermMode::NONE), "\x1bOQ");
        assert_eq!(e(Keysym::F5, None, shift_alt, TermMode::NONE), "\x1b[15;4~");
        assert_eq!(e(Keysym::b, Some("b"), Modifiers { alt: true, ..none }, TermMode::NONE), "\x1bb");
        assert_eq!(mouse(Mouse::Press(Button::Left), 0, 0, none, TermMode::NONE), None);
        let sgr = TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE;
        assert_eq!(mouse(Mouse::Release(Button::Right), 4, 9, ctrl, sgr).unwrap(), b"\x1b[<18;5;10m");
        assert_eq!(mouse(Mouse::Move(true), 4, 9, none, sgr), None);
        assert_eq!(mouse(Mouse::Press(Button::Left), 1, 2, none, TermMode::MOUSE_REPORT_CLICK).unwrap(), b"\x1b[M \"#");
    }
}

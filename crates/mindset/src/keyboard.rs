//! Keyboard / mouse / joystick matrix scanned by the i8749 keyboard MCU
//! (MAME `keyscan()`, `rtl/mindset_kbd.sv`).
//!
//! The MCU drives a 16-bit select word {P2, P1}: bits 0..10 select key
//! rows (active low); bit 13 low selects controller port A and bit 15 low
//! port B (the BIOS's JOYSTICK/MOUSE-A and -B: INT EEh AH=1Fh returns
//! A's switches in AL and its X/Y change in BX/CX, B's in AH and DX/SI).
//! The MCU scans both ports the same way (bit 12 = axis X/Y, bit 11 =
//! low/high nibble). A mouse answers with its counters and buttons, a
//! switch joystick with its switch lines whatever the nibble. The FPGA
//! core and MAME wire the joystick to A and the mouse to B; `mouse_on_a`
//! swaps them. It reads the 9-bit result on BUS (bits 7..0) and T1
//! (bit 8).

/// A key position in the Mindset 11x9 matrix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub row: u8,
    pub col: u8,
}

const fn k(row: u8, col: u8) -> Key {
    Key { row, col }
}

/// Named Mindset keys (positions from `rtl/mindset_kbd.sv`).
pub mod keys {
    use super::{k, Key};
    pub const N2: Key = k(0, 0);
    pub const N3: Key = k(0, 1);
    pub const N4: Key = k(0, 2);
    pub const N5: Key = k(0, 3);
    pub const N6: Key = k(0, 4);
    pub const N7: Key = k(0, 5);
    pub const N8: Key = k(0, 6);
    pub const N9: Key = k(0, 7);
    pub const F9: Key = k(1, 0);
    pub const F10: Key = k(1, 1);
    pub const START: Key = k(1, 2);
    pub const PAUSE: Key = k(1, 3);
    pub const SYS_CONFIG: Key = k(1, 4);
    pub const RESET: Key = k(1, 5);
    pub const ESC: Key = k(1, 6);
    pub const N1: Key = k(1, 7);
    pub const F1: Key = k(2, 0);
    pub const F2: Key = k(2, 1);
    pub const F3: Key = k(2, 2);
    pub const F4: Key = k(2, 3);
    pub const F5: Key = k(2, 4);
    pub const F6: Key = k(2, 5);
    pub const F7: Key = k(2, 6);
    pub const F8: Key = k(2, 7);
    pub const N0: Key = k(3, 0);
    pub const MINUS: Key = k(3, 1);
    pub const EQUALS: Key = k(3, 2);
    pub const GRAVE: Key = k(3, 3);
    pub const BACKSLASH: Key = k(3, 4);
    pub const INSERT: Key = k(3, 5);
    pub const PGUP: Key = k(3, 6);
    pub const BREAK: Key = k(3, 7);
    pub const TAB: Key = k(4, 0);
    pub const Q: Key = k(4, 1);
    pub const W: Key = k(4, 2);
    pub const E: Key = k(4, 3);
    pub const R: Key = k(4, 4);
    pub const T: Key = k(4, 5);
    pub const Y: Key = k(4, 6);
    pub const U: Key = k(4, 7);
    pub const I: Key = k(5, 0);
    pub const O: Key = k(5, 1);
    pub const P: Key = k(5, 2);
    pub const LBRACKET: Key = k(5, 3);
    pub const RBRACKET: Key = k(5, 4);
    pub const BACKSPACE: Key = k(5, 5);
    pub const DELETE: Key = k(5, 6);
    pub const PGDN: Key = k(5, 7);
    pub const CAPS: Key = k(5, 8);
    pub const CTRL: Key = k(6, 1);
    pub const A: Key = k(6, 2);
    pub const S: Key = k(6, 3);
    pub const D: Key = k(6, 4);
    pub const F: Key = k(6, 5);
    pub const G: Key = k(6, 6);
    pub const H: Key = k(6, 7);
    pub const J: Key = k(7, 0);
    pub const K: Key = k(7, 1);
    pub const L: Key = k(7, 2);
    pub const SEMICOLON: Key = k(7, 3);
    pub const QUOTE: Key = k(7, 4);
    pub const RETURN: Key = k(7, 5);
    pub const HOME: Key = k(7, 6);
    pub const UP: Key = k(7, 7);
    pub const END: Key = k(8, 0);
    pub const ALT: Key = k(8, 1);
    pub const LSHIFT: Key = k(8, 2);
    pub const Z: Key = k(8, 3);
    pub const X: Key = k(8, 4);
    pub const C: Key = k(8, 5);
    pub const V: Key = k(8, 6);
    pub const B: Key = k(8, 7);
    pub const N: Key = k(9, 0);
    pub const M: Key = k(9, 1);
    pub const COMMA: Key = k(9, 2);
    pub const PERIOD: Key = k(9, 3);
    pub const SLASH: Key = k(9, 4);
    pub const RSHIFT: Key = k(9, 5);
    pub const PRTSC: Key = k(9, 6);
    pub const LEFT: Key = k(9, 7);
    pub const SCROLL_LOCK: Key = k(9, 8);
    pub const DOWN: Key = k(10, 0);
    pub const RIGHT: Key = k(10, 1);
    pub const SPACE: Key = k(10, 2);
}

/// Joystick bits (active-high here; inverted on the wire).
pub mod joy {
    pub const UP: u8 = 1 << 0;
    pub const DOWN: u8 = 1 << 1;
    pub const LEFT: u8 = 1 << 2;
    pub const RIGHT: u8 = 1 << 3;
    pub const B1: u8 = 1 << 4;
    pub const B2: u8 = 1 << 5;
}

#[derive(Clone, Debug)]
pub struct KeyMatrix {
    /// 9-bit rows, active low.
    rows: [u16; 11],
    pub mouse_x: u8,
    pub mouse_y: u8,
    pub mouse_left: bool,
    pub mouse_right: bool,
    pub joystick: u8,
    /// The mouse is in port A and the joystick in port B (default: the
    /// joystick in A, the mouse in B).
    pub mouse_on_a: bool,
    /// The matrix has no diodes: pressed keys also connect rows and columns
    /// that are not selected, so the third key of a rectangle makes the
    /// fourth read as pressed (the keyboard firmware then ignores the new
    /// key). On by default; the RTL and MAME have diodes.
    pub ghosting: bool,
}

impl Default for KeyMatrix {
    fn default() -> Self {
        KeyMatrix {
            rows: [0x1FF; 11],
            mouse_x: 0,
            mouse_y: 0,
            mouse_left: false,
            mouse_right: false,
            joystick: 0,
            mouse_on_a: false,
            ghosting: true,
        }
    }
}

impl KeyMatrix {
    pub fn set(&mut self, key: Key, pressed: bool) {
        let bit = 1u16 << key.col;
        let r = &mut self.rows[key.row as usize];
        if pressed {
            *r &= !bit;
        } else {
            *r |= bit;
        }
    }

    pub fn release_all(&mut self) {
        self.rows = [0x1FF; 11];
    }

    /// Accumulate a mouse movement (dy positive = screen down).
    pub fn mouse_move(&mut self, dx: i32, dy: i32) {
        self.mouse_x = self.mouse_x.wrapping_add(dx as u8);
        self.mouse_y = self.mouse_y.wrapping_add(dy as u8);
    }

    /// 9-bit scan result for select word {p2, p1}.
    pub fn scan(&self, p1: u8, p2: u8) -> u16 {
        let src = (p2 as u16) << 8 | p1 as u16;
        let mut res = !self.key_columns(src) & 0x1FF;
        let (mouse_sel, joy_sel) = self.port_selects(src);
        if mouse_sel {
            let cnt = if src & (1 << 12) != 0 {
                self.mouse_x
            } else {
                self.mouse_y
            };
            let nib = if src & (1 << 11) != 0 {
                cnt & 15
            } else {
                cnt >> 4
            };
            let w = 0x1C0
                | ((!self.mouse_right as u16) << 5)
                | ((!self.mouse_left as u16) << 4)
                | nib as u16;
            res &= w;
        }
        if joy_sel {
            res &= 0x1C0 | (!(self.joystick as u16) & 0x3F);
        }
        res
    }

    /// Column lines (bit set = pulled low) that select word `src` pulls
    /// down through the pressed keys.
    fn key_columns(&self, src: u16) -> u16 {
        let pressed = |i: usize| !self.rows[i] & 0x1FF;
        let mut rows = !src & 0x7FF;
        let mut cols = 0u16;
        loop {
            for i in 0..11 {
                if rows & (1 << i) != 0 {
                    cols |= pressed(i);
                }
            }
            if !self.ghosting {
                return cols;
            }
            // A pressed key on a low column pulls its own row low too.
            let more = (0..11)
                .filter(|&i| pressed(i) & cols != 0)
                .fold(rows, |r, i| r | 1 << i);
            if more == rows {
                return cols;
            }
            rows = more;
        }
    }

    /// Whether select word `src` reads the (mouse, joystick).
    fn port_selects(&self, src: u16) -> (bool, bool) {
        let a = src & (1 << 13) == 0;
        let b = src & (1 << 15) == 0;
        if self.mouse_on_a {
            (a, b)
        } else {
            (b, a)
        }
    }

    /// Clear the mouse nibble just read (on `INS A,BUS` with mouse selected).
    pub fn bus_read(&mut self, p1: u8, p2: u8) {
        let src = (p2 as u16) << 8 | p1 as u16;
        if self.port_selects(src).0 {
            let cnt = if src & (1 << 12) != 0 {
                &mut self.mouse_x
            } else {
                &mut self.mouse_y
            };
            if src & (1 << 11) != 0 {
                *cnt &= 0xF0;
            } else {
                *cnt &= 0x0F;
            }
        }
    }
}

/// US-layout key (and whether Shift is needed) for a typed character.
/// `'\n'` is Return, `'\x1b'` Escape, `'\t'` Tab, `'\x08'` Backspace.
pub fn char_key(c: char) -> Option<(Key, bool)> {
    use keys::*;
    const LETTERS: [Key; 26] = [
        A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z,
    ];
    const DIGITS: [Key; 10] = [N0, N1, N2, N3, N4, N5, N6, N7, N8, N9];
    Some(match c {
        'a'..='z' => (LETTERS[c as usize - 'a' as usize], false),
        'A'..='Z' => (LETTERS[c as usize - 'A' as usize], true),
        '0'..='9' => (DIGITS[c as usize - '0' as usize], false),
        ')' => (N0, true),
        '!' => (N1, true),
        '@' => (N2, true),
        '#' => (N3, true),
        '$' => (N4, true),
        '%' => (N5, true),
        '^' => (N6, true),
        '&' => (N7, true),
        '*' => (N8, true),
        '(' => (N9, true),
        ' ' => (SPACE, false),
        '\n' => (RETURN, false),
        '\t' => (TAB, false),
        '\x1b' => (ESC, false),
        '\x08' => (BACKSPACE, false),
        '-' => (MINUS, false),
        '_' => (MINUS, true),
        '=' => (EQUALS, false),
        '+' => (EQUALS, true),
        '[' => (LBRACKET, false),
        '{' => (LBRACKET, true),
        ']' => (RBRACKET, false),
        '}' => (RBRACKET, true),
        '\\' => (BACKSLASH, false),
        '|' => (BACKSLASH, true),
        ';' => (SEMICOLON, false),
        ':' => (SEMICOLON, true),
        '\'' => (QUOTE, false),
        '"' => (QUOTE, true),
        ',' => (COMMA, false),
        '<' => (COMMA, true),
        '.' => (PERIOD, false),
        '>' => (PERIOD, true),
        '/' => (SLASH, false),
        '?' => (SLASH, true),
        '`' => (GRAVE, false),
        '~' => (GRAVE, true),
        _ => return None,
    })
}

/// Types text into the matrix, one key per `2 * HOLD + 1` frames (press,
/// then release), for scripted/headless runs. Call [`Typer::frame`] once per
/// video frame.
#[derive(Default)]
pub struct Typer {
    queue: std::collections::VecDeque<(Key, bool)>,
    phase: u32,
}

impl Typer {
    const HOLD: u32 = 4;

    /// Queue `text`; characters without a key are skipped and returned.
    pub fn push(&mut self, text: &str) -> Vec<char> {
        let mut bad = Vec::new();
        for c in text.chars() {
            match char_key(c) {
                Some(k) => self.queue.push_back(k),
                None => bad.push(c),
            }
        }
        bad
    }

    pub fn busy(&self) -> bool {
        !self.queue.is_empty()
    }

    pub fn frame(&mut self, m: &mut KeyMatrix) {
        let Some(&(key, shift)) = self.queue.front() else {
            return;
        };
        // Shift goes down a frame before the key and up a frame after it,
        // so the keyboard MCU never sees the key unshifted.
        let p = self.phase;
        m.set(key, (1..=Self::HOLD).contains(&p));
        if shift {
            m.set(keys::LSHIFT, p <= Self::HOLD + 1);
        }
        self.phase += 1;
        if self.phase == 2 * Self::HOLD + 1 {
            self.phase = 0;
            self.queue.pop_front();
        }
    }
}

// Which port the mouse is in and the ghosting are settings.
state::state!(KeyMatrix {
    rows, mouse_x, mouse_y, mouse_left, mouse_right, joystick,
} skip {
    mouse_on_a, ghosting,
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joystick_scan_matches_rtl() {
        // mindset_kbd.sv: joystick on !src[13], active-low
        // [5:0] = B2, B1, Right, Left, Down, Up.
        let mut m = KeyMatrix::default();
        let sel = !(1u16 << 13);
        assert_eq!(m.scan(sel as u8, (sel >> 8) as u8), 0x1FF);
        m.joystick = joy::UP | joy::RIGHT | joy::B2;
        assert_eq!(m.scan(sel as u8, (sel >> 8) as u8), 0x1FF & !0b101001);
        // Not selected: no effect.
        assert_eq!(m.scan(0xFF, 0xFF), 0x1FF);
    }

    #[test]
    fn mouse_port_is_selectable() {
        // Select words the BIOS's keyboard MCU uses: port A = bit 13 low,
        // port B = bit 15 low; bit 12 high = X, bit 11 high = low nibble.
        let a_x_lo: u16 = !(1 << 13);
        let b_x_lo: u16 = !(1 << 15);
        let rd = |m: &KeyMatrix, sel: u16| m.scan(sel as u8, (sel >> 8) as u8) & 0x3F;
        let mut m = KeyMatrix::default();
        m.mouse_move(3, 2);
        // Default: mouse in B, idle joystick in A (all switch lines high).
        assert_eq!(rd(&m, b_x_lo), 0x30 | 3);
        assert_eq!(rd(&m, a_x_lo), 0x3F);
        m.mouse_on_a = true;
        assert_eq!(rd(&m, a_x_lo), 0x30 | 3);
        assert_eq!(rd(&m, b_x_lo), 0x3F);
        // Reading port A's nibble now clears the mouse counter.
        m.bus_read(a_x_lo as u8, (a_x_lo >> 8) as u8);
        assert_eq!(m.mouse_x, 0);
    }

    #[test]
    fn ghosting_completes_rectangles() {
        let row = |m: &KeyMatrix, r: u8| {
            let sel = !(1u16 << r);
            m.scan(sel as u8, (sel >> 8) as u8)
        };
        let mut m = KeyMatrix::default();
        // A (6,2), S (6,3) and W (4,2) held: row 4 also reads E (4,3).
        for k in [keys::A, keys::S, keys::W] {
            m.set(k, true);
        }
        assert_eq!(row(&m, 4), 0x1FF & !(1 << 2 | 1 << 3));
        // Chains go further: L (7,3) puts row 7 on column 3, so K (7,1)
        // shows on row 4 as well.
        m.set(keys::L, true);
        m.set(keys::K, true);
        assert_eq!(row(&m, 4), 0x1FF & !(1 << 1 | 1 << 2 | 1 << 3));
        // Not selecting anything reads nothing.
        assert_eq!(m.scan(0xFF, 0xFF), 0x1FF);
        // With diodes each row reads only its own keys.
        m.ghosting = false;
        assert_eq!(row(&m, 4), 0x1FF & !(1 << 2));
        // Keys that make no rectangle never ghost.
        let mut m = KeyMatrix::default();
        for k in [keys::A, keys::S, keys::N] {
            m.set(k, true);
        }
        assert_eq!(row(&m, 9), 0x1FF & !1);
    }

    #[test]
    fn typer_shifts_before_key() {
        let mut t = Typer::default();
        assert!(t.push(":é").contains(&'é'));
        let mut m = KeyMatrix::default();
        let shift_row =
            |m: &KeyMatrix| m.rows[keys::LSHIFT.row as usize] & (1 << keys::LSHIFT.col) == 0;
        let key_row =
            |m: &KeyMatrix| m.rows[keys::SEMICOLON.row as usize] & (1 << keys::SEMICOLON.col) == 0;
        t.frame(&mut m);
        assert!(shift_row(&m) && !key_row(&m));
        t.frame(&mut m);
        assert!(shift_row(&m) && key_row(&m));
        while t.busy() {
            t.frame(&mut m);
        }
        assert!(!shift_row(&m) && !key_row(&m));
    }
}

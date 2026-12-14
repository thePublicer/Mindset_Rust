//! Keyboard / mouse / joystick matrix scanned by the i8749 keyboard MCU
//! (MAME `keyscan()`, `rtl/mindset_kbd.sv`).
//!
//! The MCU drives a 16-bit select word {P2, P1}: bits 0..10 select key
//! rows (active low), bit 15 low selects the mouse (bit 12 = axis X/Y,
//! bit 11 = low/high nibble), bit 13 low selects the joystick. It reads
//! the 9-bit result on BUS (bits 7..0) and T1 (bit 8).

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
        let mut res = 0x1FFu16;
        for (i, row) in self.rows.iter().enumerate() {
            if src & (1 << i) == 0 {
                res &= row;
            }
        }
        if src & (1 << 15) == 0 {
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
        if src & (1 << 13) == 0 {
            res &= 0x1C0 | (!(self.joystick as u16) & 0x3F);
        }
        res
    }

    /// Clear the mouse nibble just read (on `INS A,BUS` with mouse selected).
    pub fn bus_read(&mut self, p1: u8, p2: u8) {
        let src = (p2 as u16) << 8 | p1 as u16;
        if src & (1 << 15) == 0 {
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

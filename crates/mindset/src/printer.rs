//! Optional printer module in Slot 3 (0x8140-0x817F, module ID 0x70): an
//! 8255 parallel port with buffers to a Centronics connector.
//!
//! Taken from both BIOSes' `INT 17h` and from a photo of the board (P8255A-5,
//! 74LS244, 74LS240): the registers are at `port[2:1]`, low byte lane only.
//! Port A is the data; port B the status in the PC's order (bit 7 BUSY,
//! 6 -ACK, 5 paper out, 4 selected, 3 -ERROR); port C the control lines, all
//! inverted on the way out, so 1 = active (bit 0 strobe, 2 reset, 3 select).
//! The BIOS looks in every slot, so the slot is our choice.
//!
//! Not modelled: the module's interrupt, which the BIOS leaves alone.

use crate::timing::TU_PER_SEC;

/// How long the printer takes for a byte, and the acknowledge pulse at the
/// end: short, and the paper never holds up a program.
const BUSY: u64 = TU_PER_SEC / 20_000;
const ACK: u64 = TU_PER_SEC / 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sent {
    Byte(u8),
    /// The reset line.
    Init,
}

pub struct Printer {
    pub enabled: bool,
    /// What went over the cable, for the printer.
    pub out: Vec<Sent>,
    mode: u8,
    a: u8,
    c: u8,
    busy_until: u64,
}

/// All ports are inputs after a reset.
const RESET_MODE: u8 = 0x9B;

impl Default for Printer {
    fn default() -> Self {
        Printer {
            enabled: false,
            out: Vec::new(),
            mode: RESET_MODE,
            a: 0,
            c: 0,
            busy_until: 0,
        }
    }
}

impl Printer {
    pub fn reset(&mut self) {
        self.mode = RESET_MODE;
        (self.a, self.c) = (0, 0);
    }

    fn status(&self, now: u64) -> u8 {
        let left = self.busy_until.saturating_sub(now);
        let busy = if left > 0 { 0x80 } else { 0 };
        let no_ack = if left > 0 && left <= ACK { 0 } else { 0x40 };
        busy | no_ack | 0x18
    }

    pub fn read(&self, now: u64, reg: u8, id_mode: bool) -> u8 {
        if !self.enabled {
            return 0;
        }
        if id_mode {
            return 0xF0; // bit 7 low would be an interrupt
        }
        match reg & 3 {
            0 if self.mode & 0x10 == 0 => self.a,
            1 if self.mode & 0x02 != 0 => self.status(now),
            2 => {
                let low = if self.mode & 0x01 != 0 { 0x0F } else { 0 };
                let high = if self.mode & 0x08 != 0 { 0xF0 } else { 0 };
                self.c | low | high
            }
            _ => 0xFF,
        }
    }

    pub fn write(&mut self, now: u64, reg: u8, v: u8, id_mode: bool) {
        // The BIOS writes FFh to every slot before it reads the ID.
        if !self.enabled || id_mode {
            return;
        }
        match reg & 3 {
            0 => self.a = v,
            1 => {}
            2 => self.control(now, v),
            _ if v & 0x80 != 0 => {
                self.mode = v;
                (self.a, self.c) = (0, 0);
            }
            _ => {
                let bit = 1 << (v >> 1 & 7);
                let c = if v & 1 != 0 {
                    self.c | bit
                } else {
                    self.c & !bit
                };
                self.control(now, c);
            }
        }
    }

    fn control(&mut self, now: u64, v: u8) {
        let rise = v & !self.c;
        self.c = v;
        if self.mode & 0x01 != 0 {
            return; // the low half is an input
        }
        if rise & 4 != 0 {
            self.out.push(Sent::Init);
        }
        if rise & 1 != 0 {
            let data = if self.mode & 0x10 == 0 { self.a } else { 0xFF };
            self.out.push(Sent::Byte(data));
            self.busy_until = now + BUSY;
        }
    }
}

// What was printed is on paper.
state::state!(Printer {
    mode, a, c, busy_until,
} skip {
    enabled, out,
});

#[cfg(test)]
mod tests {
    use super::*;

    fn fitted() -> Printer {
        Printer {
            enabled: true,
            ..Default::default()
        }
    }

    #[test]
    fn as_the_bios_uses_it() {
        let mut p = fitted();
        p.write(0, 0, 0xFF, true);
        assert_eq!(p.read(0, 0, true) & 0x7F, 0x70);
        p.write(0, 3, 0x82, false); // power-on
        for v in [0x1C, 0x18] {
            p.write(0, 2, v, false); // INT 17h AH=1
        }
        // INT 17h turns the status over with C8h: 90h is a ready printer.
        assert_eq!((p.read(0, 1, false) & 0xF8) ^ 0xC8, 0x90);
        p.write(0, 0, b'A', false);
        for v in [0x19, 0x18] {
            p.write(10, 2, v, false);
        }
        assert_eq!(p.out, [Sent::Init, Sent::Byte(b'A')]);
        assert_eq!(p.read(11, 1, false) & 0xC0, 0xC0);
        assert_eq!(p.read(10 + BUSY - 1, 1, false) & 0xC0, 0x80);
        assert_eq!(p.read(10 + BUSY, 1, false) & 0xC0, 0x40);
    }

    #[test]
    fn single_bits_and_empty_slot() {
        let mut p = fitted();
        p.write(0, 2, 0x01, false);
        assert!(p.out.is_empty(), "port C is an input after a reset");
        p.write(0, 3, 0x82, false);
        p.write(0, 0, 7, false);
        for v in [0x01, 0x00] {
            p.write(0, 3, v, false); // set and clear bit 0
        }
        assert_eq!(p.out, [Sent::Byte(7)]);
        assert_eq!((p.read(0, 0, false), p.read(0, 2, false)), (7, 0));
        let mut none = Printer::default();
        none.write(0, 3, 0x82, false);
        assert_eq!((none.read(0, 0, true), none.read(0, 1, false)), (0, 0));
    }
}

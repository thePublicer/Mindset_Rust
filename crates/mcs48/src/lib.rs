//! Intel MCS-48 (8048/8749) and UPI-41A (8041/8042) microcontroller core.
//!
//! Ported from `Mindset_MiSTer/rtl/mcs48_upi41.sv` (itself modelled on
//! MAME `mcs48.cpp`): 15 input clocks per machine cycle, exact 1/2-cycle
//! instruction timing, 2-cycle interrupt dispatch (0x003 external/IBF,
//! 0x007 timer), 8-bit timer with /32 prescaler or T1 falling-edge
//! counter, and the UPI-41 host data bus buffer interface.

/// Input clocks per machine cycle.
pub const CLOCKS_PER_CYCLE: u32 = 15;

/// Pins of the microcontroller, supplied by the surrounding machine.
pub trait Pins {
    fn p1_in(&mut self) -> u8 {
        0xFF
    }
    fn p2_in(&mut self) -> u8 {
        0xFF
    }
    /// BUS input; receives the current P1/P2 output latches (the Mindset
    /// keyboard MCU scans its matrix through them).
    fn bus_in(&mut self, _p1: u8, _p2: u8) -> u8 {
        0xFF
    }
    fn t0(&mut self) -> bool {
        false
    }
    fn t1(&mut self) -> bool {
        false
    }
    /// /INT pin as an active-high request (MCS-48 only).
    fn irq(&mut self) -> bool {
        false
    }
    fn p1_write(&mut self, _v: u8) {}
    fn p2_write(&mut self, _v: u8) {}
    /// Strobe after `INS A,BUS` (with the P1/P2 latches at that time).
    fn bus_read_strobe(&mut self, _p1: u8, _p2: u8) {}
}

/// No-connect pins.
pub struct NoPins;
impl Pins for NoPins {}

#[derive(Clone)]
pub struct Mcs48 {
    pub upi41: bool,
    pub rom: [u8; 2048],
    pub ram: [u8; 128],
    pub pc: u16,
    pub a: u8,
    cy: bool,
    ac: bool,
    f0: bool,
    bs: bool,
    sp: u8,
    pub f1: bool,
    a11: bool,
    pub p1: u8,
    pub p2: u8,
    pub bus: u8,
    timer: u8,
    prescaler: u8,
    timer_en: bool,
    counter_en: bool,
    t1_prev: bool,
    timer_flag: bool,
    timer_overflow: bool,
    xirq_en: bool,
    tirq_en: bool,
    in_irq: bool,
    // UPI-41 data bus buffer
    pub dbbi: u8,
    pub dbbo: u8,
    sts_hi: u8,
    pub ibf: bool,
    pub obf: bool,
    flags_en: bool,
    dma_en: bool,
    /// Machine cycles executed since reset.
    pub cycles: u64,
}

impl Mcs48 {
    pub fn new(upi41: bool) -> Self {
        let mut m = Mcs48 {
            upi41,
            rom: [0; 2048],
            ram: [0; 128],
            pc: 0,
            a: 0,
            cy: false,
            ac: false,
            f0: false,
            bs: false,
            sp: 0,
            f1: false,
            a11: false,
            p1: 0xFF,
            p2: 0xFF,
            bus: 0xFF,
            timer: 0,
            prescaler: 0,
            timer_en: false,
            counter_en: false,
            t1_prev: false,
            timer_flag: false,
            timer_overflow: false,
            xirq_en: false,
            tirq_en: false,
            in_irq: false,
            dbbi: 0,
            dbbo: 0xFF,
            sts_hi: 0,
            ibf: false,
            obf: false,
            flags_en: false,
            dma_en: false,
            cycles: 0,
        };
        m.reset();
        m
    }

    pub fn load_rom(&mut self, data: &[u8]) {
        let n = data.len().min(2048);
        self.rom[..n].copy_from_slice(&data[..n]);
    }

    /// Hardware reset. RAM contents are preserved (as on the real part).
    pub fn reset(&mut self) {
        self.pc = 0;
        self.a = 0;
        self.cy = false;
        self.ac = false;
        self.f0 = false;
        self.bs = false;
        self.sp = 0;
        self.f1 = false;
        self.a11 = false;
        self.p1 = 0xFF;
        self.p2 = 0xFF;
        self.bus = 0xFF;
        self.timer = 0;
        self.prescaler = 0;
        self.timer_en = false;
        self.counter_en = false;
        self.timer_flag = false;
        self.timer_overflow = false;
        self.xirq_en = false;
        self.tirq_en = false;
        self.in_irq = false;
        self.dbbi = 0;
        self.dbbo = 0xFF;
        self.sts_hi = 0;
        self.ibf = false;
        self.obf = false;
        self.flags_en = false;
        self.dma_en = false;
    }

    pub fn psw(&self) -> u8 {
        (self.cy as u8) << 7
            | (self.ac as u8) << 6
            | (self.f0 as u8) << 5
            | (self.bs as u8) << 4
            | 0x08
            | self.sp
    }

    fn set_psw(&mut self, v: u8) {
        self.cy = v & 0x80 != 0;
        self.ac = v & 0x40 != 0;
        self.f0 = v & 0x20 != 0;
        self.bs = v & 0x10 != 0;
        self.sp = v & 7;
    }

    /// P2 as seen on the pins (UPI-41 EN FLAGS overlays OBF/IBF on P24/P25).
    pub fn p2_pins(&self) -> u8 {
        let mut v = self.p2;
        if self.upi41 && self.flags_en {
            if !self.obf {
                v &= !0x10;
            }
            if self.ibf {
                v &= !0x20;
            }
        }
        v
    }

    // ------------------------------------------------------------------
    // UPI-41 host interface
    // ------------------------------------------------------------------

    /// Host read: A0=0 data (DBBOUT), A0=1 status.
    pub fn host_read(&mut self, a0: bool) -> u8 {
        if a0 {
            self.sts_hi << 4
                | (self.f1 as u8) << 3
                | (self.f0 as u8) << 2
                | (self.ibf as u8) << 1
                | self.obf as u8
        } else {
            self.obf = false;
            self.dbbo
        }
    }

    /// Host write: A0=0 data, A0=1 command (latched into F1).
    pub fn host_write(&mut self, a0: bool, v: u8) {
        self.dbbi = v;
        self.ibf = true;
        self.f1 = a0;
    }

    // ------------------------------------------------------------------
    // Execution
    // ------------------------------------------------------------------

    #[inline]
    fn reg(&self, n: u8) -> usize {
        (if self.bs { 24 } else { 0 }) + n as usize
    }

    #[inline]
    fn ri(&self, op: u8) -> usize {
        (self.ram[self.reg(op & 1)] & 0x7F) as usize
    }

    #[inline]
    fn pc_inc(&self, p: u16) -> u16 {
        let hi = if self.upi41 { 0 } else { p & 0x800 };
        hi | ((p + 1) & 0x7FF)
    }

    fn fetch(&mut self) -> u8 {
        let v = self.rom[(self.pc & 0x7FF) as usize];
        self.pc = self.pc_inc(self.pc);
        v
    }

    fn push_pc(&mut self) {
        let lo = 8 + 2 * self.sp as usize;
        self.ram[lo] = self.pc as u8;
        self.ram[lo + 1] = (self.psw() & 0xF0) | ((self.pc >> 8) as u8 & 0x0F);
        self.sp = (self.sp + 1) & 7;
    }

    fn pop_pc(&mut self, restore_psw: bool) {
        self.sp = self.sp.wrapping_sub(1) & 7;
        let lo = 8 + 2 * self.sp as usize;
        let hi = self.ram[lo + 1];
        self.pc = ((hi as u16 & 0x0F) << 8) | self.ram[lo] as u16;
        if restore_psw {
            self.cy = hi & 0x80 != 0;
            self.ac = hi & 0x40 != 0;
            self.f0 = hi & 0x20 != 0;
            self.bs = hi & 0x10 != 0;
        }
    }

    fn add(&mut self, v: u8, cin: bool) {
        let c = cin as u16;
        let sum = self.a as u16 + v as u16 + c;
        self.ac = (self.a & 0xF) as u16 + (v & 0xF) as u16 + c >= 0x10;
        self.cy = sum > 0xFF;
        self.a = sum as u8;
    }

    fn timer_cycle<P: Pins>(&mut self, pins: &mut P) {
        if self.timer_en {
            if self.prescaler == 31 {
                self.prescaler = 0;
                self.timer_inc();
            } else {
                self.prescaler += 1;
            }
        } else if self.counter_en {
            let t1 = pins.t1();
            if self.t1_prev && !t1 {
                self.timer_inc();
            }
            self.t1_prev = t1;
        }
    }

    fn timer_inc(&mut self) {
        if self.timer == 0xFF {
            self.timer_flag = true;
            if self.tirq_en {
                self.timer_overflow = true;
            }
        }
        self.timer = self.timer.wrapping_add(1);
    }

    /// Execute one instruction (or take an interrupt). Returns machine
    /// cycles (multiply by [`CLOCKS_PER_CYCLE`] for input clocks).
    pub fn step<P: Pins>(&mut self, pins: &mut P) -> u32 {
        let ext_req = if self.upi41 { self.ibf } else { pins.irq() };
        let n = if !self.in_irq && self.xirq_en && ext_req {
            self.take_irq(0x003);
            2
        } else if !self.in_irq && self.tirq_en && self.timer_overflow {
            self.timer_overflow = false;
            self.take_irq(0x007);
            2
        } else {
            self.exec(pins)
        };
        for _ in 0..n {
            self.timer_cycle(pins);
        }
        self.cycles += n as u64;
        n
    }

    fn take_irq(&mut self, vec: u16) {
        self.in_irq = true;
        self.push_pc();
        self.pc = vec;
    }

    fn jcc(&mut self, cond: bool) -> u32 {
        let page = self.pc & 0xF00;
        let a = self.fetch();
        if cond {
            self.pc = page | a as u16;
        }
        2
    }

    #[allow(clippy::cognitive_complexity)]
    fn exec<P: Pins>(&mut self, pins: &mut P) -> u32 {
        let op = self.fetch();
        let upi = self.upi41;
        match op {
            0x00 => 1,
            0x02 => {
                if upi {
                    self.dbbo = self.a;
                    self.obf = true;
                    1
                } else {
                    self.bus = self.a;
                    2
                }
            }
            0x03 => {
                let v = self.fetch();
                self.add(v, false);
                2
            }
            0x04 | 0x24 | 0x44 | 0x64 | 0x84 | 0xA4 | 0xC4 | 0xE4 => {
                let lo = self.fetch() as u16;
                let a11 = if self.a11 && !self.in_irq && !upi {
                    0x800
                } else {
                    0
                };
                self.pc = a11 | ((op as u16 & 0xE0) << 3) | lo;
                2
            }
            0x05 => {
                self.xirq_en = true;
                1
            }
            0x07 => {
                self.a = self.a.wrapping_sub(1);
                1
            }
            0x08 => {
                if upi {
                    1
                } else {
                    self.a = pins.bus_in(self.p1, self.p2);
                    pins.bus_read_strobe(self.p1, self.p2);
                    2
                }
            }
            0x09 => {
                self.a = pins.p1_in() & self.p1;
                2
            }
            0x0A => {
                let mut p2in = pins.p2_in();
                if upi && self.flags_en {
                    if !self.obf {
                        p2in &= !0x10;
                    }
                    if self.ibf {
                        p2in &= !0x20;
                    }
                }
                self.a = p2in & self.p2;
                2
            }
            0x0C..=0x0F | 0x3C..=0x3F | 0x8C..=0x8F | 0x9C..=0x9F => 2, // 8243 expander: unused
            0x10 | 0x11 => {
                let p = self.ri(op);
                self.ram[p] = self.ram[p].wrapping_add(1);
                1
            }
            0x12 | 0x32 | 0x52 | 0x72 | 0x92 | 0xB2 | 0xD2 | 0xF2 => {
                let bit = op >> 5;
                self.jcc(self.a & (1 << bit) != 0)
            }
            0x13 => {
                let v = self.fetch();
                let c = self.cy;
                self.add(v, c);
                2
            }
            0x14 | 0x34 | 0x54 | 0x74 | 0x94 | 0xB4 | 0xD4 | 0xF4 => {
                let lo = self.fetch() as u16;
                self.push_pc();
                let a11 = if self.a11 && !self.in_irq && !upi {
                    0x800
                } else {
                    0
                };
                self.pc = a11 | ((op as u16 & 0xE0) << 3) | lo;
                2
            }
            0x15 => {
                self.xirq_en = false;
                1
            }
            0x16 => {
                let f = self.timer_flag;
                self.timer_flag = false;
                self.jcc(f)
            }
            0x17 => {
                self.a = self.a.wrapping_add(1);
                1
            }
            0x18..=0x1F => {
                let r = self.reg(op & 7);
                self.ram[r] = self.ram[r].wrapping_add(1);
                1
            }
            0x20 | 0x21 => {
                let p = self.ri(op);
                std::mem::swap(&mut self.a, &mut self.ram[p]);
                1
            }
            0x22 => {
                if upi {
                    self.a = self.dbbi;
                    self.ibf = false;
                }
                1
            }
            0x23 => {
                self.a = self.fetch();
                2
            }
            0x25 => {
                self.tirq_en = true;
                1
            }
            0x26 => {
                let t0 = pins.t0();
                self.jcc(!t0)
            }
            0x27 => {
                self.a = 0;
                1
            }
            0x28..=0x2F => {
                let r = self.reg(op & 7);
                std::mem::swap(&mut self.a, &mut self.ram[r]);
                1
            }
            0x30 | 0x31 => {
                let p = self.ri(op);
                let m = self.ram[p];
                self.ram[p] = (m & 0xF0) | (self.a & 0x0F);
                self.a = (self.a & 0xF0) | (m & 0x0F);
                1
            }
            0x35 => {
                self.tirq_en = false;
                self.timer_overflow = false;
                1
            }
            0x36 => {
                let t0 = pins.t0();
                self.jcc(t0)
            }
            0x37 => {
                self.a = !self.a;
                1
            }
            0x39 => {
                self.p1 = self.a;
                pins.p1_write(self.p1);
                2
            }
            0x3A => {
                self.p2 = self.a;
                pins.p2_write(self.p2);
                2
            }
            0x40 | 0x41 => {
                self.a |= self.ram[self.ri(op)];
                1
            }
            0x42 => {
                self.a = self.timer;
                1
            }
            0x43 => {
                self.a |= self.fetch();
                2
            }
            0x45 => {
                if !self.counter_en {
                    self.t1_prev = pins.t1();
                }
                self.timer_en = false;
                self.counter_en = true;
                1
            }
            0x46 => {
                let t1 = pins.t1();
                self.jcc(!t1)
            }
            0x47 => {
                self.a = self.a.rotate_left(4);
                1
            }
            0x48..=0x4F => {
                self.a |= self.ram[self.reg(op & 7)];
                1
            }
            0x50 | 0x51 => {
                self.a &= self.ram[self.ri(op)];
                1
            }
            0x53 => {
                self.a &= self.fetch();
                2
            }
            0x55 => {
                self.timer_en = true;
                self.counter_en = false;
                self.prescaler = 0;
                1
            }
            0x56 => {
                let t1 = pins.t1();
                self.jcc(t1)
            }
            0x57 => {
                let mut a = self.a;
                let mut c = self.cy;
                if a & 0x0F > 9 || self.ac {
                    if a > 0xF9 {
                        c = true;
                    }
                    a = a.wrapping_add(0x06);
                }
                if a >> 4 > 9 || c {
                    a = a.wrapping_add(0x60);
                    c = true;
                }
                self.a = a;
                self.cy = c;
                1
            }
            0x58..=0x5F => {
                self.a &= self.ram[self.reg(op & 7)];
                1
            }
            0x60 | 0x61 => {
                let v = self.ram[self.ri(op)];
                self.add(v, false);
                1
            }
            0x62 => {
                self.timer = self.a;
                1
            }
            0x65 => {
                self.timer_en = false;
                self.counter_en = false;
                1
            }
            0x67 => {
                let c = self.a & 1 != 0;
                self.a = (self.a >> 1) | ((self.cy as u8) << 7);
                self.cy = c;
                1
            }
            0x68..=0x6F => {
                let v = self.ram[self.reg(op & 7)];
                self.add(v, false);
                1
            }
            0x70 | 0x71 => {
                let v = self.ram[self.ri(op)];
                let c = self.cy;
                self.add(v, c);
                1
            }
            0x75 => 1, // ENT0 CLK
            0x76 => {
                let f1 = self.f1;
                self.jcc(f1)
            }
            0x77 => {
                self.a = self.a.rotate_right(1);
                1
            }
            0x78..=0x7F => {
                let v = self.ram[self.reg(op & 7)];
                let c = self.cy;
                self.add(v, c);
                1
            }
            0x80 | 0x81 => {
                if upi {
                    1
                } else {
                    self.a = 0xFF; // MOVX: no external RAM fitted
                    2
                }
            }
            0x83 => {
                self.pop_pc(false);
                2
            }
            0x85 => {
                self.f0 = false;
                1
            }
            0x86 => {
                let c = if upi { self.obf } else { pins.irq() };
                self.jcc(c)
            }
            0x88 => {
                if upi {
                    1
                } else {
                    let v = self.fetch();
                    self.bus = pins.bus_in(self.p1, self.p2) | v;
                    2
                }
            }
            0x89 => {
                self.p1 |= self.fetch();
                pins.p1_write(self.p1);
                2
            }
            0x8A => {
                self.p2 |= self.fetch();
                pins.p2_write(self.p2);
                2
            }
            0x90 => {
                if upi {
                    self.sts_hi = self.a >> 4;
                    1
                } else {
                    2
                }
            }
            0x91 => {
                if upi {
                    1
                } else {
                    2
                }
            }
            0x93 => {
                self.pop_pc(true);
                self.in_irq = false;
                2
            }
            0x95 => {
                self.f0 = !self.f0;
                1
            }
            0x96 => self.jcc(self.a != 0),
            0x97 => {
                self.cy = false;
                1
            }
            0x98 => {
                if upi {
                    1
                } else {
                    let v = self.fetch();
                    self.bus = pins.bus_in(self.p1, self.p2) & v;
                    2
                }
            }
            0x99 => {
                self.p1 &= self.fetch();
                pins.p1_write(self.p1);
                2
            }
            0x9A => {
                self.p2 &= self.fetch();
                pins.p2_write(self.p2);
                2
            }
            0xA0 | 0xA1 => {
                let p = self.ri(op);
                self.ram[p] = self.a;
                1
            }
            0xA3 => {
                let addr = (self.pc & 0x700) | self.a as u16;
                self.a = self.rom[addr as usize];
                2
            }
            0xA5 => {
                self.f1 = false;
                1
            }
            0xA7 => {
                self.cy = !self.cy;
                1
            }
            0xA8..=0xAF => {
                let r = self.reg(op & 7);
                self.ram[r] = self.a;
                1
            }
            0xB0 | 0xB1 => {
                let p = self.ri(op);
                self.ram[p] = self.fetch();
                2
            }
            0xB3 => {
                let addr = (self.pc & 0x700) | self.a as u16;
                let lo = self.rom[addr as usize];
                self.pc = (self.pc & 0xF00) | lo as u16;
                2
            }
            0xB5 => {
                self.f1 = !self.f1;
                1
            }
            0xB6 => {
                let f0 = self.f0;
                self.jcc(f0)
            }
            0xB8..=0xBF => {
                let r = self.reg(op & 7);
                self.ram[r] = self.fetch();
                2
            }
            0xC5 => {
                self.bs = false;
                1
            }
            0xC6 => self.jcc(self.a == 0),
            0xC7 => {
                self.a = self.psw();
                1
            }
            0xC8..=0xCF => {
                let r = self.reg(op & 7);
                self.ram[r] = self.ram[r].wrapping_sub(1);
                1
            }
            0xD0 | 0xD1 => {
                self.a ^= self.ram[self.ri(op)];
                1
            }
            0xD3 => {
                self.a ^= self.fetch();
                2
            }
            0xD5 => {
                self.bs = true;
                1
            }
            0xD6 => {
                if upi {
                    let ibf = self.ibf;
                    self.jcc(!ibf)
                } else {
                    1
                }
            }
            0xD7 => {
                self.set_psw(self.a);
                1
            }
            0xD8..=0xDF => {
                self.a ^= self.ram[self.reg(op & 7)];
                1
            }
            0xE3 => {
                self.a = self.rom[0x300 | self.a as usize];
                2
            }
            0xE5 => {
                if upi {
                    self.dma_en = true;
                } else {
                    self.a11 = false;
                }
                1
            }
            0xE6 => self.jcc(!self.cy),
            0xE7 => {
                self.a = self.a.rotate_left(1);
                1
            }
            0xE8..=0xEF => {
                let r = self.reg(op & 7);
                self.ram[r] = self.ram[r].wrapping_sub(1);
                let nz = self.ram[r] != 0;
                self.jcc(nz)
            }
            0xF0 | 0xF1 => {
                self.a = self.ram[self.ri(op)];
                1
            }
            0xF5 => {
                if upi {
                    self.flags_en = true;
                } else {
                    self.a11 = true;
                }
                1
            }
            0xF6 => self.jcc(self.cy),
            0xF7 => {
                let c = self.a & 0x80 != 0;
                self.a = (self.a << 1) | self.cy as u8;
                self.cy = c;
                1
            }
            0xF8..=0xFF => {
                self.a = self.ram[self.reg(op & 7)];
                1
            }
            // Illegal opcodes execute as 1-cycle no-ops.
            _ => 1,
        }
    }
}

state::state!(Mcs48 {
    upi41, ram, pc, a, cy, ac, f0, bs, sp, f1, a11, p1, p2, bus, timer,
    prescaler, timer_en, counter_en, t1_prev, timer_flag, timer_overflow,
    xirq_en, tirq_en, in_irq, dbbi, dbbo, sts_hi, ibf, obf, flags_en, dma_en,
    cycles,
} skip {
    rom,
});

#[cfg(test)]
mod tests {
    use super::*;

    fn cpu(code: &[u8], upi: bool) -> Mcs48 {
        let mut m = Mcs48::new(upi);
        m.load_rom(code);
        m
    }

    #[test]
    fn add_da_and_cycles() {
        // MOV A,#0x19 ; ADD A,#0x28 ; DA A
        let mut m = cpu(&[0x23, 0x19, 0x03, 0x28, 0x57], false);
        let mut c = 0;
        for _ in 0..3 {
            c += m.step(&mut NoPins);
        }
        assert_eq!(m.a, 0x47);
        assert_eq!(c, 5);
    }

    #[test]
    fn call_ret_and_djnz() {
        // 000: MOV R2,#3 ; CALL 010 ; JMP 004(self)
        // 010: INC A ; DJNZ R2,010 ; RET
        let mut rom = vec![0u8; 0x20];
        rom[..6].copy_from_slice(&[0xBA, 0x03, 0x14, 0x10, 0x04, 0x04]);
        rom[0x10..0x14].copy_from_slice(&[0x17, 0xEA, 0x10, 0x83]);
        let mut m = cpu(&rom, false);
        for _ in 0..10 {
            m.step(&mut NoPins);
        }
        assert_eq!(m.a, 3);
        assert_eq!(m.pc, 4);
    }

    #[test]
    fn upi41_host_handshake_and_ibf_irq() {
        // 000: EN I ; JMP 001 (spin)   003: IN A,DBB ; OUT DBB,A ; RETR
        let mut rom = vec![0u8; 0x10];
        rom[..3].copy_from_slice(&[0x05, 0x04, 0x01]);
        rom[3..6].copy_from_slice(&[0x22, 0x02, 0x93]);
        let mut m = cpu(&rom, true);
        m.step(&mut NoPins);
        m.host_write(true, 0x5A);
        assert_eq!(m.host_read(true) & 0x0A, 0x0A, "IBF + F1(command)");
        for _ in 0..5 {
            m.step(&mut NoPins);
        }
        assert_eq!(m.host_read(true) & 3, 1, "OBF set, IBF clear");
        assert_eq!(m.host_read(false), 0x5A);
        assert_eq!(m.host_read(true) & 1, 0);
    }

    #[test]
    fn timer_overflow_interrupt() {
        // 000: MOV A,#0xFF ; MOV T,A ; EN TCNTI ; STRT T ; JMP 006 ...   007: RETR
        let mut rom = vec![0u8; 0x10];
        rom[..8].copy_from_slice(&[0x23, 0xFF, 0x62, 0x25, 0x55, 0x00, 0x04, 0x05]);
        rom[7] = 0x93;
        rom[5] = 0x04; // JMP 005
        rom[6] = 0x05;
        let mut m = cpu(&rom, false);
        let mut cycles = 0;
        while m.pc != 7 && cycles < 200 {
            cycles += m.step(&mut NoPins);
        }
        assert_eq!(m.pc, 7);
        assert!(cycles >= 32);
    }
}

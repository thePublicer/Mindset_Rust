//! Optional Slot 1 RS-232 module (0x80C0-0x80FF, module ID 0x73): an
//! INS8250-compatible UART, ported from `Mindset_MiSTer/rtl/mindset_rs232.sv`.
//!
//! Registers are at `port[3:1]`, low byte lane only. The UART runs from
//! CLKOUT / 4 = 1.5 MHz, so `baud = 1.5 MHz / (16 * divisor)`. Its IRQ is
//! OR-ed into 80186 INT0.
//!
//! The far end of the cable follows the MiSTer simulator's bridge: nothing
//! connected (RXD idle, CTS/DSR low), a wire loopback plug (TXD->RXD,
//! RTS->CTS, DTR->DSR), or a host byte stream (bytes go on the wire as
//! 8N1 frames at the host baud rate and CTS/DSR follow the connection).

use std::collections::VecDeque;

use crate::timing::TU_PER_SEC;

/// One 1.5 MHz UART clock.
const TU_CE: u64 = 4 * crate::timing::TU_CPU;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Link {
    /// Module fitted, nothing plugged in.
    #[default]
    None,
    /// Wire loopback plug.
    Loopback,
    /// Host byte stream (TCP bridge etc.); see [`Rs232::host_in`].
    Host,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Ser {
    #[default]
    Idle,
    Start,
    Data,
    Parity,
    Stop,
}

/// Host-side wire driver/decoder (the far end of the cable).
#[derive(Default)]
struct Wire {
    bit: u64, // TU per bit at the host baud rate
    // host -> UART
    rx_frame: u16, // remaining bits, LSB first (start..stop)
    rx_bits: u8,
    rx_next: u64, // when the next bit goes on the line
    rx_level: bool,
    // UART -> host
    tx_busy: bool,
    tx_sample: u64,
    tx_idx: u8,
    tx_shift: u8,
}

pub struct Rs232 {
    pub enabled: bool,
    pub link: Link,
    /// Host side: a client is connected (drives CTS/DSR in `Link::Host`).
    pub connected: bool,
    /// Bytes from the host waiting to be sent to the Mindset.
    pub host_in: VecDeque<u8>,
    /// Bytes the Mindset sent, for the host.
    pub host_out: Vec<u8>,

    rbr: u8,
    thr: u8,
    dll: u8,
    dlm: u8,
    ier: u8,
    lcr: u8,
    mcr: u8,
    scr: u8,
    dr: bool,
    oe: bool,
    pe: bool,
    fe: bool,
    bi: bool,
    thre: bool,
    temt: bool,
    thre_pend: bool,
    dcts: bool,
    ddsr: bool,
    teri: bool,
    ddcd: bool,
    prev: [bool; 4], // cts, dsr, ri, dcd

    tx_state: Ser,
    tx_tick: u8,
    tx_idx: u8,
    tx_shift: u8,
    tx_par: bool,
    tx_line: bool,

    rx_state: Ser,
    rx_tick: u8,
    rx_idx: u8,
    rx_shift: u8,
    rx_par: bool,
    rx_prev: bool,

    /// Time of the next baud x16 tick.
    next_tick: u64,
    wire: Wire,
}

impl Default for Rs232 {
    fn default() -> Self {
        let mut r = Rs232 {
            enabled: false,
            link: Link::None,
            connected: false,
            host_in: VecDeque::new(),
            host_out: Vec::new(),
            rbr: 0,
            thr: 0,
            dll: 0,
            dlm: 0,
            ier: 0,
            lcr: 0,
            mcr: 0,
            scr: 0,
            dr: false,
            oe: false,
            pe: false,
            fe: false,
            bi: false,
            thre: false,
            temt: false,
            thre_pend: false,
            dcts: false,
            ddsr: false,
            teri: false,
            ddcd: false,
            prev: [false; 4],
            tx_state: Ser::Idle,
            tx_tick: 0,
            tx_idx: 0,
            tx_shift: 0,
            tx_par: false,
            tx_line: true,
            rx_state: Ser::Idle,
            rx_tick: 0,
            rx_idx: 0,
            rx_shift: 0,
            rx_par: false,
            rx_prev: true,
            next_tick: 0,
            wire: Wire::default(),
        };
        r.set_host_baud(9600);
        r.reset(0);
        r
    }
}

impl Rs232 {
    /// CPU reset (the host link and its queues are kept).
    pub fn reset(&mut self, now: u64) {
        self.rbr = 0;
        self.thr = 0;
        self.dll = 1;
        self.dlm = 0;
        self.ier = 0;
        self.lcr = 0x03;
        self.mcr = 0;
        self.scr = 0;
        self.dr = false;
        self.oe = false;
        self.pe = false;
        self.fe = false;
        self.bi = false;
        self.thre = true;
        self.temt = true;
        self.thre_pend = true;
        self.dcts = false;
        self.ddsr = false;
        self.teri = false;
        self.ddcd = false;
        self.prev = [false; 4];
        self.tx_state = Ser::Idle;
        self.tx_tick = 0;
        self.tx_idx = 0;
        self.tx_shift = 0;
        self.tx_par = false;
        self.tx_line = true;
        self.rx_state = Ser::Idle;
        self.rx_tick = 0;
        self.rx_idx = 0;
        self.rx_shift = 0;
        self.rx_par = false;
        self.rx_prev = true;
        // baud_cnt resets to 1: the first tick is on the first 1.5 MHz edge.
        self.next_tick = (now / TU_CE + 1) * TU_CE;
        self.update_msr();
    }

    /// Baud rate of the host end of the cable (`Link::Host`), 8N1.
    pub fn set_host_baud(&mut self, baud: u32) {
        self.wire.bit = TU_PER_SEC / baud.max(1) as u64;
    }

    // ------------------------------------------------------------------
    // Lines
    // ------------------------------------------------------------------

    fn lp(&self) -> bool {
        self.mcr & 0x10 != 0
    }

    fn tx_internal(&self) -> bool {
        self.lcr & 0x40 == 0 && self.tx_line
    }

    /// TXD pin (marking while in internal loopback).
    fn txd(&self) -> bool {
        self.lp() || self.tx_internal()
    }

    fn rts(&self) -> bool {
        !self.lp() && self.mcr & 2 != 0
    }

    fn dtr(&self) -> bool {
        !self.lp() && self.mcr & 1 != 0
    }

    /// External CTS/DSR inputs.
    fn ext_cts_dsr(&self) -> (bool, bool) {
        match self.link {
            Link::None => (false, false),
            Link::Loopback => (self.rts(), self.dtr()),
            Link::Host => (self.connected, self.connected),
        }
    }

    fn rxd(&self) -> bool {
        match self.link {
            Link::None => true,
            Link::Loopback => self.txd(),
            Link::Host => self.wire.rx_level || self.wire.rx_bits == 0,
        }
    }

    /// cts, dsr, ri, dcd as the UART sees them.
    fn modem_in(&self) -> [bool; 4] {
        if self.lp() {
            let m = self.mcr;
            [m & 2 != 0, m & 1 != 0, m & 4 != 0, m & 8 != 0]
        } else {
            let (c, d) = self.ext_cts_dsr();
            [c, d, false, false]
        }
    }

    fn rx_in(&self) -> bool {
        if self.lp() {
            self.tx_internal()
        } else {
            self.rxd()
        }
    }

    /// Modem-status delta bits (the RTL samples them every clock; the
    /// inputs only change on register writes and link changes).
    pub fn update_msr(&mut self) {
        let m = self.modem_in();
        let p = self.prev;
        self.dcts |= m[0] != p[0];
        self.ddsr |= m[1] != p[1];
        self.teri |= p[2] && !m[2];
        self.ddcd |= m[3] != p[3];
        self.prev = m;
    }

    // ------------------------------------------------------------------
    // Interrupts
    // ------------------------------------------------------------------

    fn iir(&self) -> u8 {
        let ier = self.ier;
        if ier & 4 != 0 && (self.oe || self.pe || self.fe || self.bi) {
            0x06
        } else if ier & 1 != 0 && self.dr {
            0x04
        } else if ier & 2 != 0 && self.thre_pend {
            0x02
        } else if ier & 8 != 0 && (self.dcts || self.ddsr || self.teri || self.ddcd) {
            0x00
        } else {
            0x01
        }
    }

    /// UART interrupt (to INT0).
    pub fn irq(&self) -> bool {
        self.enabled && self.iir() & 1 == 0
    }

    // ------------------------------------------------------------------
    // Host bus
    // ------------------------------------------------------------------

    fn reg(&self, r: u8) -> u8 {
        let dlab = self.lcr & 0x80 != 0;
        match r & 7 {
            0 => {
                if dlab {
                    self.dll
                } else {
                    self.rbr
                }
            }
            1 => {
                if dlab {
                    self.dlm
                } else {
                    self.ier
                }
            }
            2 => self.iir(),
            3 => self.lcr,
            4 => self.mcr,
            5 => {
                (self.temt as u8) << 6
                    | (self.thre as u8) << 5
                    | (self.bi as u8) << 4
                    | (self.fe as u8) << 3
                    | (self.pe as u8) << 2
                    | (self.oe as u8) << 1
                    | self.dr as u8
            }
            6 => {
                let m = self.modem_in();
                (m[3] as u8) << 7
                    | (m[2] as u8) << 6
                    | (m[1] as u8) << 5
                    | (m[0] as u8) << 4
                    | (self.ddcd as u8) << 3
                    | (self.teri as u8) << 2
                    | (self.ddsr as u8) << 1
                    | self.dcts as u8
            }
            _ => self.scr,
        }
    }

    /// Read without side effects (high-lane reads, which do not strobe).
    pub fn peek(&self, r: u8, module_id: bool) -> u8 {
        if !self.enabled {
            0
        } else if module_id {
            0x73 | if self.irq() { 0x80 } else { 0 }
        } else {
            self.reg(r)
        }
    }

    /// Low-lane read at time `now` (register `port[3:1]`).
    pub fn read(&mut self, now: u64, r: u8, module_id: bool) -> u8 {
        self.run_until(now);
        let v = self.peek(r, module_id);
        if self.enabled && !module_id {
            match r & 7 {
                0 if self.lcr & 0x80 == 0 => self.dr = false,
                2 if v == 0x02 => self.thre_pend = false,
                5 => {
                    self.oe = false;
                    self.pe = false;
                    self.fe = false;
                    self.bi = false;
                }
                6 => {
                    self.dcts = false;
                    self.ddsr = false;
                    self.teri = false;
                    self.ddcd = false;
                }
                _ => {}
            }
        }
        v
    }

    /// Low-lane write at time `now`.
    pub fn write(&mut self, now: u64, r: u8, v: u8, module_id: bool) {
        self.run_until(now);
        if !self.enabled || module_id {
            return;
        }
        let dlab = self.lcr & 0x80 != 0;
        match r & 7 {
            0 if dlab => self.dll = v,
            0 => {
                self.thr = v;
                self.thre = false;
                self.temt = false;
                self.thre_pend = false;
            }
            1 if dlab => self.dlm = v,
            1 => {
                self.ier = v & 0x0F;
                if v & 2 != 0 && self.thre {
                    self.thre_pend = true;
                }
            }
            3 => self.lcr = v,
            4 => self.mcr = v & 0x1F,
            7 => self.scr = v,
            _ => {}
        }
        self.update_msr();
    }

    // ------------------------------------------------------------------
    // Time
    // ------------------------------------------------------------------

    fn period(&self) -> u64 {
        let div = (self.dlm as u64) << 8 | self.dll as u64;
        div.max(1) * TU_CE
    }

    /// Nothing can change until the next host byte or register access.
    fn quiet(&self) -> bool {
        self.tx_state == Ser::Idle
            && self.thre
            && self.temt
            && self.rx_state == Ser::Idle
            && self.rx_prev == self.rx_in()
            && (self.link != Link::Host
                || (self.wire.rx_bits == 0 && self.host_in.is_empty() && !self.wire.tx_busy))
    }

    /// Advance the UART and the host end of the cable to `t`.
    pub fn run_until(&mut self, t: u64) {
        if !self.enabled {
            return;
        }
        while self.next_tick <= t {
            if self.quiet() {
                let p = self.period();
                let n = (t - self.next_tick) / p + 1;
                self.next_tick += n * p;
                // Keep the host's next bit aligned to its own clock.
                if self.wire.rx_next < self.next_tick {
                    self.wire.rx_next = self.next_tick;
                }
                break;
            }
            let now = self.next_tick;
            self.wire_until(now);
            self.tick();
            self.next_tick += self.period();
        }
    }

    /// Host end of the cable: drive RXD and decode TXD up to `now`.
    fn wire_until(&mut self, now: u64) {
        if self.link != Link::Host {
            return;
        }
        let w = &mut self.wire;
        // host -> UART: shift out queued bytes at the host baud rate.
        while w.rx_next <= now {
            if w.rx_bits == 0 {
                let Some(b) = self.host_in.pop_front() else {
                    w.rx_next = now + 1;
                    break;
                };
                w.rx_frame = (b as u16) << 1 | 0x200; // start, 8 data, stop
                w.rx_bits = 10;
            }
            w.rx_level = w.rx_frame & 1 != 0;
            w.rx_frame >>= 1;
            w.rx_bits -= 1;
            w.rx_next += w.bit;
        }
        // UART -> host: TXD has held its level since the last tick.
        let level = self.lcr & 0x40 == 0 && self.tx_line || self.mcr & 0x10 != 0;
        let w = &mut self.wire;
        if w.tx_busy {
            while w.tx_sample <= now {
                if w.tx_idx < 8 {
                    w.tx_shift |= (level as u8) << w.tx_idx;
                    w.tx_idx += 1;
                    w.tx_sample += w.bit;
                } else {
                    // stop bit
                    self.host_out.push(w.tx_shift);
                    w.tx_busy = false;
                    break;
                }
            }
        }
    }

    /// Start-bit detection happens on the tick the line goes low.
    fn host_tx_edge(&mut self, now: u64) {
        if self.link == Link::Host && !self.wire.tx_busy && !self.txd() {
            let w = &mut self.wire;
            w.tx_busy = true;
            w.tx_idx = 0;
            w.tx_shift = 0;
            // first data bit sampled 1.5 bits after the start edge
            w.tx_sample = now + w.bit + w.bit / 2;
        }
    }

    /// One baud x16 tick (`baud16_tick`).
    fn tick(&mut self) {
        // The RTL updates TX and RX on the same edge, so the receiver sees
        // the line as it was before this tick.
        let rx_in = self.rx_in();
        let wls_last = 4 + (self.lcr & 3);
        let odd = self.lcr & 0x10 == 0;
        match self.tx_state {
            Ser::Idle => {
                self.tx_line = true;
                if !self.thre {
                    self.tx_load(odd);
                } else {
                    self.temt = true;
                }
            }
            Ser::Start => {
                if self.tx_tick == 15 {
                    self.tx_tick = 0;
                    self.tx_shift_out();
                    self.tx_state = Ser::Data;
                } else {
                    self.tx_tick += 1;
                }
            }
            Ser::Data => {
                if self.tx_tick == 15 {
                    self.tx_tick = 0;
                    if self.tx_idx == wls_last {
                        if self.lcr & 8 != 0 {
                            self.tx_line = if self.lcr & 0x20 != 0 {
                                odd
                            } else {
                                self.tx_par
                            };
                            self.tx_state = Ser::Parity;
                        } else {
                            self.tx_line = true;
                            self.tx_state = Ser::Stop;
                        }
                    } else {
                        self.tx_idx += 1;
                        self.tx_shift_out();
                    }
                } else {
                    self.tx_tick += 1;
                }
            }
            Ser::Parity => {
                if self.tx_tick == 15 {
                    self.tx_tick = 0;
                    self.tx_line = true;
                    self.tx_state = Ser::Stop;
                } else {
                    self.tx_tick += 1;
                }
            }
            Ser::Stop => {
                if self.tx_tick == 15 {
                    self.tx_tick = 0;
                    if !self.thre {
                        self.tx_load(odd);
                    } else {
                        self.temt = true;
                        self.tx_state = Ser::Idle;
                    }
                } else {
                    self.tx_tick += 1;
                }
            }
        }
        let now = self.next_tick;
        self.host_tx_edge(now);

        // Receiver.
        let prev = self.rx_prev;
        self.rx_prev = rx_in;
        match self.rx_state {
            Ser::Idle => {
                if prev && !rx_in {
                    self.rx_tick = 0;
                    self.rx_state = Ser::Start;
                }
            }
            Ser::Start => {
                if self.rx_tick == 7 {
                    if !rx_in {
                        self.rx_tick = 0;
                        self.rx_idx = 0;
                        self.rx_shift = 0;
                        self.rx_par = odd;
                        self.rx_state = Ser::Data;
                    } else {
                        self.rx_state = Ser::Idle;
                    }
                } else {
                    self.rx_tick += 1;
                }
            }
            Ser::Data => {
                if self.rx_tick == 15 {
                    if rx_in {
                        self.rx_shift |= 1 << self.rx_idx;
                    }
                    self.rx_par ^= rx_in;
                    self.rx_tick = 0;
                    if self.rx_idx == wls_last {
                        self.rx_state = if self.lcr & 8 != 0 {
                            Ser::Parity
                        } else {
                            Ser::Stop
                        };
                    } else {
                        self.rx_idx += 1;
                    }
                } else {
                    self.rx_tick += 1;
                }
            }
            Ser::Parity => {
                if self.rx_tick == 15 {
                    let exp = if self.lcr & 0x20 != 0 {
                        odd
                    } else {
                        self.rx_par
                    };
                    if rx_in != exp {
                        self.pe = true;
                    }
                    self.rx_tick = 0;
                    self.rx_state = Ser::Stop;
                } else {
                    self.rx_tick += 1;
                }
            }
            Ser::Stop => {
                if self.rx_tick == 15 {
                    self.rbr = self.rx_shift;
                    if self.dr {
                        self.oe = true;
                    }
                    self.dr = true;
                    if !rx_in {
                        if self.rx_shift == 0 {
                            self.bi = true;
                        } else {
                            self.fe = true;
                        }
                    }
                    self.rx_state = Ser::Idle;
                } else {
                    self.rx_tick += 1;
                }
            }
        }
        self.update_msr();
    }

    fn tx_load(&mut self, odd: bool) {
        self.tx_shift = self.thr;
        self.thre = true;
        self.thre_pend = true;
        self.tx_line = false;
        self.tx_tick = 0;
        self.tx_idx = 0;
        self.tx_par = odd;
        self.tx_state = Ser::Start;
    }

    fn tx_shift_out(&mut self) {
        let b = self.tx_shift & 1 != 0;
        self.tx_line = b;
        self.tx_par ^= b;
        self.tx_shift >>= 1;
    }
}

state::state_enum!(Ser { Idle, Start, Data, Parity, Stop });
state::state!(Wire {
    rx_frame, rx_bits, rx_next, rx_level, tx_busy, tx_sample, tx_idx,
    tx_shift,
} skip {
    bit,
});
// The cable and what waits in it belong to the host.
state::state!(Rs232 {
    rbr, thr, dll, dlm, ier, lcr, mcr, scr, dr, oe, pe, fe, bi, thre, temt,
    thre_pend, dcts, ddsr, teri, ddcd, prev, tx_state, tx_tick, tx_idx,
    tx_shift, tx_par, tx_line, rx_state, rx_tick, rx_idx, rx_shift, rx_par,
    rx_prev, next_tick, wire,
} skip {
    enabled, link, connected, host_in, host_out,
});

#[cfg(test)]
mod tests {
    use super::*;

    const RBR: u8 = 0;
    const IER: u8 = 1;
    const IIR: u8 = 2;
    const LCR: u8 = 3;
    const MCR: u8 = 4;
    const LSR: u8 = 5;
    const MSR: u8 = 6;

    fn uart(link: Link) -> (Rs232, u64) {
        let mut u = Rs232 {
            enabled: true,
            link,
            ..Default::default()
        };
        let t = 0;
        // 9600 baud: divisor 10 (1.5 MHz / 16 / 10 = 9375 baud)
        u.write(t, LCR, 0x83, false);
        u.write(t, 0, 10, false);
        u.write(t, 1, 0, false);
        u.write(t, LCR, 0x03, false);
        (u, t)
    }

    /// Ticks for one 10-bit frame plus margin.
    const FRAME: u64 = 12 * 16 * 10 * TU_CE;

    fn send(u: &mut Rs232, t: &mut u64, b: u8) -> Option<u8> {
        u.write(*t, RBR, b, false);
        *t += FRAME;
        (u.read(*t, LSR, false) & 1 != 0).then(|| u.read(*t, RBR, false))
    }

    #[test]
    fn module_id_and_disabled() {
        let u = Rs232::default();
        assert_eq!(u.peek(0, true), 0);
        let (u, _) = uart(Link::None);
        assert_eq!(u.peek(0, true), 0x73);
        assert_eq!(u.peek(LSR, false), 0x60);
    }

    #[test]
    fn internal_loopback() {
        let (mut u, mut t) = uart(Link::None);
        u.write(t, MCR, 0x10, false);
        assert_eq!(send(&mut u, &mut t, 0xA5), Some(0xA5));
        // Modem outputs loop back to the inputs: RTS -> CTS, DTR -> DSR.
        u.read(t, MSR, false);
        u.write(t, MCR, 0x13, false);
        assert_eq!(u.read(t, MSR, false), 0x33);
        assert_eq!(u.read(t, MSR, false), 0x30);
    }

    #[test]
    fn loopback_plug_and_irq() {
        let (mut u, mut t) = uart(Link::Loopback);
        u.write(t, IER, 0x01, false);
        assert!(!u.irq());
        assert_eq!(send(&mut u, &mut t, 0x3C), Some(0x3C));
        // 7E1 with a matching parity check.
        u.write(t, LCR, 0x1A, false);
        assert_eq!(send(&mut u, &mut t, 0x55), Some(0x55));
        assert_eq!(u.read(t, LSR, false) & 0x0E, 0);
        // THRE interrupt after enabling ETBEI with an empty THR.
        u.write(t, IER, 0x02, false);
        assert!(u.irq());
        assert_eq!(u.read(t, IIR, false), 0x02);
        assert!(!u.irq());
    }

    #[test]
    fn host_link_both_ways() {
        let (mut u, mut t) = uart(Link::Host);
        u.set_host_baud(9375);
        u.connected = true;
        u.update_msr();
        assert_eq!(u.read(t, MSR, false) & 0x30, 0x30);
        for &b in b"Hi" {
            assert_eq!(send(&mut u, &mut t, b), None);
        }
        assert_eq!(u.host_out, b"Hi");
        u.host_in.extend(b"OK");
        let mut got = Vec::new();
        for _ in 0..4 {
            t += FRAME / 2;
            if u.read(t, LSR, false) & 1 != 0 {
                got.push(u.read(t, RBR, false));
            }
        }
        assert_eq!(got, b"OK");
        assert_eq!(u.read(t, LSR, false) & 0x1E, 0, "no errors");
    }
}

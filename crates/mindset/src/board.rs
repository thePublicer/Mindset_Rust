//! Mindset main board: memory map, I/O decode, and all peripherals except
//! the 80186 itself. Implements [`i186::Bus`].
//!
//! Decode follows `Mindset_MiSTer/rtl/mindset_top.sv`.

use i186::bus::{Bus, ByteSel, HI, LO};
use mcs48::{Mcs48, Pins, CLOCKS_PER_CYCLE};

use crate::audio::Audio;
use crate::cart::Cart;
use crate::fdc::Fdc;
use crate::gcp::{Gcp, GcpMem};
use crate::ide::Ide;
use crate::iotrap::IoTrap;
use crate::keyboard::KeyMatrix;
use crate::printer::Printer;
use crate::rs232::Rs232;
use crate::sasi::Sasi;
use crate::timing::*;
use crate::vdp::Vdp;

/// Host wall-clock time handed to the System MCU's battery-backed clock.
#[derive(Clone, Copy, Debug)]
pub struct Rtc {
    pub sec: u8,
    pub min: u8,
    pub hour: u8,
    /// 1 = Sunday
    pub dow: u8,
    pub day: u8,
    pub month: u8,
    /// Two-digit year (e.g. 84)
    pub year: u8,
}

/// GCP busy time per 16-bit memory operation, in CPU clocks.
///
/// MAME runs the blit instantly and the FPGA at ~1 CPU clock per
/// operation (28.6 MHz, one-clock BRAM). 4 = one 8086-style bus cycle
/// (the 80186's own bus cycle is 4 clocks), and matches real
/// hardware: SATURN.BAS pre-renders a view every 0.583 s in The 8-Bit
/// Guy's video, 0.584 s here (0.542 s at 1). See ACCURACY.md.
///
/// The CPU runs on meanwhile (the GCP's BUSY pin drives the 80186's TEST
/// pin, so WAIT stalls until it is done). Bus contention: each GCP access
/// outside the frame buffer holds the CPU (HOLD) for this long, and each
/// CPU frame-buffer access during a frame-buffer command waits this long.
pub const GCP_CLOCKS_PER_OP: u32 = 4;

/// One display read-processor fetch on the graphics bus: two ticks of the
/// arbiter's ~7 MHz clock (assumed; the RP's bus timing is undocumented).
const RP_CYCLE_TU: u64 = 2 * TU_SYSMCU;
/// A displayed row's fetch window: its 640 active dots.
const RP_WINDOW_TU: u64 = 640 * TU_DOT;

pub struct Board {
    // Configuration
    /// End of system RAM from address 0 (256, 384 or 512 KB).
    pub ram_top: u32,
    pub vram_128k: bool,
    pub bios_64k: bool,
    pub stereo_en: bool,

    pub ram: Vec<u8>,
    pub vram: Vec<u8>,
    pub bios: Vec<u8>,
    /// Front cartridge slots 1 (left, 0x80000) and 2 (right, 0xC0000).
    pub carts: [Cart; 2],
    /// Slot 2 SASI hard disk module (fitted when a disk is mounted).
    pub sasi: Sasi,
    /// CompactFlash module in any free slot (fitted when a card is in).
    pub ide: Ide,
    /// Slot 1 RS-232 module (fitted when `rs232.enabled`).
    pub rs232: Rs232,
    /// Slot 3 printer module (fitted when `printer.enabled`).
    pub printer: Printer,

    pub vdp: Vdp,
    pub gcp: Gcp,
    pub iotrap: IoTrap,
    pub fdc: Fdc,

    pub sys: Mcs48,
    pub snd: Mcs48,
    pub stereo: Mcs48,
    pub kbd: Mcs48,
    sys_t: u64,
    snd_t: u64,
    stereo_t: u64,
    kbd_t: u64,
    pub keys: KeyMatrix,
    /// Mouse movement that waits for room in the keyboard's queue.
    held_motion: (i32, i32),

    /// Battery-backed System MCU RAM[0x20..0x40].
    pub sys_nvram: Option<[u8; 32]>,
    pub rtc: Option<Rtc>,
    nv_restored: bool,

    /// DACs and reconstruction filter (on-board + Slot 0 stereo module).
    pub audio: Audio,

    /// Current time (TU) of the CPU instruction being executed.
    pub now: u64,
    next_line: u64,
    /// When the started GCP command completes (TU).
    gcp_done_at: u64,
    /// The started GCP command uses the frame buffer (graphics bus).
    gcp_fb: bool,
    /// CPU frame-buffer accesses that waited for the GCP (statistics).
    pub gcp_fb_waits: u64,
    /// When the last GCP command started (TU).
    gcp_started_at: u64,
    /// CPU clocks that command holds the 80186 off its bus (HOLD), and how
    /// many of them the CPU has been charged so far.
    hold: u32,
    held: u32,
    /// Fractional CPU frame-buffer wait for the display read processor
    /// carried to the next access (TU).
    rp_acc: u64,
    /// CPU and GCP clocks lost to display read-processor fetches
    /// (statistics).
    pub rp_cpu_clocks: u64,
    pub rp_gcp_clocks: u64,
    pub new_frame: bool,
    pub io_log: bool,
}

/// Default System MCU NVRAM contents (`nvram_default_byte` in the RTL, except
/// the screen position: see "Default screen position" in `docs/ACCURACY.md`).
fn nvram_default(i: usize) -> u8 {
    match i {
        0x02 | 0x03 => 0,
        0x04 => 12,
        0x05 | 0x06 => 1,
        0x07 => 4,
        0x08 => 84,
        0x1D => 0x34,
        0x1E => 0x77, // screen position: centred in the 752x480 raster
        _ => 0,
    }
}

impl Board {
    pub fn new() -> Self {
        Board {
            ram_top: 0x40000,
            vram_128k: false,
            bios_64k: false,
            stereo_en: false,
            ram: vec![0; 512 * 1024],
            vram: vec![0; 128 * 1024],
            bios: vec![0xFF; 64 * 1024],
            carts: [Cart::new(0x10000), Cart::new(0x8000)],
            sasi: Sasi::new(),
            ide: Ide::new(),
            rs232: Rs232::default(),
            printer: Printer::default(),
            vdp: Vdp::new(),
            gcp: Gcp::default(),
            iotrap: IoTrap::new(),
            fdc: Fdc::new(),
            sys: Mcs48::new(true),
            snd: Mcs48::new(true),
            stereo: Mcs48::new(true),
            kbd: Mcs48::new(false),
            sys_t: 0,
            snd_t: 0,
            stereo_t: 0,
            kbd_t: 0,
            keys: KeyMatrix::default(),
            held_motion: (0, 0),
            sys_nvram: None,
            rtc: None,
            nv_restored: false,
            audio: Audio::new(),
            now: 0,
            next_line: TU_LINE,
            gcp_done_at: 0,
            gcp_fb: false,
            gcp_fb_waits: 0,
            gcp_started_at: 0,
            hold: 0,
            held: 0,
            rp_acc: 0,
            rp_cpu_clocks: 0,
            rp_gcp_clocks: 0,
            new_frame: false,
            io_log: false,
        }
    }

    pub fn reset(&mut self) {
        self.gcp.reset();
        self.hold = 0;
        self.held = 0;
        self.vdp.reset();
        self.iotrap.reset();
        self.fdc.reset();
        self.sys.reset();
        self.snd.reset();
        self.stereo.reset();
        self.kbd.reset();
        self.nv_restored = false;
        self.audio.reset();
        self.sasi.reset();
        self.ide.reset(self.now);
        self.rs232.reset(self.now);
        self.printer.reset();
        self.sys_t = self.now;
        self.snd_t = self.now;
        self.stereo_t = self.now;
        self.kbd_t = self.now;
    }

    // ------------------------------------------------------------------
    // Interrupt / DMA request lines
    // ------------------------------------------------------------------

    /// External interrupt pins INT0..INT3 of the 80186.
    pub fn int_lines(&self) -> [bool; 4] {
        [
            self.fdc.int || self.iotrap.int || self.rs232.irq(),
            self.vdp.irq_vblank(),
            self.vdp.irq_scanline(),
            // U56: INT3 = NAND(-KB INTR = 8042 P2.7, -RHB INTR = GCP).
            self.sys.p2_pins() & 0x80 == 0 || self.gcp.irq,
        ]
    }

    pub fn drq_lines(&self) -> [bool; 2] {
        [false, self.fdc.drq || self.iotrap.drq]
    }

    /// Module-ID mode (System MCU P2[6] low).
    pub fn module_id_mode(&self) -> bool {
        self.sys.p2_pins() & 0x40 == 0
    }

    /// Front-panel LEDs (yellow, green, red).
    pub fn leds(&self) -> (bool, bool, bool) {
        let p2 = self.sys.p2_pins();
        (p2 & 1 == 0, p2 & 2 == 0, p2 & 4 == 0)
    }

    // ------------------------------------------------------------------
    // Time
    // ------------------------------------------------------------------

    /// Bring every device up to time `t` (TU).
    /// Signal completion of the GCP's started command.
    fn finish_gcp(&mut self) {
        let mut gm = GcpBus::new(self);
        let mut gcp = std::mem::take(&mut gm.board.gcp);
        gcp.finish(&mut gm);
        self.gcp = gcp;
    }

    pub fn sync(&mut self, t: u64) {
        if self.gcp.busy() && t >= self.gcp_done_at {
            self.finish_gcp();
        }
        self.run_mcus(t);
        self.audio.stereo_en = self.stereo_en;
        self.audio.run_until(t);
        self.fdc.run_until(t);
        self.rs232.run_until(t);
        while self.next_line <= t {
            if self.vdp.end_line(&self.vram, self.vram_128k) {
                self.new_frame = true;
            }
            self.next_line += TU_LINE;
        }
    }

    /// Bytes that the keyboard MCU still has to send. Its firmware (kbd_v3.0)
    /// keeps them in a ring at RAM 20h-33h, R6 = next to send, R7 = next free.
    /// `None` while it uses R7 for something else.
    pub fn keyboard_backlog(&self) -> Option<u8> {
        let (first, next) = (self.kbd.ram[6], self.kbd.ram[7]);
        let ring = 0x20..=0x33;
        (ring.contains(&first) && ring.contains(&next)).then(|| (next + 20 - first) % 20)
    }

    /// Movement of the host's mouse, once per frame, also without any. Unlike
    /// [`KeyMatrix::mouse_move`] it waits while keys are queued behind an older
    /// movement: one of 5 bytes every 20 ms already fills the serial line, so
    /// with a mouse that never rests every key makes the queue longer, and the
    /// firmware forgets all 20 bytes when it is full (see ACCURACY.md).
    pub fn mouse_motion(&mut self, dx: i32, dy: i32) {
        let (x, y) = (self.held_motion.0 + dx, self.held_motion.1 + dy);
        if self.keyboard_backlog().is_some_and(|n| n > 5) {
            self.held_motion = (x, y);
            return;
        }
        let (now_x, now_y) = (x.clamp(-127, 127), y.clamp(-127, 127));
        self.held_motion = (x - now_x, y - now_y);
        self.keys.mouse_move(now_x, now_y);
    }

    /// Run the MCUs in lock-step (always advancing the one furthest
    /// behind) so the keyboard MCU's bit-banged serial link into the
    /// System MCU's T0 pin is sampled with machine-cycle accuracy.
    fn run_mcus(&mut self, t: u64) {
        let sys_cyc = TU_SYSMCU * CLOCKS_PER_CYCLE as u64;
        let kbd_cyc = TU_KBDMCU * CLOCKS_PER_CYCLE as u64;
        let snd_cyc = TU_SNDMCU * CLOCKS_PER_CYCLE as u64;
        loop {
            let mut best = u64::MAX;
            let mut which = 0;
            for (i, tt) in [self.sys_t, self.kbd_t, self.snd_t].into_iter().enumerate() {
                if tt < t && tt < best {
                    best = tt;
                    which = i;
                }
            }
            if self.stereo_en && self.stereo_t < t && self.stereo_t < best {
                best = self.stereo_t;
                which = 3;
            }
            if best == u64::MAX {
                break;
            }
            match which {
                0 => {
                    let mut pins = SysPins {
                        kbd_tx: self.kbd.p2 & 0x40 != 0,
                        fdc_int: self.fdc.int,
                        gcp_irq: self.gcp.irq,
                    };
                    let n = self.sys.step(&mut pins);
                    self.sys_t += n as u64 * sys_cyc;
                    // P2.5 low sounds the on-board beeper.
                    let beep = self.sys.p2 & 0x20 == 0;
                    if beep != self.audio.beeper_on {
                        self.audio.set_beeper(self.sys_t, beep);
                    }
                    if !self.nv_restored && self.sys.pc == 0x100 {
                        self.restore_sys_nvram();
                    }
                }
                1 => {
                    let mut pins = KbdPins {
                        keys: &mut self.keys,
                        p1: self.kbd.p1,
                        p2: self.kbd.p2,
                    };
                    let n = self.kbd.step(&mut pins);
                    self.kbd_t += n as u64 * kbd_cyc;
                }
                2 => {
                    let mut pins = DacPins::default();
                    let n = self.snd.step(&mut pins);
                    self.snd_t += n as u64 * snd_cyc;
                    if pins.p1.is_some() || pins.p2.is_some() {
                        self.audio.write(self.snd_t, false, pins.p1, pins.p2);
                    }
                }
                _ => {
                    let mut pins = DacPins::default();
                    let n = self.stereo.step(&mut pins);
                    self.stereo_t += n as u64 * snd_cyc;
                    if pins.p1.is_some() || pins.p2.is_some() {
                        self.audio.write(self.stereo_t, true, pins.p1, pins.p2);
                    }
                }
            }
        }
    }

    /// The cold-boot firmware wipes RAM[0x20..0x3F] and jumps to 0x100; at
    /// that point the battery-backed contents (and host RTC) are restored,
    /// as `NV_RESTORE` does in the RTL.
    fn restore_sys_nvram(&mut self) {
        self.nv_restored = true;
        for i in 0..32 {
            let rtc = self.rtc.and_then(|r| match i {
                2 => Some(r.sec),
                3 => Some(r.min),
                4 => Some(r.hour),
                5 => Some(r.dow),
                6 => Some(r.day),
                7 => Some(r.month),
                8 => Some(r.year),
                _ => None,
            });
            let v = rtc.unwrap_or_else(|| match &self.sys_nvram {
                Some(nv) => nv[i],
                None => nvram_default(i),
            });
            self.sys.ram[0x20 + i] = v;
        }
    }

    /// Current battery-backed NVRAM contents (for saving).
    pub fn sys_nvram_snapshot(&self) -> [u8; 32] {
        let mut out = [0; 32];
        out.copy_from_slice(&self.sys.ram[0x20..0x40]);
        out
    }

    // ------------------------------------------------------------------
    // Memory decode
    // ------------------------------------------------------------------

    fn mem_rd(&self, a: u32) -> u16 {
        let a = a & 0xFFFFE;
        let w = |buf: &[u8], i: usize| buf[i] as u16 | (buf[i + 1] as u16) << 8;
        let top = a >> 16;
        if a < self.ram_top {
            return w(&self.ram, a as usize);
        }
        let cart = match top {
            0x8 => self.carts[0].read(a, false),
            0x9 => self.carts[0].read(a, true),
            0xC => self.carts[1].read(a, false),
            0xD => self.carts[1].read(a, true),
            _ => None,
        };
        if let Some(v) = cart {
            return v;
        }
        if self.is_vram(a) {
            return w(&self.vram, (a & 0x1FFFF) as usize);
        }
        if (self.bios_64k && top == 0xF) || (!self.bios_64k && a >= 0xF8000) {
            let off = if self.bios_64k {
                a & 0xFFFF
            } else {
                a & 0x7FFF
            };
            return w(&self.bios, off as usize);
        }
        0xFFFF
    }

    /// A byte as the processor would read it, without any effect.
    pub fn peek(&self, a: u32) -> u8 {
        (self.mem_rd(a) >> ((a & 1) * 8)) as u8
    }

    /// Change a byte, as the processor would. False if it can't be written.
    pub fn poke(&mut self, a: u32, v: u8) -> bool {
        let a = a & 0xFFFFF;
        let sel = if a & 1 == 0 { LO } else { HI };
        self.mem_wr(a, sel, v as u16 * 0x0101);
        self.peek(a) == v
    }

    /// What is at this address.
    pub fn area(&self, a: u32) -> &'static str {
        match a >> 16 {
            _ if a < 0x400 => "interrupt table",
            _ if a < self.ram_top => "system RAM",
            _ if (0xBFD74..0xBFD7C).contains(&a) => "GCP mailbox",
            _ if self.is_vram(a) => "screen memory",
            0xF if self.has_code(a) => "system ROM",
            0x8 | 0x9 if self.has_code(a) => "cartridge 1",
            0xC | 0xD if self.has_code(a) => "cartridge 2",
            _ => "nothing here",
        }
    }

    /// Can a program be at this address? Not in the interrupt table, the
    /// screen memory, or where nothing answers.
    pub fn has_code(&self, a: u32) -> bool {
        match a >> 16 {
            _ if a < 0x500 => false,
            _ if a < self.ram_top => true,
            0xF => self.bios_64k || a >= 0xF8000,
            0x8 => self.carts[0].read(a, false).is_some(),
            0x9 => self.carts[0].read(a, true).is_some(),
            0xC => self.carts[1].read(a, false).is_some(),
            0xD => self.carts[1].read(a, true).is_some(),
            _ => false,
        }
    }

    /// TU of `[t0, t1)` inside the display read processor's fetch
    /// windows: the 640 active dots of each displayed row (from the current
    /// window position; 0 when the display shows black). In a window the
    /// RP holds the graphics bus for `fetch_words` RP_CYCLE_TU cycles,
    /// spread evenly.
    fn rp_window(&self, t0: u64, t1: u64) -> u64 {
        if self.vdp.fetch_words() == 0 || t1 <= t0 {
            return 0;
        }
        let dx = self.vdp.screen_dx() as u64;
        let dy = self.vdp.active_top() as u64;
        let mut ls = self.next_line - TU_LINE;
        let mut v = self.vdp.vcnt as u64;
        let mut overlap = 0;
        while ls < t1 {
            if v >= dy && v < dy + 400 {
                let (w0, w1) = (ls + dx * TU_DOT, ls + (dx + 640) * TU_DOT);
                let (a, b) = (w0.max(t0), w1.min(t1));
                if b > a {
                    overlap += b - a;
                }
            }
            ls += TU_LINE;
            v = (v + 1) % V_TOTAL;
        }
        overlap
    }

    /// Cartridge wait state (sheet "Cart ready generator"): with the System
    /// 8042's P2.3 "+CART WAIT" high, U15 holds READY low for one clock of
    /// every bus cycle in the cartridge windows (80000h-9FFFFh,
    /// C0000h-DFFFFh). The BIOS sets it from the cartridge's directory
    /// flags (ROM/RAM CART STATUS, INT EEh AH=14h: 8042 commands EBh/E3h).
    fn cart_wait(&self, addr: u32) -> u32 {
        let top = (addr >> 16) & 0xF;
        let cart = matches!(top, 0x8 | 0x9 | 0xC | 0xD);
        (cart && self.sys.p2_pins() & 0x08 != 0) as u32
    }

    fn is_vram(&self, a: u32) -> bool {
        if self.vram_128k {
            (0xA0000..0xC0000).contains(&a)
        } else {
            (0xB8000..0xC0000).contains(&a)
        }
    }

    fn mem_wr(&mut self, a: u32, sel: ByteSel, d: u16) {
        let a = a & 0xFFFFE;
        let put = |buf: &mut [u8], i: usize| {
            if sel & LO != 0 {
                buf[i] = d as u8;
            }
            if sel & HI != 0 {
                buf[i + 1] = (d >> 8) as u8;
            }
        };
        if a < self.ram_top {
            put(&mut self.ram, a as usize);
        } else if self.is_vram(a) {
            put(&mut self.vram, (a & 0x1FFFF) as usize);
        } else {
            let (lo, hi) = (sel & LO != 0, sel & HI != 0);
            match a >> 16 {
                0x8 => self.carts[0].write(a, false, lo, hi, d),
                0x9 => self.carts[0].write(a, true, lo, hi, d),
                0xC => self.carts[1].write(a, false, lo, hi, d),
                0xD => self.carts[1].write(a, true, lo, hi, d),
                _ => {}
            }
        }
    }

    // ------------------------------------------------------------------
    // I/O decode
    // ------------------------------------------------------------------

    fn io_rd(&mut self, port: u16, sel: ByteSel) -> u16 {
        let lo = sel & LO != 0;
        let a0 = port & 2 != 0;
        match port {
            0x0000..=0x7FFF => {
                let a15 = (port & 0x7FFE) | (sel == HI) as u16;
                self.iotrap.access(false, a15, 0);
                0
            }
            p if self.ide.at(p) => {
                if lo {
                    self.ide.read(self.now, p, self.module_id_mode()) as u16
                } else {
                    0 // the module has no A0 and no upper data lines
                }
            }
            0x8040 | 0x8041 => self.iotrap.dma_read(),
            0x8048 | 0x8049 => {
                self.iotrap.irq_clear();
                0
            }
            0x804C | 0x804D => {
                self.iotrap.disable();
                0
            }
            0x8054 if lo => self.fdc.dma_read() as u16,
            0x805C | 0x805D => {
                self.fdc.irq_clear();
                0
            }
            0x8060 => self.fdc.msr() as u16,
            0x8062 if lo => self.fdc.fifo_read(self.now) as u16,
            0x8080..=0x80BF if lo => {
                if !self.stereo_en {
                    0
                } else if self.module_id_mode() {
                    0x13
                } else {
                    self.stereo.host_read(a0) as u16
                }
            }
            0x80C0..=0x80FF => {
                // Like the SASI slot: {0x00, data} on any lane, only a
                // low-lane read strobes the UART.
                let id = self.module_id_mode();
                let reg = (port >> 1) as u8;
                if lo {
                    self.rs232.read(self.now, reg, id) as u16
                } else {
                    self.rs232.peek(reg, id) as u16
                }
            }
            0x8100..=0x813F => {
                // The slot drives {0x00, data} for any lane; only a
                // low-lane read strobes the controller.
                let id = self.module_id_mode();
                let reg = (port >> 4) as u8;
                if lo {
                    self.sasi.read(reg, id) as u16
                } else {
                    self.sasi.peek(reg, id) as u16
                }
            }
            0x8140..=0x817F => {
                let id = self.module_id_mode();
                self.printer.read(self.now, (port >> 1) as u8, id) as u16
            }
            0x8280..=0x8283 if lo => self.sys.host_read(a0) as u16,
            0x82A0..=0x82A3 if lo => self.snd.host_read(a0) as u16,
            0x8300 | 0x8301 => 0,
            0x8320..=0x8323 => self.vdp.io_read(a0, &self.vram, self.vram_128k),
            _ => 0,
        }
    }

    fn io_wr(&mut self, port: u16, sel: ByteSel, d: u16) {
        let lo = sel & LO != 0;
        let a0 = port & 2 != 0;
        let b = d as u8;
        match port {
            0x0000..=0x7FFF => {
                let a15 = (port & 0x7FFE) | (sel == HI) as u16;
                self.iotrap.access(true, a15, d);
            }
            p if self.ide.at(p) => {
                if lo {
                    let id = self.module_id_mode();
                    self.ide.write(self.now, p, b, id);
                }
            }
            0x8044 | 0x8045 => self.iotrap.enable(),
            0x8050 if lo => self.fdc.ctrl_write(b, self.now),
            0x8054 if lo => self.fdc.dma_write(b),
            0x8058 | 0x8059 => self.fdc.dma_count_write(d),
            0x8062 if lo => self.fdc.fifo_write(b, self.now),
            0x8080..=0x80BF if lo => {
                if self.stereo_en && !self.module_id_mode() {
                    self.stereo.host_write(a0, b);
                }
            }
            0x80C0..=0x80FF if lo => {
                let id = self.module_id_mode();
                self.rs232.write(self.now, (port >> 1) as u8, b, id);
            }
            0x8100..=0x813F if lo => {
                let id = self.module_id_mode();
                self.sasi.write((port >> 4) as u8, b, id);
            }
            0x8140..=0x817F if lo => {
                let id = self.module_id_mode();
                self.printer.write(self.now, (port >> 1) as u8, b, id);
            }
            // Mindset II: the 64 KB the display reads (INT EEh AH=42h).
            0x8200 if lo => self.vdp.vram_64k_hi = b & 1 != 0,
            0x8280..=0x8283 if lo => self.sys.host_write(a0, b),
            0x82A0..=0x82A3 if lo => self.snd.host_write(a0, b),
            0x8300 | 0x8301 => {
                let mut gm = GcpBus::new(self);
                let mut gcp = std::mem::take(&mut gm.board.gcp);
                // The memory effects happen now; status and INTR come when
                // the GCP's busy time is up (`sync`). The BIOS WAITs (TEST =
                // BUSY) before starting another command; if one comes early
                // anyway the previous one completes first.
                let ops = gcp.start(&mut gm);
                let (fb_ops, sys_ops) = (gm.fb_ops, gm.sys_ops);
                self.gcp = gcp;
                self.gcp_done_at = self.now + (ops * GCP_CLOCKS_PER_OP) as u64 * TU_CPU;
                // Bus contention (schematic sheet "Synchronization and
                // Arbitration"): a GCP access outside the frame buffer goes
                // through the 80186's bus, so the arbiter holds the CPU
                // (HOLD/HLDA) for it; frame-buffer accesses share the
                // graphics bus with the CPU cycle by cycle (`mem_wait`).
                // `take_stall` spreads the holds over the command. What's
                // left of the previous one is added.
                self.gcp_started_at = self.now;
                self.hold = self.hold - self.held + sys_ops * GCP_CLOCKS_PER_OP;
                self.held = 0;
                self.gcp_fb = fb_ops > 0;
                // The display read processor takes its share of the
                // graphics bus while the command runs: each GCP
                // frame-buffer access waits, on average, half an RP cycle
                // times the RP's share of the bus.
                let len = self.gcp_done_at - self.now;
                let win = self.rp_window(self.now, self.gcp_done_at);
                if win > 0 && fb_ops > 0 {
                    let words = self.vdp.fetch_words() as u128;
                    let extra = (fb_ops as u128
                        * (RP_CYCLE_TU as u128 / 2)
                        * win as u128
                        * words
                        * RP_CYCLE_TU as u128
                        / (len as u128 * RP_WINDOW_TU as u128))
                        as u64;
                    self.gcp_done_at += extra;
                    self.rp_gcp_clocks += extra / TU_CPU;
                }
            }
            0x8320..=0x8323 => self.vdp.io_write(a0, sel, d),
            // "-RHB IRST": GCP interrupt reset (the BIOS writes 0 here).
            0x8340 | 0x8341 => self.gcp.irq = false,
            _ => {}
        }
    }
}

impl Default for Board {
    fn default() -> Self {
        Self::new()
    }
}

struct GcpBus<'a> {
    board: &'a mut Board,
    /// GCP accesses on the graphics bus (frame buffer) and through the
    /// 80186's bus (everything else: the arbiter asserts HOLD for those).
    fb_ops: u32,
    sys_ops: u32,
}

impl<'a> GcpBus<'a> {
    fn new(board: &'a mut Board) -> Self {
        GcpBus {
            board,
            fb_ops: 0,
            sys_ops: 0,
        }
    }

    fn count(&mut self, a: u32) {
        if self.board.is_vram(a & 0xFFFFE) {
            self.fb_ops += 1;
        } else {
            self.sys_ops += 1;
        }
    }
}

impl GcpMem for GcpBus<'_> {
    fn rd(&mut self, a: u32) -> u16 {
        let a = a & 0xFFFFF;
        self.count(a);
        if a & 1 == 0 {
            self.board.mem_rd(a)
        } else {
            let lo = self.board.mem_rd(a & !1) >> 8;
            let hi = self.board.mem_rd((a + 1) & 0xFFFFF) & 0xFF;
            lo | (hi << 8)
        }
    }
    fn wr(&mut self, a: u32, v: u16) {
        let a = a & 0xFFFFF;
        self.count(a);
        if a & 1 == 0 {
            self.board.mem_wr(a, 3, v);
        } else {
            self.board.mem_wr(a & !1, HI, (v & 0xFF) << 8);
            self.board.mem_wr((a + 1) & 0xFFFFF, LO, v >> 8);
        }
    }
}

impl Bus for Board {
    fn mem_read(&mut self, addr: u32, _sel: ByteSel) -> u16 {
        self.mem_rd(addr)
    }

    fn mem_write(&mut self, addr: u32, sel: ByteSel, data: u16) {
        self.mem_wr(addr, sel, data)
    }

    fn io_read(&mut self, port: u16, sel: ByteSel) -> u16 {
        // Bring the MCUs/FDC up to "now" so handshakes see current state.
        let now = self.now;
        self.run_mcus(now);
        self.fdc.run_until(now);
        let v = self.io_rd(port, sel);
        if self.io_log {
            eprintln!("IN  {port:04X}.{sel} -> {v:04X}");
        }
        v
    }

    fn io_write(&mut self, port: u16, sel: ByteSel, data: u16) {
        let now = self.now;
        self.run_mcus(now);
        self.fdc.run_until(now);
        if self.io_log {
            eprintln!("OUT {port:04X}.{sel} <- {data:04X}");
        }
        self.io_wr(port, sel, data)
    }

    /// A CPU frame-buffer access while the GCP is running a command that
    /// uses the frame buffer waits for the GCP's current cycle, and the GCP
    /// finishes that much later.
    fn mem_wait(&mut self, addr: u32) -> u32 {
        if !self.is_vram(addr & 0xFFFFE) {
            return self.cart_wait(addr);
        }
        // Display read processor: a CPU access during its fetch window
        // waits, on average, half an RP cycle times the RP's bus share.
        // `rp_acc` counts in TU / RP_WINDOW_TU.
        let now = self.now;
        let mut wait = 0;
        if self.rp_window(now, now + 1) > 0 {
            self.rp_acc += self.vdp.fetch_words() * RP_CYCLE_TU * (RP_CYCLE_TU / 2);
            let unit = TU_CPU * RP_WINDOW_TU;
            wait = (self.rp_acc / unit) as u32;
            self.rp_acc %= unit;
            self.rp_cpu_clocks += wait as u64;
        }
        wait + if self.gcp_fb && self.gcp.busy() && self.now < self.gcp_done_at {
            self.gcp_done_at += GCP_CLOCKS_PER_OP as u64 * TU_CPU;
            self.gcp_fb_waits += 1;
            GCP_CLOCKS_PER_OP
        } else {
            0
        }
    }

    fn fetch_wait(&mut self, addr: u32) -> u32 {
        self.cart_wait(addr)
    }

    fn take_stall(&mut self) -> u32 {
        if self.held == self.hold {
            return 0;
        }
        let due = if self.now < self.gcp_done_at {
            let (t, len) = (
                self.now - self.gcp_started_at,
                self.gcp_done_at - self.gcp_started_at,
            );
            (self.hold as u64 * t / len) as u32
        } else {
            self.hold
        };
        // The end can move (`mem_wait`), so there can be nothing to charge.
        let clocks = due.saturating_sub(self.held);
        self.held += clocks;
        clocks
    }

    /// TEST is the inverted GCP BUSY pin: WAIT holds until the GCP is done.
    fn test_wait(&mut self) -> u32 {
        if !self.gcp.busy() {
            return 0;
        }
        // The step's time then passes and `sync` completes the command.
        self.gcp_done_at.saturating_sub(self.now).div_ceil(TU_CPU) as u32
    }
}

// ----------------------------------------------------------------------
// MCU pin adapters
// ----------------------------------------------------------------------

struct SysPins {
    kbd_tx: bool,
    fdc_int: bool,
    gcp_irq: bool,
}

impl Pins for SysPins {
    /// P1.7 reads the GCP interrupt (low = pending); the rest float high.
    fn p1_in(&mut self) -> u8 {
        if self.gcp_irq {
            0x7F
        } else {
            0xFF
        }
    }
    fn t0(&mut self) -> bool {
        self.kbd_tx
    }
    fn t1(&mut self) -> bool {
        !self.fdc_int
    }
}

struct KbdPins<'a> {
    keys: &'a mut KeyMatrix,
    p1: u8,
    p2: u8,
}

impl Pins for KbdPins<'_> {
    fn bus_in(&mut self, p1: u8, p2: u8) -> u8 {
        self.keys.scan(p1, p2) as u8
    }
    fn t1(&mut self) -> bool {
        self.keys.scan(self.p1, self.p2) & 0x100 != 0
    }
    fn bus_read_strobe(&mut self, p1: u8, p2: u8) {
        self.keys.bus_read(p1, p2);
    }
    fn p1_write(&mut self, v: u8) {
        self.p1 = v;
    }
    fn p2_write(&mut self, v: u8) {
        self.p2 = v;
    }
}

/// Sound MCU ports: P1 latches the waveform DAC, P2 the volume DAC. The
/// write is applied at the end of the instruction (OUTL/ANL/ORL's second
/// machine cycle), which keeps DAC events in time order across MCUs.
#[derive(Default)]
struct DacPins {
    p1: Option<u8>,
    p2: Option<u8>,
}

impl Pins for DacPins {
    fn p1_write(&mut self, v: u8) {
        self.p1 = Some(v);
    }
    fn p2_write(&mut self, v: u8) {
        self.p2 = Some(v);
    }
}

// What `state.rs` checks (the kind of machine, its ROMs), the host's clock
// and logging are left as they are.
state::state!(Board {
    ram, vram, carts, sasi, ide, rs232, printer, vdp, gcp, iotrap, fdc, sys, snd,
    stereo, kbd, sys_t, snd_t, stereo_t, kbd_t, keys, held_motion, sys_nvram,
    nv_restored, audio, now, next_line, gcp_done_at, gcp_fb, gcp_fb_waits,
    gcp_started_at, hold, held, rp_acc, rp_cpu_clocks, rp_gcp_clocks,
    new_frame,
} skip {
    ram_top, vram_128k, bios_64k, stereo_en, bios, rtc, io_log,
});

#[cfg(test)]
mod tests {
    use super::*;
    use i186::bus::WORD;

    /// Put a 32-pixel copy blit in VRAM's mailbox, reading from `src`.
    fn setup_blit(b: &mut Board, src: u32) {
        let be = |b: &mut Board, a: u32, v: u16| b.mem_wr(a, WORD, v.swap_bytes());
        be(b, 0xBFD76, 0x0005);
        be(b, 0xBFD78, 0x0000);
        be(b, 0xBFD7A, 0xB900); // packet at 0xB9000 (VRAM)
        let pkt = [
            0x0100,
            (src & 0xFFFF) as u16,
            15,
            0x0000,
            15,
            32,
            1,
            0,
            0,
            0xFFFF,
            (src >> 4 & 0xF000) as u16,
            0xBA00,
            0xFFFF,
            0,
        ];
        for (i, w) in pkt.iter().enumerate() {
            be(b, 0xB9000 + 2 * i as u32, *w);
        }
    }

    /// Port 0x8200 bit 0 and VDP register 5 bit 11 pick the 32 KB the
    /// display (and the VDP's interrupt data read) takes from 128 KB of
    /// VRAM; a 32 KB machine always shows 0xB8000.
    #[test]
    fn port_8200_picks_the_displayed_64k() {
        let mut b = Board::new();
        // Each bank's first pixel (4 bpp) and interrupt data differ.
        for (i, w) in [0x0010u16, 0x0020, 0x0030, 0x0040].iter().enumerate() {
            let a = i << 15;
            b.vram[a..a + 2].copy_from_slice(&w.to_le_bytes());
        }
        b.io_wr(0x8322, WORD, 0x0004); // wreg 4: palette i = i
        for i in 0..16u16 {
            b.io_wr(0x8320, WORD, i << 8);
        }
        let shown = |b: &mut Board| {
            b.io_wr(0x8322, WORD, 0x0110); // 320x200x16, rreg 1
            b.vdp.vcnt = b.vdp.screen_dy();
            let (row, dx) = (b.vdp.vcnt as usize * crate::vdp::H_VIS, b.vdp.screen_dx());
            b.vdp.end_line(&b.vram, b.vram_128k);
            let red = b.vdp.frame[row + dx as usize] >> 16;
            let int = b.io_rd(0x8320, WORD).swap_bytes() >> 8;
            // 3-bit red level -> its top bits = the palette index.
            assert_eq!(red >> 5, int as u32, "display and interrupt data agree");
            int
        };
        let half = |b: &mut Board, hi: bool| {
            b.io_wr(0x8322, WORD, 0x0005);
            b.io_wr(0x8320, WORD, (hi as u16) << 11);
        };
        // (port value or none, register 5 bit 11, bank with 128 KB)
        let cases = [
            (None, false, 3),
            (None, true, 4),
            (Some(0), true, 2),
            (Some(0), false, 1),
            (Some(1), false, 3),
            (Some(1), true, 4),
            (Some(0xFE), true, 2), // only bit 0 counts
        ];
        for big in [true, false] {
            b.vdp.vram_64k_hi = Vdp::new().vram_64k_hi;
            b.vram_128k = big;
            for (port, hi, bank) in cases {
                if let Some(p) = port {
                    b.io_wr(0x8200, LO, p);
                }
                half(&mut b, hi);
                assert_eq!(shown(&mut b), if big { bank } else { 4 }, "{big} {port:?} {hi}");
            }
        }
        b.io_wr(0x8200, HI, 0x0100); // the other byte lane: no effect
        assert!(!b.vdp.vram_64k_hi);
        b.reset();
        assert!(b.vdp.vram_64k_hi);
    }

    #[test]
    fn gcp_holds_cpu_for_system_ram_accesses() {
        let mut b = Board::new();
        setup_blit(&mut b, 0x20000); // source in system RAM
        b.io_wr(0x8300, WORD, 0);
        // Two source words come through the 80186's bus: HOLD, spread over
        // the command.
        assert_eq!(b.take_stall(), 0);
        assert!(b.gcp.busy());
        b.now = b.gcp_done_at / 2;
        assert_eq!(b.take_stall(), GCP_CLOCKS_PER_OP);
        assert_eq!(b.take_stall(), 0);
        b.now = b.gcp_done_at;
        assert_eq!(b.take_stall(), GCP_CLOCKS_PER_OP);
        assert_eq!(b.take_stall(), 0);

        let mut b = Board::new();
        setup_blit(&mut b, 0xBB000); // source in VRAM
        b.io_wr(0x8300, WORD, 0);
        b.now = b.gcp_done_at;
        assert_eq!(b.take_stall(), 0);
    }

    #[test]
    fn cartridge_wait_state() {
        let mut b = Board::new();
        // The System 8042's port 2 resets high: "+CART WAIT" is on.
        assert_eq!(b.mem_wait(0x80000), 1);
        assert_eq!(b.mem_wait(0x9FFFE), 1);
        assert_eq!(b.mem_wait(0xC0000), 1);
        assert_eq!(b.fetch_wait(0xD1234), 1);
        // System RAM and ROM never wait for it.
        assert_eq!(b.mem_wait(0x01000), 0);
        assert_eq!(b.mem_wait(0xF8000), 0);
        assert_eq!(b.fetch_wait(0xA0000), 0);
    }

    #[test]
    fn display_fetches_delay_frame_buffer_accesses() {
        let mut b = Board::new();
        let words = b.vdp.fetch_words();
        assert!(words > 0);
        // Move to the middle of the first displayed row's active window.
        let dy = b.vdp.screen_dy() as u64;
        let dx = b.vdp.screen_dx() as u64;
        let t = dy * TU_LINE + (dx + 320) * TU_DOT;
        b.sync(t);
        b.now = t;
        // System RAM is never shared with the display.
        assert_eq!(b.mem_wait(0x01000), 0);
        // 1000 frame-buffer accesses wait words*RP_CYCLE/2 share in total.
        let total: u64 = (0..1000).map(|_| b.mem_wait(0xB8000) as u64).sum();
        let expect = 1000 * words * RP_CYCLE_TU * (RP_CYCLE_TU / 2) / (RP_WINDOW_TU * TU_CPU);
        assert_eq!(total, expect);
        assert!(expect > 0);
        // In the horizontal blank there is no wait.
        let t = t + 400 * TU_DOT;
        b.sync(t);
        b.now = t;
        assert_eq!(b.mem_wait(0xB8000), 0);
    }

    #[test]
    fn cpu_frame_buffer_access_waits_for_gcp() {
        let mut b = Board::new();
        // In the vertical blank, so the display fetches nothing.
        let t = 490 * TU_LINE;
        b.sync(t);
        b.now = t;
        setup_blit(&mut b, 0xBB000);
        b.io_wr(0x8300, WORD, 0);
        let done = b.gcp_done_at;
        // System RAM is not shared: no wait.
        assert_eq!(b.mem_wait(0x01000), 0);
        // A frame-buffer access waits one GCP cycle and delays the GCP.
        assert_eq!(b.mem_wait(0xB8000), GCP_CLOCKS_PER_OP);
        assert_eq!(b.gcp_done_at, done + GCP_CLOCKS_PER_OP as u64 * TU_CPU);
        // Once the GCP is done, no more waits.
        b.sync(b.gcp_done_at);
        assert!(!b.gcp.busy());
        assert_eq!(b.mem_wait(0xB8000), 0);
    }
}

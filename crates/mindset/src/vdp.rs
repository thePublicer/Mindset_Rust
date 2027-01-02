//! Video Display Processor (I/O 0x8320-0x8323).
//!
//! Ported from `Mindset_MiSTer/rtl/mindset_vdp.sv` (MAME `mindset.cpp`):
//! 16-entry 9-bit palette, native 200/400-line and IBM-interleaved modes,
//! 752x480 progressive raster (640x400 active window positioned by
//! `screenpos`), VBlank (INT1) and scanline (INT2) interrupts.
//!
//! Rendering is done one raster line at a time at the end of that line,
//! using the register/VRAM state at that moment.

use crate::timing::{H_TOTAL, V_TOTAL};

pub const H_VIS: usize = 752;
pub const V_VIS: usize = 480;

/// dx/dy lookup: ((screenpos >> 8) & 15) * (751 - 640) / 15 etc.
const SCREEN_DX: [u16; 16] = [
    0, 7, 14, 22, 29, 37, 44, 51, 59, 66, 74, 81, 88, 96, 103, 111,
];
const SCREEN_DY: [u16; 16] = [0, 5, 10, 16, 21, 26, 32, 37, 42, 48, 53, 58, 64, 69, 74, 80];

/// Where the picture is in memory, for the debugger.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Display {
    /// The 32 KB that the display reads, and where in it the picture starts.
    pub block: u32,
    pub first: u32,
    /// Bytes from one row to the next (in IBM modes: of the same field).
    pub stride: u32,
    pub rows: u32,
    pub width: u32,
    /// Bits per pixel.
    pub bits: u32,
    /// Even and odd rows are in separate 8 KB fields.
    pub ibm: bool,
    /// The palette entry for each pixel value.
    pub colors: [u8; 16],
}

impl Display {
    /// The address of a byte of the picture. The display wraps in its 32 KB.
    pub fn address(&self, row: u32, byte: u32) -> u32 {
        let row = if self.ibm {
            (row & 1) * 0x2000 + (row >> 1) * self.stride
        } else {
            row * self.stride
        };
        self.block + ((self.first + row + byte) & 0x7FFF)
    }

    /// The row and byte in it that show this address, if any do.
    pub fn locate(&self, a: u32) -> Option<(u32, u32)> {
        let off = (a.checked_sub(self.block).filter(|o| *o < 0x8000)? + 0x8000 - self.first) & 0x7FFF;
        let (row, byte) = if self.ibm {
            let o = off & 0x1FFF;
            (o / self.stride * 2 + (off >> 13), o % self.stride)
        } else {
            (off / self.stride, off % self.stride)
        };
        // IBM modes have only two fields of 8 KB.
        (row < self.rows && (!self.ibm || off < 0x4000)).then_some((row, byte))
    }
}

pub struct Vdp {
    pub dispctrl: u16,
    screenpos_hi: u8,
    intpos_y: u8,
    intaddr: u16,
    pub borderidx: u8,
    pub genlock_ctrl: u16,
    /// Mindset II port 0x8200 bit 0: the 64 KB the display reads with
    /// 128 KB of VRAM, true = 0xB0000-0xBFFFF, false = 0xA0000-0xAFFFF.
    pub vram_64k_hi: bool,
    pal_genlock: u16,
    /// {B[2:0], G[2:0], R[2:0]}
    pub palette: [u16; 16],
    /// Current raster line (0..525).
    pub vcnt: u16,
    /// 752x480 0x00RRGGBB framebuffer.
    pub frame: Vec<u32>,
    /// External video input (752x480 0x00RRGGBB, the same raster as
    /// `frame`), shown through unkeyed colours while genlock is on.
    /// `None` = no source connected: those colours show black.
    pub ext_video: Option<Vec<u32>>,
    pub frames: u64,
    /// Interlaced field of the current frame: false = even (the first),
    /// true = odd, drawn half a scan line (one line of this doubled
    /// raster) lower. Always even when not interlaced.
    pub field: bool,
    /// Show the composite (TV) output instead of RGB: each line goes
    /// through an NTSC encoder and a simple TV's decoder (`composite.rs`).
    pub composite: bool,
    ntsc: crate::composite::Scratch,
}

impl Default for Vdp {
    fn default() -> Self {
        Self::new()
    }
}

impl Vdp {
    pub fn new() -> Self {
        Vdp {
            dispctrl: 0,
            screenpos_hi: 0,
            intpos_y: 0,
            intaddr: 0,
            borderidx: 0,
            genlock_ctrl: 0,
            vram_64k_hi: true,
            pal_genlock: 0,
            palette: [0; 16],
            vcnt: 0,
            frame: vec![0; H_VIS * V_VIS],
            ext_video: None,
            frames: 0,
            field: false,
            composite: false,
            ntsc: Default::default(),
        }
    }

    pub fn reset(&mut self) {
        let frame = std::mem::take(&mut self.frame);
        let ext = self.ext_video.take();
        let frames = self.frames;
        let composite = self.composite;
        *self = Vdp::new();
        self.composite = composite;
        self.frame = frame;
        self.ext_video = ext;
        self.frames = frames;
    }

    fn bank_sel(&self) -> bool {
        self.dispctrl & (1 << 14) != 0
    }
    fn ibm_mode(&self) -> bool {
        self.dispctrl & (1 << 13) != 0
    }
    fn interleave(&self) -> bool {
        self.dispctrl & (1 << 11) != 0
    }
    fn ppb_order(&self) -> u16 {
        (self.dispctrl >> 9) & 3
    }
    fn large_pixels(&self) -> bool {
        self.dispctrl & (1 << 8) != 0
    }
    fn rreg(&self) -> u16 {
        (self.dispctrl >> 4) & 7
    }
    fn wreg(&self) -> u16 {
        self.dispctrl & 7
    }

    /// Interlaced sync: display control bit 7 (BIOS INT EEh AH=06h AL
    /// bit 2, 200-line data shown on both fields) or a 400-line
    /// (interleaved) graphics mode, which the BIOS sets without bit 7.
    pub fn interlaced(&self) -> bool {
        self.dispctrl & (1 << 7) != 0 || (self.interleave() && !self.ibm_mode())
    }

    /// First raster line of the active area in this field.
    pub fn active_top(&self) -> u16 {
        self.screen_dy() + self.field as u16
    }

    /// Fixed phase (`wreg=5` bit 8, BIOS INT EEh AH=06h AL bit 3): the
    /// colour subcarrier starts every scan line at the same phase.
    pub fn fixed_phase(&self) -> bool {
        self.genlock_ctrl & (1 << 8) != 0
    }

    /// Colour subcarrier phase of the scan line that raster line `v`
    /// belongs to, in quarter cycles (0-3). The raster has two
    /// lines per scan line and 910 dots (113.75 subcarrier cycles) per
    /// raster line, so a free-running subcarrier advances half a cycle
    /// per scan line (227.5 cycles, the NTSC standard) and 3/4 of a cycle
    /// per 525-line frame. Fixed phase restarts it every line.
    pub fn line_phase(&self, v: usize) -> u8 {
        if self.fixed_phase() {
            return 0;
        }
        let dy = self.screen_dy() as usize;
        // First raster line of this scan line (fields pair lines from
        // dy + field on).
        let start = v - ((v + dy + self.field as usize) & 1).min(v);
        let lines = self.frames.wrapping_mul(V_TOTAL).wrapping_add(start as u64);
        // 113.75 cycles = 455 quarter cycles per raster line.
        ((lines * (H_TOTAL / 2)) & 3) as u8
    }

    /// Genlock (`wreg=5` bit 9, BIOS INT EEh AH=06h AL bit 0): colours
    /// whose palette key bit is clear become transparent.
    pub fn genlock(&self) -> bool {
        self.genlock_ctrl & (1 << 9) != 0
    }

    /// Palette entry `i` has the key bit set (stays visible under genlock).
    pub fn keyed(&self, i: usize) -> bool {
        self.pal_genlock & (1 << i) != 0
    }

    /// Display-bank select (`wreg=5` bit 11) on 128 KB: the upper or lower
    /// 32 KB of the 64 KB that `vram_64k_hi` picks (0xB8000 vs 0xB0000).
    pub fn vram_bank_hi(&self) -> bool {
        self.genlock_ctrl & (1 << 11) != 0
    }

    pub fn screen_dx(&self) -> u16 {
        SCREEN_DX[(self.screenpos_hi & 15) as usize]
    }
    pub fn screen_dy(&self) -> u16 {
        SCREEN_DY[(self.screenpos_hi >> 4) as usize]
    }

    fn calc_intaddr(&self, data: u16) -> u16 {
        let lp = self.large_pixels();
        let hi = (data >> 8) as u8;
        let lo = data as u8;
        let intx_div2: u16 = if lp {
            159u8.wrapping_sub(hi) as u16
        } else {
            (159u8.wrapping_sub(hi) as u16) << 1
        };
        let inty = 199u8.wrapping_sub(lo) as u16;
        let base = if self.ibm_mode() {
            let x_off = if lp { intx_div2 >> 1 } else { intx_div2 >> 2 };
            (inty & 1) * 0x2000 + (inty >> 1) * 80 + x_off
        } else {
            match self.ppb_order() {
                2 => inty * 40 + if lp { intx_div2 >> 2 } else { intx_div2 >> 3 },
                1 => inty * 80 + if lp { intx_div2 >> 1 } else { intx_div2 >> 2 },
                _ => inty * 160 + if lp { intx_div2 } else { intx_div2 >> 1 },
            }
        };
        let a = if self.bank_sel() {
            base.wrapping_add(16000)
        } else {
            base
        };
        a & 0x7FFF
    }

    /// Raster line on which INT2 fires. In interlaced modes the guide's
    /// line 199 is "the 398th (on even line passes) or 399th (on odd line
    /// passes) line displayed".
    pub fn int_scanline(&self) -> u16 {
        let inty = 199i16 - self.intpos_y as i16;
        if (0..=199).contains(&inty) {
            self.active_top() + (inty as u16) * 2
        } else {
            self.active_top() + 398
        }
    }

    pub fn irq_vblank(&self) -> bool {
        (V_VIS as u16..V_VIS as u16 + 3).contains(&self.vcnt)
    }

    pub fn irq_scanline(&self) -> bool {
        self.vcnt == self.int_scanline()
    }

    /// I/O write. `ctrl` = address bit 1 (0x8322).
    pub fn io_write(&mut self, ctrl: bool, sel: u8, data: u16) {
        if ctrl {
            if sel & 1 != 0 {
                self.dispctrl = (self.dispctrl & 0xFF00) | (data & 0x00FF);
            }
            if sel & 2 != 0 {
                self.dispctrl = (self.dispctrl & 0x00FF) | (data & 0xFF00);
            }
            return;
        }
        match self.wreg() {
            0 => self.screenpos_hi = (data >> 8) as u8,
            1 => self.borderidx = ((data >> 8) & 15) as u8,
            2 => {
                self.intpos_y = data as u8;
                self.intaddr = self.calc_intaddr(data);
            }
            4 => {
                let sw = ((data & 3) << 8) | (data >> 8);
                let i = self.borderidx as usize;
                self.palette[i] = sw & 0x1FF;
                if sw & 0x200 != 0 {
                    self.pal_genlock |= 1 << i;
                } else {
                    self.pal_genlock &= !(1 << i);
                }
                self.borderidx = (self.borderidx + 1) & 15;
            }
            5 => {
                if sel & 1 != 0 {
                    self.genlock_ctrl = (self.genlock_ctrl & 0xFF00) | (data & 0x00FF);
                }
                if sel & 2 != 0 {
                    self.genlock_ctrl = (self.genlock_ctrl & 0x00FF) | (data & 0xFF00);
                }
            }
            _ => {}
        }
    }

    /// Word index in the 64K-word VRAM array for VDP port B address `a14`.
    /// A 32 KB machine only has the bank at 0xB8000.
    pub fn scan_word(&self, vram_128k: bool, a14: u16) -> usize {
        let (hi64, hi32) = if vram_128k {
            (self.vram_64k_hi, self.vram_bank_hi())
        } else {
            (true, true)
        };
        (hi64 as usize) << 15 | (hi32 as usize) << 14 | (a14 as usize & 0x3FFF)
    }

    /// I/O read. `vram` is the full 128 KB VRAM (byte array).
    pub fn io_read(&mut self, ctrl: bool, vram: &[u8], vram_128k: bool) -> u16 {
        if ctrl {
            return self.dispctrl;
        }
        match self.rreg() {
            1 => {
                let w = self.scan_word(vram_128k, self.intaddr >> 1) * 2;
                let word = vram[w] as u16 | (vram[w + 1] as u16) << 8;
                let v12 = if self.intaddr & 1 != 0 {
                    word >> 8
                } else {
                    word & 0x0FFF
                };
                let vs = v12 << 4;
                vs.swap_bytes()
            }
            5 => self.genlock_ctrl | 0x0080,
            _ => 0,
        }
    }

    /// Palette entry as 0x00RRGGBB.
    pub fn rgb(&self, idx: u8) -> u32 {
        let p = self.palette[idx as usize & 15] as u32;
        let ex = |c: u32| (c << 5) | (c << 2) | (c >> 1);
        let r = ex(p & 7);
        let g = ex((p >> 3) & 7);
        let b = ex((p >> 6) & 7);
        (r << 16) | (g << 8) | b
    }

    /// Render the current raster line into the framebuffer, then advance
    /// to the next line. Returns true when a new frame starts.
    pub fn end_line(&mut self, vram: &[u8], vram_128k: bool) -> bool {
        let v = self.vcnt as usize;
        if v < V_VIS {
            self.render_line(v, vram, vram_128k);
        }
        self.vcnt += 1;
        if self.vcnt as u64 == V_TOTAL {
            self.vcnt = 0;
            self.frames += 1;
            self.field = self.interlaced() && !self.field;
            return true;
        }
        false
    }

    /// Row word offset and pixel mode for active row `ay`.
    fn layout(&self, ay: usize) -> (usize, u8) {
        // (row word offset, pixel mode, x-unit is half-res?)
        // mode: 0=4bpp, 1=2bpp{0,1,4,5}, 2=2bpp{0,4,8,12}, 3=1bpp{0,1}, 4=1bpp{0,4}, 5=black
        let lp = self.large_pixels();
        let ay_half = ay >> 1;
        if self.ibm_mode() {
            let r = (ay_half & 1) * 4096 + (ay_half >> 1) * 40;
            (r, if lp { 1 } else { 4 })
        } else if lp {
            match (self.interleave(), self.ppb_order()) {
                (false, 0) => (ay_half * 80, 0),
                (false, 1) => (ay_half * 40, 1),
                (false, 2) => (ay_half * 20, 3),
                (true, 0) => (ay * 80, 0),
                (true, 1) => (ay * 40, 1),
                _ => (0, 5),
            }
        } else {
            match (self.interleave(), self.ppb_order()) {
                (false, 0) => (ay_half * 80, 2),
                (false, 1) => (ay_half * 40, 4),
                (true, _) => (ay * 40, 4),
                _ => (0, 5),
            }
        }
    }

    /// The picture's place in memory and its format; `None` in the modes that
    /// show black.
    pub fn display(&self, vram_128k: bool) -> Option<Display> {
        let (bits, width, used): (u32, u32, &[u8]) = match self.layout(0).1 {
            0 => (4, 320, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]),
            1 => (2, 320, &[0, 1, 4, 5]),
            2 => (2, 640, &[0, 4, 8, 12]),
            3 => (1, 320, &[0, 1]),
            4 => (1, 640, &[0, 4]),
            _ => return None,
        };
        let mut colors = [0; 16];
        colors[..used.len()].copy_from_slice(used);
        Some(Display {
            block: 0xA0000 + 2 * self.scan_word(vram_128k, 0) as u32,
            first: if self.bank_sel() { 16000 } else { 0 },
            stride: width * bits / 8,
            rows: if self.interleave() && !self.ibm_mode() { 400 } else { 200 },
            width,
            bits,
            ibm: self.ibm_mode(),
            colors,
        })
    }

    /// Frame-buffer words the display read processor fetches for one
    /// displayed row (0 when the display shows black).
    pub fn fetch_words(&self) -> u64 {
        match self.layout(0).1 {
            0 | 2 => 80,
            1 | 4 => 40,
            3 => 20,
            _ => 0,
        }
    }

    fn render_line(&mut self, v: usize, vram: &[u8], vram_128k: bool) {
        let dx = self.screen_dx() as usize;
        let dy = self.screen_dy() as usize;
        // Interlaced: a field draws every other line (its scan lines fall
        // between the other field's), and the other field's lines stay on
        // screen, as on the CRT's phosphor. Line dy + 2k + field shows
        // real line k: row k of 200-line data or row 2k + field of 400.
        if self.interlaced() && (v + dy) & 1 != self.field as usize {
            return;
        }
        let row = v * H_VIS;
        let active_row = v >= dy && v < dy + 400;
        let ay = if active_row { v - dy } else { 0 };
        let bank_base: usize = if self.bank_sel() { 8000 } else { 0 };
        let base_word = self.scan_word(vram_128k, 0);
        let rd = |a14: usize| -> u16 {
            let w = (base_word | (a14 & 0x3FFF)) * 2;
            // Byte-swapped: even byte holds the leftmost pixels.
            ((vram[w] as u16) << 8) | vram[w + 1] as u16
        };
        let lp = self.large_pixels();
        let (row_off, mode) = self.layout(ay);
        let row_off = bank_base + row_off;
        // Index 16 = the black the display shows in unsupported modes.
        let mut pal: [u32; 17] = std::array::from_fn(|i| if i < 16 { self.rgb(i as u8) } else { 0 });
        // Genlock: unkeyed colours show the external video (black if none).
        let mut clear = [false; 17];
        if self.genlock() {
            for (i, c) in clear.iter_mut().take(16).enumerate() {
                *c = !self.keyed(i);
            }
        }
        let ext = self.ext_video.as_deref().map(|e| &e[row..row + H_VIS]);
        if ext.is_none() {
            for (p, c) in pal.iter_mut().zip(clear.iter_mut()) {
                if *c {
                    *p = 0;
                    *c = false;
                }
            }
        }
        let border = self.borderidx as usize;
        let line = &mut self.frame[row..row + H_VIS];
        for (h, out) in line.iter_mut().enumerate() {
            let idx = if active_row && h >= dx && h < dx + 640 {
                let ax = h - dx;
                let axh = ax >> 1;
                match mode {
                    0 => {
                        let w = rd(row_off + (axh >> 2));
                        let sub = axh & 3;
                        ((w >> (12 - 4 * sub)) & 15) as usize
                    }
                    1 | 2 => {
                        let (word, sub) = if mode == 1 && lp {
                            (axh >> 3, axh & 7)
                        } else {
                            (ax >> 3, ax & 7)
                        };
                        let w = rd(row_off + word);
                        let p2 = ((w >> (14 - 2 * sub)) & 3) as usize;
                        if mode == 1 {
                            [0, 1, 4, 5][p2]
                        } else {
                            p2 << 2
                        }
                    }
                    3 => {
                        let w = rd(row_off + (axh >> 4));
                        ((w >> (15 - (axh & 15))) & 1) as usize
                    }
                    4 => {
                        let w = rd(row_off + (ax >> 4));
                        if (w >> (15 - (ax & 15))) & 1 != 0 {
                            4
                        } else {
                            0
                        }
                    }
                    _ => 16,
                }
            } else {
                border
            };
            *out = match ext {
                Some(e) if clear[idx] => e[h],
                _ => pal[idx],
            };
        }
        if self.composite {
            let phase = self.line_phase(v);
            crate::composite::ntsc_line(&mut self.frame[row..row + H_VIS], dx, phase, &mut self.ntsc);
        }
    }
}

// How the picture is shown, and what genlock gets, belong to the host.
state::state!(Vdp {
    dispctrl, screenpos_hi, intpos_y, intaddr, borderidx, genlock_ctrl,
    vram_64k_hi, pal_genlock, palette, vcnt, frame, frames, field,
} skip {
    ext_video, composite, ntsc,
});

#[cfg(test)]
mod tests {
    use super::*;

    /// `display` finds every pixel that `render_line` draws.
    #[test]
    fn display_matches_the_picture() {
        let vram: Vec<u8> = (0..128 * 1024u32)
            .map(|i| (i.wrapping_mul(0x9E37_79B1) >> 21) as u8)
            .collect();
        let mut shown = 0;
        for mode in 0..128u16 {
            for (big, genlock) in [(false, 0), (true, 0), (true, 1 << 11)] {
                let mut v = Vdp::new();
                v.dispctrl = mode << 8; // bits 8-14: everything about the format
                v.genlock_ctrl = genlock;
                v.palette = std::array::from_fn(|i| i as u16 * 19);
                // Both fields, for the interlaced modes.
                for _ in 0..2 * V_TOTAL {
                    v.end_line(&vram, big);
                }
                let Some(d) = v.display(big) else { continue };
                shown += 1;
                for y in 0..400 {
                    let row = y * d.rows / 400;
                    for x in 0..640 {
                        let px = x * d.width / 640;
                        let a = d.address(row, px * d.bits / 8);
                        let shift = 8 - d.bits - px * d.bits % 8;
                        let p = vram[(a & 0x1FFFF) as usize] >> shift & ((1 << d.bits) - 1);
                        assert_eq!(
                            v.frame[y as usize * H_VIS + x as usize],
                            v.rgb(d.colors[p as usize]),
                            "mode {mode:02X}, {x},{y}"
                        );
                        // In 400-line modes the 32 KB can hold less than the
                        // picture, so an address can be on two rows.
                        if x == 0 && d.rows == 200 {
                            assert_eq!(d.locate(a), Some((row, 0)), "mode {mode:02X}");
                        }
                    }
                }
            }
        }
        assert!(shown > 100, "{shown}");
    }

    #[test]
    fn palette_write_autoincrements() {
        let mut v = Vdp::new();
        v.io_write(true, 3, 0x0001); // wreg = 1
        v.io_write(false, 3, 0x0300); // borderidx = 3
        v.io_write(true, 3, 0x0004); // wreg = 4
        v.io_write(false, 3, 0x0701); // sw = 1_0000_0111 -> B=4 R=7
        assert_eq!(v.palette[3], 0x107);
        assert_eq!(v.borderidx, 4);
    }

    #[test]
    fn genlock_shows_external_video_through_unkeyed_colours() {
        let mut v = Vdp::new();
        let vram = vec![0u8; 0x20000];
        v.io_write(true, 3, 0x0001); // wreg = 1
        v.io_write(false, 3, 0x0000); // borderidx = 0
        v.io_write(true, 3, 0x0004); // wreg = 4
        v.io_write(false, 3, 0x0700); // palette 0 = red, key clear
        v.io_write(true, 3, 0x0001);
        v.io_write(false, 3, 0x0000); // border = 0 again
        let line = |v: &mut Vdp| {
            v.vcnt = 0;
            v.end_line(&vram, false);
            v.frame[0]
        };
        assert_eq!(line(&mut v), 0xFF0000);
        v.io_write(true, 3, 0x0005); // wreg = 5
        v.io_write(false, 3, 0x0200); // genlock on
        assert_eq!(line(&mut v), 0, "no source: transparent shows black");
        v.ext_video = Some(vec![0x123456; H_VIS * V_VIS]);
        assert_eq!(line(&mut v), 0x123456);
        v.io_write(true, 3, 0x0001);
        v.io_write(false, 3, 0x0000);
        v.io_write(true, 3, 0x0004);
        v.io_write(false, 3, 0x0702); // red, key set: opaque
        assert_eq!(line(&mut v), 0xFF0000);
    }

    fn run_frame(v: &mut Vdp, vram: &[u8]) {
        for _ in 0..V_TOTAL {
            v.end_line(vram, false);
        }
    }

    fn set_colour0(v: &mut Vdp, rgb9: u16) {
        v.io_write(true, 3, 0x0001); // wreg = 1
        v.io_write(false, 3, 0x0000); // borderidx = 0
        v.io_write(true, 3, 0x0004); // wreg = 4
        v.io_write(false, 3, (rgb9 & 0xFF) << 8 | rgb9 >> 8);
    }

    #[test]
    fn interlaced_fields_weave() {
        let mut v = Vdp::new();
        let vram = vec![0u8; 0x20000];
        set_colour0(&mut v, 0x007); // red
        run_frame(&mut v, &vram);
        assert!(!v.field, "not interlaced: always the even field");
        v.io_write(true, 3, 0x0080); // interlaced sync (wreg 0)
        set_colour0(&mut v, 0x007);
        v.io_write(true, 3, 0x0084);
        run_frame(&mut v, &vram); // even field, red
        assert!(v.field);
        set_colour0(&mut v, 0x038); // green
        v.io_write(true, 3, 0x0084);
        let dy = v.screen_dy() as usize;
        let even = (dy + 10) * H_VIS;
        let odd = (dy + 11) * H_VIS;
        assert_eq!(v.frame[odd], 0xFF0000);
        run_frame(&mut v, &vram); // odd field, green: only its lines change
        assert!(!v.field);
        assert_eq!(v.frame[even], 0xFF0000);
        assert_eq!(v.frame[odd], 0x00FF00);
    }

    #[test]
    fn interlaced_int_line_moves_down_on_odd_fields() {
        let mut v = Vdp::new();
        let vram = vec![0u8; 0x20000];
        // 640x400 two-colour (interleave bit 11, ppb order 1), as mode 6.
        v.io_write(true, 3, 0x8A00);
        assert!(v.interlaced());
        let even = v.int_scanline();
        run_frame(&mut v, &vram);
        assert!(v.field);
        assert_eq!(v.int_scanline(), even + 1);
        run_frame(&mut v, &vram);
        assert_eq!(v.int_scanline(), even);
    }

    #[test]
    fn int_scanline_default() {
        let v = Vdp::new();
        assert_eq!(v.int_scanline(), 398);
    }
}

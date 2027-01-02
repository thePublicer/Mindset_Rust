//! Graphics Co-Processor (blitter), triggered by an I/O write to 0x8300.
//!
//! Ported from `Mindset_MiSTer/rtl/mindset_gcp.sv` (MAME `mindset.cpp`):
//! reads the mailbox at 0xBFD76/78/7A, executes the 14-word big-endian
//! descriptor for global modes 0x0005/0x0101 (pattern fill, fast word
//! copy, or general bit-shifted ROP blit with masks and transparency),
//! then ORs 0x0700 into the status word at 0xBFD74.
//!
//! Global-mode bit 0x0002 (0x0007, set by INT EFh AH=16h AL bit 2) also
//! raises the GCP interrupt when the command finishes. The FPGA core has
//! no GCP interrupt; this follows the BIOS (see `irq`).
//!
//! Collision detection (packet mode bit 0x0080, set by AH=16h AL bit 1):
//! status bit 0x0400 is raised only if a pixel the blit writes lands on a
//! destination pixel whose old value matches the kmask pattern (`collides`);
//! the FPGA core and MAME set it after every command. Mindset GW-BASIC's
//! object collisions (AT.BAS) are built on it.
//!
//! Right-to-left copies (packet mode bit 0x0020, INT EFh AH=08h DX bits 2/3)
//! are a guess at the real chip that fits the BIOS's packets; the FPGA core
//! and MAME ignore the bit (see `blit`).
//!
//! The blit runs to completion before the triggering OUT finishes (the
//! RTL holds the I/O acknowledge, MAME runs it synchronously). On the board
//! the CPU keeps running during a blit: the GCP's BUSY pin drives the
//! 80186's TEST pin, so the BIOS's WAIT instructions are what stall it.

/// Raw (CPU little-endian) 16-bit memory access at any byte address.
pub trait GcpMem {
    fn rd(&mut self, addr: u32) -> u16;
    fn wr(&mut self, addr: u32, v: u16);
}

#[inline]
fn sw(v: u16) -> u16 {
    v.swap_bytes()
}

#[inline]
fn low_mask(k: u32) -> u16 {
    ((1u32 << k) - 1) as u16
}

#[inline]
fn phys(seg: u16, off: u16) -> u32 {
    (((seg as u32) << 4) + off as u32) & 0xFFFFF
}

#[derive(Default, Debug, Clone, Copy)]
pub struct Packet {
    pub mode: u16,
    pub src_adr: u16,
    pub src_sft: u16,
    pub dst_adr: u16,
    pub dst_sft: u16,
    pub width: u16,
    pub height: u16,
    pub sy: u16,
    pub dy: u16,
    pub rmask: u16,
    pub src_seg: u16,
    pub dst_seg: u16,
    pub wmask: u16,
    pub kmask: u16,
}

/// A finished blit, kept for the debugger.
#[derive(Debug, Clone, Copy)]
pub struct Blit {
    pub packet: Packet,
    pub collided: bool,
}

/// Blits that [`Gcp::recent`] holds: more than a frame has time for, unless
/// they are tiny.
pub const RECENT_BLITS: usize = 512;

#[derive(Default)]
pub struct Gcp {
    pub log: bool,
    /// The last blits, oldest first, while somebody wants to see them.
    pub recent: Option<std::collections::VecDeque<Blit>>,
    pub blits: u64,
    /// The GCP's INTR pin, latched by a command with global-mode bit 0x0002
    /// or by a detected collision, and cleared by any write to port 0x8340.
    /// Schematic (CPU board, bitsavers): the GCP (U43, "RHB") INTR pin is
    /// "-RHB INTR", which goes to the 8042's P1.7 and, NANDed with the
    /// 8042's P2.7 "-KB INTR" (U56), to the 80186's INT3; port 0x8340 is
    /// "-RHB IRST" (U20 decodes 8300 CA / 8320 RP CS / 8340 IRST).
    pub irq: bool,
    /// Set during a collision-detecting blit when a hit is found.
    collided: bool,
    /// A started command whose completion (status bits, interrupt) is
    /// still to be signalled: the status bits to OR in and whether it
    /// raises INTR. `Some` = the GCP is busy.
    pending: Option<(u16, bool)>,
}

impl Gcp {
    /// Run one GCP command. Returns the number of 16-bit memory
    /// operations performed (used to model bus occupancy).
    /// Power-on/reset state: idle, no interrupt.
    pub fn reset(&mut self) {
        self.irq = false;
        self.pending = None;
        self.collided = false;
    }

    /// Start a command and complete it at once (status and interrupt).
    pub fn trigger<M: GcpMem>(&mut self, m: &mut M) -> u32 {
        let ops = self.start(m);
        self.finish(m);
        ops
    }

    /// Whether a started command has not been signalled complete yet
    /// (the GCP's BUSY pin).
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }

    /// Signal completion of the started command: OR its status bits into
    /// the status word and raise INTR if it asks to. No-op when idle.
    pub fn finish<M: GcpMem>(&mut self, m: &mut M) {
        if let Some((bits, irq)) = self.pending.take() {
            let st = m.rd(0xBFD74) | bits;
            m.wr(0xBFD74, st);
            if irq {
                self.irq = true;
            }
        }
    }

    /// Run a command's memory effects now and leave its completion
    /// pending (see `finish`). Returns the 16-bit memory operations it
    /// took, which set how long the GCP stays busy.
    pub fn start<M: GcpMem>(&mut self, m: &mut M) -> u32 {
        self.finish(m);
        let mut ops = 0u32;
        let rd = |m: &mut M, a: u32, ops: &mut u32| {
            *ops += 1;
            m.rd(a)
        };
        let global_mode = sw(rd(m, 0xBFD76, &mut ops));
        let packet_adr = sw(rd(m, 0xBFD78, &mut ops));
        let packet_seg = sw(rd(m, 0xBFD7A, &mut ops));
        self.collided = false;
        let base_mode = global_mode & !0x0002;
        if base_mode == 0x0005 || base_mode == 0x0101 {
            let mut w = [0u16; 14];
            for (i, slot) in w.iter_mut().enumerate() {
                *slot = sw(rd(
                    m,
                    phys(packet_seg, packet_adr.wrapping_add(2 * i as u16)),
                    &mut ops,
                ));
            }
            let p = Packet {
                mode: w[0],
                src_adr: w[1],
                src_sft: w[2],
                dst_adr: w[3],
                dst_sft: w[4],
                width: w[5],
                height: w[6],
                sy: w[7],
                dy: w[8],
                rmask: w[9],
                src_seg: w[10],
                dst_seg: w[11],
                wmask: w[12],
                kmask: w[13],
            };
            if self.log {
                eprintln!(
                    "GCP: gmode={global_mode:04X} pkt={packet_seg:04X}:{packet_adr:04X} {p:04X?}"
                );
            }
            ops += self.blit(m, &p);
            self.blits += 1;
            if let Some(r) = &mut self.recent {
                if r.len() == RECENT_BLITS {
                    r.pop_front();
                }
                r.push_back(Blit {
                    packet: p,
                    collided: self.collided,
                });
            }
            if self.log && p.mode & 0x0080 != 0 {
                eprintln!(
                    "GCP: collision {}",
                    if self.collided { "hit" } else { "miss" }
                );
            }
        } else if self.log {
            eprintln!(
                "GCP: gmode={global_mode:04X} pkt={packet_seg:04X}:{packet_adr:04X} (unhandled)"
            );
        }
        // 0x0100 | 0x0200: done (the BIOS waits on 0x0200); 0x0400: collision.
        // Raw CPU word, so these are the high byte of the big-endian status.
        let bits = 0x0300 | if self.collided { 0x0400 } else { 0 };
        // The Developer's Guide: "The system makes a collision interrupt call
        // at the end of a BLT operation that caused a collision", whether or
        // not the task-done interrupt is on; the BIOS records GCP WAIT's
        // per-blit collision bits only in that interrupt (F800:3ED0).
        let irq = global_mode & 0x0002 != 0 || self.collided;
        self.pending = Some((bits, irq));
        ops + 2
    }

    fn blit<M: GcpMem>(&mut self, m: &mut M, p: &Packet) -> u32 {
        let mut ops = 0u32;
        // Right to left. GUESS: no document describes this bit and nobody has
        // checked it on a real chip. What is known is the BIOS's side: it sets
        // the bit for right-to-left copies and then gives the addresses of the
        // words that hold the right-hand pixels, but still the shifts of the
        // left edge.
        let leftward = p.mode & (1 << 5) != 0;
        if p.mode & (1 << 9) != 0 {
            // Pattern fill: copy one raw word width/2 times.
            let n = p.width >> 1;
            let mut dst = p.dst_adr;
            for _ in 0..n {
                let t = m.rd(phys(p.src_seg, p.src_adr));
                m.wr(phys(p.dst_seg, dst), t);
                dst = dst.wrapping_add(2);
                ops += 2;
            }
            return ops;
        }
        if p.mode & (1 << 14) != 0 {
            // Fast word copy.
            let nw = ((p.width as u32 + 15) >> 4) as u16;
            if p.height == 0 || nw == 0 {
                return 0;
            }
            let step = if leftward { 2u16.wrapping_neg() } else { 2 };
            let (mut sa, mut da) = (p.src_adr, p.dst_adr);
            for _ in 0..p.height {
                let (mut sc, mut dc) = (sa, da);
                for _ in 0..nw {
                    let t = m.rd(phys(p.src_seg, sc));
                    m.wr(phys(p.dst_seg, dc), t);
                    sc = sc.wrapping_add(step);
                    dc = dc.wrapping_add(step);
                    ops += 2;
                }
                sa = sa.wrapping_add(p.sy);
                da = da.wrapping_add(p.dy);
            }
            return ops;
        }

        // General bit-shifted ROP blit.
        let dsft = (p.dst_sft & 15) as u32;
        let wrot = (((p.wmask as u32) << 16 | p.wmask as u32) >> (15 - dsft)) as u16;
        let awmask = wrot;
        let sft_p1 = dsft + 1;
        let (swmask, mwmask, ewmask);
        if p.dst_sft >= p.width {
            let end_k = ((dsft as u16).wrapping_sub(p.width & 15) & 15) as u32 + 1;
            swmask = low_mask(sft_p1) & !low_mask(end_k) & awmask;
            mwmask = awmask;
            ewmask = swmask;
        } else {
            let end_k = ((dsft as u16).wrapping_sub(p.width & 15).wrapping_add(1) & 15) as u32;
            swmask = low_mask(sft_p1) & awmask;
            mwmask = awmask;
            ewmask = !low_mask(end_k) & awmask;
        }
        let preload = p.dst_sft > p.src_sft;
        let shift_r = ((p.src_sft & 15) as u32).wrapping_sub(dsft) & 15;
        let nw = ((p.width as u32 + (15 - dsft) + 15) >> 4) as u16;
        if p.height == 0 || nw == 0 {
            return 0;
        }
        let src_inc = p.mode & (1 << 8) != 0;
        let rop = (p.mode >> 2) & 7;
        let transparent = p.mode & (1 << 6) != 0;
        let bpp = (p.mode >> 11) & 3;
        let detect = p.mode & (1 << 7) != 0;
        let all_except = p.mode & (1 << 10) != 0;

        let (mut sa, mut da) = (p.src_adr, p.dst_adr);
        if leftward {
            // Go back to the left-hand words. Each source line is then read
            // completely before any of it is written, which gives an
            // overlapping copy to the right the result of a right-to-left
            // one. The real chip more likely works through the line backwards.
            let back = |sft: u16| {
                let words = (p.width.max(1) as u32 - 1 + (15 - (sft & 15) as u32)) >> 4;
                (2 * words) as u16
            };
            if src_inc {
                sa = sa.wrapping_sub(back(p.src_sft));
            }
            da = da.wrapping_sub(back(p.dst_sft));
        }
        let src_step = if src_inc { 2 } else { 0 };
        let mut line: Vec<u16> = Vec::new();
        for _ in 0..p.height {
            let (mut sc, mut dc) = (sa, da);
            if leftward {
                line.clear();
                line.extend((0..nw as u32 + preload as u32).map(|i| {
                    let off = sa.wrapping_add((i * src_step as u32) as u16);
                    m.rd(phys(p.src_seg, off))
                }));
            }
            let mut buffered = line.iter();
            // The next source word, from the line buffer if there is one.
            let mut next_src = |m: &mut M| {
                let w = match buffered.next() {
                    Some(&w) => w,
                    None => m.rd(phys(p.src_seg, sc)),
                };
                sc = sc.wrapping_add(src_step);
                sw(w)
            };
            let mut cmask = swmask;
            let mut prev: u16 = 0;
            if preload {
                prev = next_src(m);
                ops += 1;
            }
            let mut wc = nw;
            loop {
                let cur = next_src(m);
                let shifted = ((((prev as u32) << 16) | cur as u32) >> shift_r) as u16;
                prev = cur;
                let s = shifted & p.rmask;
                let dst = sw(m.rd(phys(p.dst_seg, dc)));
                let blend = match rop {
                    0 => s,
                    1 => s & dst,
                    2 => s | dst,
                    3 => s ^ dst,
                    4 => !s,
                    5 => !s & dst,
                    6 => !s | dst,
                    _ => !s ^ dst,
                };
                let eff = if transparent {
                    cmask & tmask(s, bpp)
                } else {
                    cmask
                };
                if detect && !self.collided && collides(dst, eff, bpp, p.kmask, all_except) {
                    self.collided = true;
                }
                m.wr(phys(p.dst_seg, dc), sw((dst & !eff) | (blend & eff)));
                ops += 3;
                if wc == 1 {
                    break;
                }
                wc -= 1;
                dc = dc.wrapping_add(2);
                cmask = if wc == 1 { ewmask } else { mwmask };
            }
            if src_inc {
                sa = sa.wrapping_add(p.sy);
            }
            da = da.wrapping_add(p.dy);
        }
        ops
    }
}

/// Whether any pixel written (`eff`) lands on an old destination pixel that
/// matches the collision pattern: the kmask's high nibble is the mask (0 bits
/// are "don't care") and its low nibble the pattern, from INT EFh AH=12h's BH
/// and BL (Software Developer's Guide, SET COLLISION PATTERN).
/// `all_except` (mode bit 0x0400, AH=12h AL=1, the ISV Toolkit Guide's
/// "all-except mode") reports pixels that do not match instead.
fn collides(dst: u16, eff: u16, bpp: u16, kmask: u16, all_except: bool) -> bool {
    let (w, unit) = match bpp {
        0 => (1, 1u16),
        1 => (2, 0b11),
        2 => (4, 0xF),
        _ => (8, 0xFF),
    };
    let (mask, val) = ((kmask >> 8) & 0xF & unit, kmask & 0xF & unit);
    let mut i = 0;
    while i < 16 {
        if (eff >> i) & unit != 0 && ((((dst >> i) ^ val) & mask == 0) != all_except) {
            return true;
        }
        i += w;
    }
    false
}

/// Transparency mask: a pixel is opaque if any of its bits are set.
fn tmask(s: u16, bpp: u16) -> u16 {
    let (w, unit) = match bpp {
        0 => return s,
        1 => (2, 0b11u16),
        2 => (4, 0xF),
        _ => (8, 0xFF),
    };
    let mut out = 0;
    let mut i = 0;
    while i < 16 {
        if (s >> i) & unit != 0 {
            out |= unit << i;
        }
        i += w;
    }
    out
}

state::state!(Gcp {
    blits, irq, collided, pending,
} skip {
    log, recent,
});

#[cfg(test)]
mod tests {
    use super::*;

    struct Flat(Vec<u8>);
    impl GcpMem for Flat {
        fn rd(&mut self, a: u32) -> u16 {
            self.0[a as usize] as u16 | (self.0[a as usize + 1] as u16) << 8
        }
        fn wr(&mut self, a: u32, v: u16) {
            self.0[a as usize] = v as u8;
            self.0[a as usize + 1] = (v >> 8) as u8;
        }
    }

    fn put_be(m: &mut Flat, a: usize, v: u16) {
        m.0[a] = (v >> 8) as u8;
        m.0[a + 1] = v as u8;
    }

    #[test]
    fn aligned_copy_blit_sets_status() {
        let mut m = Flat(vec![0; 0x100000]);
        put_be(&mut m, 0xBFD76, 0x0005);
        put_be(&mut m, 0xBFD78, 0x0000);
        put_be(&mut m, 0xBFD7A, 0x1000); // packet at 0x10000
                                         // mode=src inc (bit 8), ROP copy; 32 px wide, 1 row, shifts 15/15
        let pkt = [
            0x0100, 0x0000, 15, 0x0000, 15, 32, 1, 0, 0, 0xFFFF, 0x2000, 0x3000, 0xFFFF, 0,
        ];
        for (i, w) in pkt.iter().enumerate() {
            put_be(&mut m, 0x10000 + 2 * i, *w);
        }
        m.0[0x20000..0x20004].copy_from_slice(&[0x12, 0x34, 0x56, 0x78]);
        Gcp::default().trigger(&mut m);
        assert_eq!(&m.0[0x30000..0x30004], &[0x12, 0x34, 0x56, 0x78]);
        assert_eq!(m.0[0xBFD75] & 0x07, 0x03);
    }

    #[test]
    fn interrupt_mode_blits_and_raises_irq() {
        for (gmode, irq) in [
            (0x0005, false),
            (0x0007, true),
            (0x0103, true),
            (0x0501, false),
        ] {
            let mut m = Flat(vec![0; 0x100000]);
            put_be(&mut m, 0xBFD76, gmode);
            put_be(&mut m, 0xBFD7A, 0x1000);
            let pkt = [
                0x0100, 0x0000, 15, 0x0000, 15, 32, 1, 0, 0, 0xFFFF, 0x2000, 0x3000, 0xFFFF, 0,
            ];
            for (i, w) in pkt.iter().enumerate() {
                put_be(&mut m, 0x10000 + 2 * i, *w);
            }
            m.0[0x20000..0x20004].copy_from_slice(&[0x12, 0x34, 0x56, 0x78]);
            let mut g = Gcp::default();
            g.trigger(&mut m);
            let copied = gmode != 0x0501;
            assert_eq!(m.0[0x30000] == 0x12, copied, "gmode {gmode:04X}");
            assert_eq!(g.irq, irq, "gmode {gmode:04X}");
            assert!(!g.collided);
        }
    }

    /// Copy `width` pixels (1 bpp) from bit `sx` to bit `dx` of the same
    /// three lines (16 bytes each), with a packet as the BIOS builds it.
    /// Returns the lines before and after.
    fn copy_onto_itself(mode: u16, sx: u16, dx: u16, width: u16) -> [Vec<u8>; 2] {
        let mut m = Flat(vec![0; 0x100000]);
        put_be(&mut m, 0xBFD76, 0x0005);
        put_be(&mut m, 0xBFD7A, 0x1000);
        // The word of the right-hand pixel for a right-to-left copy, else of
        // the left-hand one; the shift is that of the left edge either way.
        let adr = |x: u16| {
            let last = if mode & 0x20 != 0 { width - 1 } else { 0 };
            (x + last) / 16 * 2
        };
        let pkt = [
            mode,
            adr(sx),
            15 - sx % 16,
            adr(dx),
            15 - dx % 16,
            width,
            3,
            16,
            16,
            0xFFFF,
            0x2000,
            0x2000,
            0xFFFF,
            0,
        ];
        for (i, w) in pkt.iter().enumerate() {
            put_be(&mut m, 0x10000 + 2 * i, *w);
        }
        for i in 0..48 {
            m.0[0x20000 + i] = (i as u8).wrapping_mul(0x6D) ^ 0x35;
        }
        let before = m.0[0x20000..0x20030].to_vec();
        Gcp::default().trigger(&mut m);
        [before, m.0[0x20000..0x20030].to_vec()]
    }

    /// What `copy_onto_itself` must give, pixel by pixel.
    fn copied(before: &[u8], sx: u16, dx: u16, width: u16) -> Vec<u8> {
        let mut want = before.to_vec();
        for y in 0..3 {
            for i in 0..width as usize {
                let (s, d) = (sx as usize + i, dx as usize + i);
                let bit = before[16 * y + s / 8] >> (7 - s % 8) & 1;
                let byte = &mut want[16 * y + d / 8];
                *byte = *byte & !(0x80 >> (d % 8)) | bit << (7 - d % 8);
            }
        }
        want
    }

    #[test]
    fn right_to_left_copy_keeps_overlapping_source() {
        for sx in 0..18 {
            for dx in sx..sx + 34 {
                for width in [1, 2, 15, 16, 17, 31, 32, 33, 38, 60] {
                    let [before, after] = copy_onto_itself(0x0120, sx, dx, width);
                    assert_eq!(
                        after,
                        copied(&before, sx, dx, width),
                        "from {sx} to {dx}, width {width}"
                    );
                }
            }
        }
        // Without the bit the source is overwritten before it is read.
        let [before, after] = copy_onto_itself(0x0100, 0, 16, 60);
        assert_ne!(after, copied(&before, 0, 16, 60));
    }

    #[test]
    fn right_to_left_fast_copy() {
        let [before, after] = copy_onto_itself(0x4120, 0, 16, 64);
        assert_eq!(after, copied(&before, 0, 16, 64));
    }

    /// 1 bpp transparent copy with collision detection over a destination
    /// word, as GW-BASIC does (mode 01C0, kmask 0101).
    fn collision_run(src: u16, dst: u16, mode: u16, kmask: u16) -> bool {
        let mut m = Flat(vec![0; 0x100000]);
        put_be(&mut m, 0xBFD76, 0x0005);
        put_be(&mut m, 0xBFD7A, 0x1000);
        let pkt = [
            mode, 0x0000, 15, 0x0000, 15, 16, 1, 0, 0, 0xFFFF, 0x2000, 0x3000, 0xFFFF, kmask,
        ];
        for (i, w) in pkt.iter().enumerate() {
            put_be(&mut m, 0x10000 + 2 * i, *w);
        }
        put_be(&mut m, 0x20000, src);
        put_be(&mut m, 0x30000, dst);
        let mut g = Gcp::default();
        g.trigger(&mut m);
        let hit = m.0[0xBFD75] & 0x04 != 0;
        // A collision raises the GCP interrupt even without global mode 0007.
        assert_eq!(g.irq, hit);
        hit
    }

    #[test]
    fn collision_detection() {
        // Shapes that overlap in one pixel collide; disjoint ones do not.
        assert!(collision_run(0x0F00, 0x0100, 0x01C0, 0x0101));
        assert!(!collision_run(0x0F00, 0x00F0, 0x01C0, 0x0101));
        // Transparent source pixels are not written, so they cannot collide.
        assert!(!collision_run(0x0000, 0xFFFF, 0x01C0, 0x0101));
        // Without the detect bit (0x0080) nothing is reported.
        assert!(!collision_run(0x0F00, 0x0100, 0x0140, 0x0101));
        // All-except mode (0x0400): a hit where a written pixel lands on a
        // destination pixel that does NOT match.
        assert!(collision_run(0x0F00, 0x0100, 0x05C0, 0x0101));
        assert!(!collision_run(0x0F00, 0x0F00, 0x05C0, 0x0101));
        // Mask 0 matches everything: always a hit, never in all-except mode.
        assert!(collision_run(0x0F00, 0x0000, 0x01C0, 0x0000));
        assert!(!collision_run(0x0F00, 0x0000, 0x05C0, 0x0000));
    }

    #[test]
    fn start_defers_status_and_interrupt() {
        let mut m = Flat(vec![0; 0x100000]);
        put_be(&mut m, 0xBFD76, 0x0007);
        put_be(&mut m, 0xBFD7A, 0x1000);
        let pkt = [
            0x0100, 0x0000, 15, 0x0000, 15, 32, 1, 0, 0, 0xFFFF, 0x2000, 0x3000, 0xFFFF, 0,
        ];
        for (i, w) in pkt.iter().enumerate() {
            put_be(&mut m, 0x10000 + 2 * i, *w);
        }
        m.0[0x20000] = 0x12;
        let mut g = Gcp::default();
        g.start(&mut m);
        // Memory effects at once; status and INTR only on completion.
        assert_eq!(m.0[0x30000], 0x12);
        assert!(g.busy() && !g.irq);
        assert_eq!(m.0[0xBFD75], 0);
        g.finish(&mut m);
        assert!(!g.busy() && g.irq);
        assert_eq!(m.0[0xBFD75] & 0x03, 0x03);
    }

    #[test]
    fn tmask_2bpp() {
        assert_eq!(tmask(0b0100_0000_0000_0001, 1), 0b1100_0000_0000_0011);
    }
}

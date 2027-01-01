//! Looking into the machine: its memory and the state of its graphics as
//! text. Nothing here changes the machine.

use std::fmt::Write;

use crate::gcp::Packet;
use crate::Machine;

/// The names of `cpu.regs`.
pub const REGS: [&str; 8] = ["AX", "CX", "DX", "BX", "SP", "BP", "SI", "DI"];
/// The names of `cpu.sregs`.
pub const SREGS: [&str; 4] = ["ES", "CS", "SS", "DS"];

/// A real-mode address as the processor's bus sees it.
pub fn linear(seg: u16, off: u16) -> u32 {
    (((seg as u32) << 4) + off as u32) & 0xFFFFF
}

/// The flags that are set, by letter; `-` for the others.
pub fn flags(f: u16) -> String {
    let bits = [11, 10, 9, 8, 7, 6, 4, 2, 0];
    "ODITSZAPC"
        .chars()
        .zip(bits)
        .map(|(c, b)| if f >> b & 1 != 0 { c } else { '-' })
        .collect()
}

/// The whole address space as the processor reads it: 1 MB.
pub fn memory(m: &Machine) -> Vec<u8> {
    (0..1 << 20).map(|a| m.board.peek(a)).collect()
}

/// The first place after `from` (going round at the end) that holds `what`.
/// `any_case`: small and capital letters are the same.
pub fn find(m: &Machine, from: u32, what: &[u8], any_case: bool) -> Option<u32> {
    let mem = memory(m);
    let same = |a: &u8, b: &u8| a == b || any_case && a.eq_ignore_ascii_case(b);
    if what.is_empty() {
        return None;
    }
    (1..=1u32 << 20).map(|d| (from + d) & 0xFFFFF).find(|&a| {
        mem[a as usize..]
            .get(..what.len())
            .is_some_and(|s| s.iter().zip(what).all(|(a, b)| same(a, b)))
    })
}

impl Packet {
    /// Bits per pixel.
    pub fn bits(&self) -> u32 {
        1 << ((self.mode >> 11) & 3)
    }

    pub fn src(&self) -> u32 {
        linear(self.src_seg, self.src_adr)
    }

    pub fn dst(&self) -> u32 {
        linear(self.dst_seg, self.dst_adr)
    }

    /// Copies one word over and over in a line instead of a rectangle.
    pub fn fills(&self) -> bool {
        self.mode & (1 << 9) != 0
    }

    /// One line for a list of blits.
    pub fn describe(&self) -> String {
        if self.fills() {
            return format!("{:05X}>{:05X} fill {} bytes", self.src(), self.dst(), self.width);
        }
        let rop = ["copy", "and", "or", "xor", "not", "not and", "not or", "not xor"]
            [(self.mode >> 2 & 7) as usize];
        let fast = self.mode & (1 << 14) != 0;
        let mut s = format!(
            "{:05X}>{:05X} {}x{} {}bpp {}",
            self.src(),
            self.dst(),
            self.width as u32 / self.bits(),
            self.height,
            self.bits(),
            if fast { "fast copy" } else { rop },
        );
        if !fast && self.mode & (1 << 6) != 0 {
            s.push_str(" transparent");
        }
        s
    }
}

/// The processor, the display and the last blits, for a text file.
pub fn report(m: &Machine) -> String {
    let (c, b) = (&m.cpu.cpu, &m.board);
    let v = &b.vdp;
    let mut s = String::new();
    // Writing to a String cannot fail.
    let _ = writeln!(s, "Frame {}, line {}", v.frames, v.vcnt);
    let _ = writeln!(s, "\nProcessor");
    for (n, r) in REGS.iter().zip(c.regs).chain(SREGS.iter().zip(c.sregs)) {
        let _ = write!(s, "{n}={r:04X} ");
    }
    let _ = writeln!(s, "IP={:04X} flags={}", c.ip, flags(c.flags));
    let _ = writeln!(
        s,
        "{} instructions{}",
        c.instructions,
        if c.halted { ", halted" } else { "" }
    );
    let _ = writeln!(s, "\nDisplay");
    match v.display(b.vram_128k) {
        Some(d) => {
            let _ = writeln!(
                s,
                "{}x{}, {} bits a pixel, from {:05X}, {} bytes a row{}",
                d.width,
                d.rows,
                d.bits,
                d.block + d.first,
                d.stride,
                if d.ibm { ", odd rows 8 KB later" } else { "" }
            );
        }
        None => s.push_str("black (unsupported mode)\n"),
    }
    let _ = writeln!(
        s,
        "control={:04X} position={},{} border={} interlaced={} genlock={} fixed phase={}",
        v.dispctrl,
        v.screen_dx(),
        v.screen_dy(),
        v.borderidx,
        v.interlaced(),
        v.genlock(),
        v.fixed_phase()
    );
    let _ = writeln!(s, "\nPalette (RGB, * = key bit)");
    for i in 0..16 {
        let key = if v.keyed(i) { "*" } else { "" };
        let _ = writeln!(s, "{i:2} {:06X}{key}", v.rgb(i as u8));
    }
    let _ = writeln!(s, "\nBlits: {} since the start", b.gcp.blits);
    for g in b.gcp.recent.iter().flatten() {
        let hit = if g.collided { " collision" } else { "" };
        let _ = writeln!(s, "{}{hit}", g.packet.describe());
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, RomSet};

    fn machine() -> Machine {
        let roms = RomSet::from_boot_bytes(&[0x90; 38 * 1024]).unwrap();
        Machine::new(&roms, &Config::default())
    }

    #[test]
    fn memory_is_read_found_and_changed() {
        let mut m = machine();
        for (i, c) in b"Vyper".iter().enumerate() {
            assert!(m.board.poke(0x1FFF + i as u32, *c));
        }
        assert_eq!(&memory(&m)[0x1FFF..0x2004], b"Vyper");
        assert_eq!(find(&m, 0, b"Vyper", false), Some(0x1FFF));
        assert_eq!(find(&m, 0, b"vyper", false), None);
        // From the place itself: once round and back to it.
        assert_eq!(find(&m, 0x1FFF, b"vYPER", true), Some(0x1FFF));
        assert!(m.board.poke(0xB8001, 0x12) && m.board.vram[0x18001] == 0x12);
        // ROM and empty places stay as they are.
        assert!(!m.board.poke(0xFFFF0, 0x12) && !m.board.poke(0x90000, 0x12));
        assert_eq!(m.board.peek(0xFFFF0), 0x90);
        let areas = [0x10, 0x500, 0x50000, 0xB8000, 0xBFD76, 0xFFFF0];
        assert_eq!(
            areas.map(|a| m.board.area(a)),
            [
                "interrupt table",
                "system RAM",
                "nothing here",
                "screen memory",
                "GCP mailbox",
                "system ROM"
            ]
        );
    }

    #[test]
    fn report_says_what_is_shown() {
        let mut m = machine();
        m.board.vdp.dispctrl = 0x0100;
        m.board.gcp.recent = Some(Default::default());
        let s = report(&m);
        assert!(s.contains("320x200, 4 bits a pixel, from B8000, 160 bytes a row"), "{s}");
        assert_eq!(flags(0x0A41), "O-I--Z--C");
    }
}

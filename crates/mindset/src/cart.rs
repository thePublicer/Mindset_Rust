//! Front cartridge slots, ported from the `mindset_top.sv` cart decode.
//!
//! | Slot | ROM / pure NVRAM            | Hybrid NVRAM (ROM + NVRAM)   |
//! |------|-----------------------------|------------------------------|
//! | 1    | 0x80000-0x8FFFF (64 KB)     | 0x90000, 4 KB mirrored ×16   |
//! | 2    | 0xC0000-0xCFFFF (32 KB ×2)  | 0xD0000, 4 KB mirrored ×16   |
//!
//! * ROM only: the ROM window is read-only.
//! * NVRAM only ("pure"): the whole ROM window is battery-backed RAM.
//! * ROM + NVRAM ("hybrid"): ROM at the base, a 4 KB RAM in the next 64 KB.
//!
//! Like the FPGA's BRAMs, a ROM shorter than the window is zero-padded, not
//! mirrored.
//!
//! The slots decode 128 KB each (Developer's Guide memory map; the board's
//! cart ready generator covers 80000h-9FFFFh and C0000h-DFFFFh), so a ROM
//! too big for the window grows it to 64 KB and carries on in the upper
//! 64 KB (`upper`), where a hybrid cart has its NVRAM: the 128 KB Video
//! Titler cart runs from slot 2 this way. The FPGA core decodes 64 / 32 KB.

pub const HYBRID_NV_SIZE: usize = 4096;

#[derive(Clone, Debug)]
pub struct Cart {
    /// ROM window contents (64 KB for slot 1, 32 KB for slot 2).
    pub data: Vec<u8>,
    /// 4 KB hybrid NVRAM.
    pub nv: Vec<u8>,
    /// ROM beyond the first 64 KB, in the slot's upper 64 KB.
    pub upper: Option<Vec<u8>>,
    pub rom_loaded: bool,
    pub nvram_en: bool,
    /// Set when the CPU writes NVRAM (for saving on exit).
    pub dirty: bool,
}

impl Cart {
    pub fn new(size: usize) -> Self {
        Cart {
            data: vec![0; size],
            nv: vec![0; HYBRID_NV_SIZE],
            upper: None,
            rom_loaded: false,
            nvram_en: false,
            dirty: false,
        }
    }

    pub fn size(&self) -> usize {
        self.data.len()
    }

    /// Load a flat ROM image (zero-padded to the window). Both slots decode
    /// 128 KB (Developer's Guide memory map), so a ROM too big for the
    /// window grows it to 64 KB and carries on in the slot's upper 64 KB.
    pub fn load_rom(&mut self, rom: &[u8]) -> Result<(), String> {
        if rom.len() > 0x20000 {
            return Err(format!(
                "cartridge ROM is {} bytes; a slot holds 128 KB",
                rom.len()
            ));
        }
        let (low, high) = rom.split_at(rom.len().min(0x10000));
        if low.len() > self.size() {
            self.data.resize(0x10000, 0);
        }
        self.data.fill(0);
        self.data[..low.len()].copy_from_slice(low);
        self.upper = (!high.is_empty()).then(|| {
            let mut u = vec![0; 0x10000];
            u[..high.len()].copy_from_slice(high);
            u
        });
        self.rom_loaded = true;
        Ok(())
    }

    /// Bytes that persist across power cycles: the whole window for a
    /// pure NVRAM cart, the 4 KB RAM for a hybrid one.
    pub fn nvram(&self) -> Option<&[u8]> {
        match (self.nvram_en, self.rom_loaded) {
            (false, _) => None,
            (true, false) => Some(&self.data),
            (true, true) => Some(&self.nv),
        }
    }

    /// Restore saved NVRAM (shorter files are zero-padded).
    pub fn load_nvram(&mut self, d: &[u8]) {
        let buf = if self.rom_loaded {
            &mut self.nv
        } else {
            &mut self.data
        };
        let n = d.len().min(buf.len());
        buf[..n].copy_from_slice(&d[..n]);
    }

    /// Read the word at `a` in the slot's 64 KB ROM window (`hybrid` =
    /// the NVRAM window above it). `None` when nothing answers.
    pub fn read(&self, a: u32, hybrid: bool) -> Option<u16> {
        let (buf, i) = self.locate(a, hybrid)?;
        Some(buf[i] as u16 | (buf[i + 1] as u16) << 8)
    }

    pub fn write(&mut self, a: u32, hybrid: bool, lo: bool, hi: bool, d: u16) {
        let writable = if hybrid {
            self.rom_loaded && self.nvram_en && self.upper.is_none()
        } else {
            !self.rom_loaded && self.nvram_en
        };
        if !writable {
            return;
        }
        let i = if hybrid {
            (a as usize) & (HYBRID_NV_SIZE - 2)
        } else {
            (a as usize) & (self.size() - 2)
        };
        let buf = if hybrid { &mut self.nv } else { &mut self.data };
        if lo {
            buf[i] = d as u8;
        }
        if hi {
            buf[i + 1] = (d >> 8) as u8;
        }
        self.dirty = true;
    }

    fn locate(&self, a: u32, hybrid: bool) -> Option<(&[u8], usize)> {
        if let (true, Some(u)) = (hybrid, &self.upper) {
            return Some((&u[..], (a as usize) & 0xFFFE));
        }
        if hybrid {
            (self.rom_loaded && self.nvram_en)
                .then(|| (&self.nv[..], (a as usize) & (HYBRID_NV_SIZE - 2)))
        } else {
            (self.rom_loaded || self.nvram_en)
                .then(|| (&self.data[..], (a as usize) & (self.size() - 2)))
        }
    }
}

/// Interleave split even (LO) / odd (HI) cartridge EPROMs.
pub fn interleave(lo: &[u8], hi: &[u8]) -> Vec<u8> {
    lo.iter().zip(hi).flat_map(|(l, h)| [*l, *h]).collect()
}

impl state::State for Cart {
    /// A ROM is not part of the state, only the battery-backed RAM.
    fn state(&mut self, io: &mut state::Io) {
        io.tag("Cart nvram dirty");
        match (self.nvram_en, self.rom_loaded) {
            (false, _) => {}
            (true, false) => io.bytes(&mut self.data),
            (true, true) => io.bytes(&mut self.nv),
        }
        state::State::state(&mut self.dirty, io);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rom_is_read_only_and_zero_padded() {
        let mut c = Cart::new(0x8000);
        c.load_rom(&[0x55, 0xAA]).unwrap();
        c.write(0, false, true, true, 0x1234);
        assert_eq!(c.read(0, false), Some(0xAA55));
        assert_eq!(c.read(0x10, false), Some(0));
        assert_eq!(c.read(0x8000, false), Some(0xAA55)); // 32 KB mirror in 64 KB
        assert_eq!(c.read(0, true), None);
        assert!(!c.dirty);
    }

    #[test]
    fn rom_over_64k_fills_the_upper_half() {
        let mut c = Cart::new(0x10000);
        let mut rom = vec![0u8; 0x18000];
        rom[0] = 0x11;
        rom[0x10000] = 0x22;
        c.load_rom(&rom).unwrap();
        assert_eq!(c.read(0, false), Some(0x11));
        assert_eq!(c.read(0, true), Some(0x22));
        assert_eq!(c.read(0xFFFE, true), Some(0)); // zero-padded
        c.nvram_en = true;
        c.write(0, true, true, true, 0x1234); // ROM, not NVRAM
        assert_eq!(c.read(0, true), Some(0x22));
        assert!(Cart::new(0x10000).load_rom(&vec![0; 0x20002]).is_err());
        // Slot 2's 32 KB window grows to 64 KB for a bigger ROM.
        let mut c2 = Cart::new(0x8000);
        rom[0x8000] = 0x33;
        c2.load_rom(&rom).unwrap();
        assert_eq!(c2.read(0x8000, false), Some(0x33));
        assert_eq!(c2.read(0, true), Some(0x22));
    }

    #[test]
    fn pure_and_hybrid_nvram() {
        let mut c = Cart::new(0x10000);
        assert_eq!(c.read(0, false), None);
        c.nvram_en = true;
        c.write(0x1234, false, true, false, 0xBEEF);
        assert_eq!(c.read(0x1234, false), Some(0x00EF));
        assert_eq!(c.nvram().unwrap().len(), 0x10000);

        let mut h = Cart::new(0x10000);
        h.load_rom(&[1, 2]).unwrap();
        h.nvram_en = true;
        h.write(0x0002, true, true, true, 0x5678);
        assert_eq!(h.read(0x3002, true), Some(0x5678)); // 4 KB mirror
        assert_eq!(h.read(0, false), Some(0x0201));
        assert_eq!(h.nvram().unwrap().len(), HYBRID_NV_SIZE);
        assert!(h.dirty);
    }
}

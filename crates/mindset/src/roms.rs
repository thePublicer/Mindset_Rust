//! ROM set loading.
//!
//! Accepts either a MiSTer-style `boot.rom` (38 KB M1001 / 70 KB
//! Mindset II, layout per `Mindset_MiSTer/docs/ROM_AND_STORAGE.md`) or the
//! individual MAME dumps (interleaved even/odd BIOS + three 2 KB MCU ROMs).

use std::fmt;
use std::path::Path;

pub struct RomSet {
    /// 32 KB (M1001) or 64 KB (Mindset II) BIOS, CPU byte order.
    pub bios: Vec<u8>,
    pub sys_mcu: Vec<u8>,
    pub snd_mcu: Vec<u8>,
    pub kbd_mcu: Vec<u8>,
}

#[derive(Debug)]
pub enum RomError {
    Io(String, std::io::Error),
    BadSize(String, usize),
}

impl fmt::Display for RomError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            RomError::Io(p, e) => write!(f, "{p}: {e}"),
            RomError::BadSize(p, n) => write!(
                f,
                "{p}: unexpected size {n} bytes (boot.rom must be 38912 or 71680 bytes)"
            ),
        }
    }
}

impl std::error::Error for RomError {}

fn read(p: &Path) -> Result<Vec<u8>, RomError> {
    std::fs::read(p).map_err(|e| RomError::Io(p.display().to_string(), e))
}

/// Interleave even (low) / odd (high) byte EPROM dumps.
pub fn interleave(lo: &[u8], hi: &[u8]) -> Vec<u8> {
    lo.iter().zip(hi).flat_map(|(a, b)| [*a, *b]).collect()
}

impl RomSet {
    pub fn is_mindset2(&self) -> bool {
        self.bios.len() > 0x8000
    }

    /// Load a MiSTer `boot.rom`.
    pub fn from_boot_rom(p: &Path) -> Result<Self, RomError> {
        let d = read(p)?;
        Self::from_boot_bytes(&d).ok_or_else(|| RomError::BadSize(p.display().to_string(), d.len()))
    }

    /// The same from memory; `None` if the size is wrong.
    pub fn from_boot_bytes(d: &[u8]) -> Option<Self> {
        let bios_len = match d.len() {
            0x9800 => 0x8000,
            0x11800 => 0x10000,
            _ => return None,
        };
        let m = &d[bios_len..];
        Some(RomSet {
            bios: d[..bios_len].to_vec(),
            sys_mcu: m[0..0x800].to_vec(),
            snd_mcu: m[0x800..0x1000].to_vec(),
            kbd_mcu: m[0x1000..0x1800].to_vec(),
        })
    }

    /// Load the individual MAME ROM files from a directory, trying the
    /// M1001 v1.7 BIOS names first, then the Mindset II v2.10 names.
    pub fn from_dir(dir: &Path, prefer_mindset2: bool) -> Result<Self, RomError> {
        let m1001 = ("1.7_lo.u60", "1.7_hi.u59");
        let m2 = ("mindset2bios210lo.bin", "mindset2bios210hi.bin");
        let order = if prefer_mindset2 {
            [m2, m1001]
        } else {
            [m1001, m2]
        };
        let (lo, hi) = order
            .iter()
            .find(|(l, _)| dir.join(l).exists())
            .copied()
            .unwrap_or(order[0]);
        Ok(RomSet {
            bios: interleave(&read(&dir.join(lo))?, &read(&dir.join(hi))?),
            sys_mcu: read(&dir.join("253002-001.u17"))?,
            snd_mcu: read(&dir.join("253006-001.u16"))?,
            kbd_mcu: read(&dir.join("kbd_v3.0.bin"))?,
        })
    }
}

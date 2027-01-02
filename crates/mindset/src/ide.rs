//! CompactFlash module for a rear slot, for XTIDE Universal BIOS.
//!
//! No such module was made in the 1980s. Its registers are those of the
//! XT-CF cards for the PC: a slot has 32 even ports and no A0, so the ATA
//! registers are 2 apart and A4 picks the control block:
//!
//! | Offset      | Read                 | Write                  |
//! |-------------|----------------------|------------------------|
//! | `00h`       | data (8 bits)        | data (8 bits)          |
//! | `02h`       | error                | features               |
//! | `04h`-`0Ch` | count, sector, cylinder low, high, drive/head (both ways) ||
//! | `0Eh`       | status               | command                |
//! | `1Ch`       | alternate status     | device control         |
//!
//! In module-ID mode every read returns `9Dh` (ID `1Dh`, not interrupting)
//! and writes are ignored: the BIOS writes FFh to each slot before it reads
//! the ID. The module never interrupts.
//!
//! The card is the only drive (master). Like a real one it starts in 16-bit
//! mode, where this 8-bit bus loses every other byte, until SET FEATURES 01h.

use crate::sasi::HardDisk;
use crate::timing::TU_PER_SEC;

const SECTOR: usize = 512;
pub const MODULE_ID: u8 = 0x1D;
/// Largest READ/WRITE MULTIPLE block the card supports.
const MAX_MULTIPLE: u8 = 4;
/// Time that the card is busy before each block of data.
const TU_BUSY: u64 = TU_PER_SEC / 5_000;

const ERR: u8 = 0x01;
const DRQ: u8 = 0x08;
const DSC: u8 = 0x10;
const DRDY: u8 = 0x40;
const BSY: u8 = 0x80;
const ABRT: u8 = 0x04;
const IDNF: u8 = 0x10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Xfer {
    None,
    In,
    Out,
}

pub struct Ide {
    /// The slot (0-5) it is in.
    pub slot: u8,
    pub disk: Option<HardDisk>,
    /// Cylinders, heads and sectors per track that the card reports.
    pub chs: (u16, u8, u8),
    /// As set by INITIALIZE DEVICE PARAMETERS.
    heads: u8,
    spt: u8,
    features: u8,
    count: u8,
    lba: [u8; 3],
    dev: u8,
    error: u8,
    failed: bool,
    control: u8,
    eight_bit: bool,
    multiple: u8,
    xfer: Xfer,
    buf: Vec<u8>,
    pos: usize,
    /// Next sector, sectors after this block, sectors per block.
    next: u32,
    left: u32,
    block: u32,
    busy_until: u64,
}

/// Geometry a card of this size reports: as usual for CompactFlash.
pub fn default_chs(sectors: u32) -> (u16, u8, u8) {
    ((sectors / (16 * 63)).clamp(1, 16_383) as u16, 16, 63)
}

impl Ide {
    pub fn new() -> Self {
        Ide {
            slot: 4,
            disk: None,
            chs: (1, 16, 63),
            heads: 16,
            spt: 63,
            features: 0,
            count: 1,
            lba: [1, 0, 0],
            dev: 0,
            error: 1,
            failed: false,
            control: 0,
            eight_bit: false,
            multiple: 0,
            xfer: Xfer::None,
            buf: Vec::new(),
            pos: 0,
            next: 0,
            left: 0,
            block: 1,
            busy_until: 0,
        }
    }

    /// Reset line: the card stays in.
    pub fn reset(&mut self, now: u64) {
        let (slot, disk, chs) = (self.slot, self.disk.take(), self.chs);
        *self = Ide {
            slot,
            disk,
            chs,
            heads: chs.1,
            spt: chs.2,
            busy_until: now + TU_BUSY,
            ..Ide::new()
        };
    }

    /// Whether the module answers at this port.
    pub fn at(&self, port: u16) -> bool {
        self.disk.is_some() && port & 0xFFC0 == 0x8080 + self.slot as u16 * 0x40
    }

    fn sectors(&self) -> u32 {
        self.disk
            .as_ref()
            .map_or(0, |d| (d.data.len() / SECTOR) as u32)
    }

    fn slave(&self) -> bool {
        self.dev & 0x10 != 0
    }

    fn status(&self, now: u64) -> u8 {
        if self.slave() {
            return 0; // nobody there: the master answers with 0
        }
        if now < self.busy_until || self.control & 4 != 0 {
            return BSY;
        }
        let drq = if self.xfer != Xfer::None { DRQ } else { 0 };
        DRDY | DSC | drq | if self.failed { ERR } else { 0 }
    }

    pub fn read(&mut self, now: u64, port: u16, id_mode: bool) -> u8 {
        if id_mode {
            return 0x80 | MODULE_ID;
        }
        match port & 0x3E {
            0x00 => self.data_read(now),
            0x02 => self.error,
            0x04 => self.count,
            r @ (0x06 | 0x08 | 0x0A) => self.lba[(r as usize - 6) / 2],
            0x0C => self.dev | 0xA0,
            0x0E | 0x1C => self.status(now),
            _ => 0xFF,
        }
    }

    pub fn write(&mut self, now: u64, port: u16, v: u8, id_mode: bool) {
        if id_mode {
            return;
        }
        let busy = now < self.busy_until;
        match port & 0x3E {
            0x1C => {
                if self.control & 4 != 0 && v & 4 == 0 {
                    self.reset(now);
                }
                self.control = v;
            }
            _ if busy => {} // a card ignores its registers while it is busy
            0x00 => self.data_write(now, v),
            0x02 => self.features = v,
            0x04 => self.count = v,
            r @ (0x06 | 0x08 | 0x0A) => self.lba[(r as usize - 6) / 2] = v,
            0x0C => self.dev = v,
            0x0E if !self.slave() => self.command(now, v),
            _ => {}
        }
    }

    fn step(&self) -> usize {
        if self.eight_bit {
            1
        } else {
            2
        }
    }

    fn data_read(&mut self, now: u64) -> u8 {
        if self.xfer != Xfer::In || self.slave() || now < self.busy_until {
            return 0xFF;
        }
        let v = self.buf[self.pos];
        self.pos += self.step();
        if self.pos >= self.buf.len() {
            self.xfer = Xfer::None;
            if self.left > 0 {
                self.load_block(now);
            }
        }
        v
    }

    fn data_write(&mut self, now: u64, v: u8) {
        if self.xfer != Xfer::Out || self.slave() {
            return;
        }
        self.buf[self.pos] = v;
        self.pos += self.step();
        if self.pos < self.buf.len() {
            return;
        }
        self.busy_until = now + TU_BUSY;
        self.xfer = Xfer::None;
        let d = self.disk.as_mut().unwrap();
        let o = self.next as usize * SECTOR;
        d.data[o..o + self.buf.len()].copy_from_slice(&self.buf);
        d.dirty = true;
        self.next += (self.buf.len() / SECTOR) as u32;
        if self.left > 0 {
            self.want_block();
        }
    }

    fn fail(&mut self, e: u8) {
        self.error = e;
        self.failed = true;
        self.xfer = Xfer::None;
    }

    /// The address in the registers.
    fn address(&self) -> Option<u32> {
        let [s, cl, ch] = self.lba.map(u32::from);
        let h = (self.dev & 15) as u32;
        let a = if self.dev & 0x40 != 0 {
            h << 24 | ch << 16 | cl << 8 | s
        } else {
            let (heads, spt) = (self.heads as u32, self.spt as u32);
            if s == 0 || s > spt || h >= heads {
                return None;
            }
            ((ch << 8 | cl) * heads + h) * spt + s - 1
        };
        (a < self.sectors()).then_some(a)
    }

    /// Start of a command with sectors; `false` if the address is bad.
    fn start(&mut self, block: u32) -> bool {
        let n = if self.count == 0 {
            256
        } else {
            self.count as u32
        };
        match self.address() {
            Some(a) if a + n <= self.sectors() => {
                (self.next, self.left, self.block) = (a, n, block);
                true
            }
            _ => {
                self.fail(IDNF);
                false
            }
        }
    }

    fn load_block(&mut self, now: u64) {
        let n = self.left.min(self.block);
        let o = self.next as usize * SECTOR;
        let d = self.disk.as_ref().unwrap();
        self.buf = d.data[o..o + n as usize * SECTOR].to_vec();
        self.next += n;
        self.left -= n;
        self.pos = 0;
        self.xfer = Xfer::In;
        self.busy_until = now + TU_BUSY;
    }

    fn want_block(&mut self) {
        let n = self.left.min(self.block);
        self.buf = vec![0; n as usize * SECTOR];
        self.left -= n;
        self.pos = 0;
        self.xfer = Xfer::Out;
    }

    fn command(&mut self, now: u64, op: u8) {
        self.failed = false;
        self.error = 0;
        self.xfer = Xfer::None;
        self.left = 0;
        self.busy_until = now + TU_BUSY;
        let readonly = self.disk.as_ref().is_some_and(|d| d.readonly);
        match op {
            0x10..=0x1F | 0xE0..=0xE3 | 0xE7 => {}
            0x70..=0x7F => {
                if self.address().is_none() {
                    self.fail(IDNF);
                }
            }
            0x20 | 0x21 if self.start(1) => self.load_block(now),
            0x30 | 0x31 if !readonly && self.start(1) => self.want_block(),
            0xC4 if self.multiple > 0 && self.start(self.multiple as u32) => self.load_block(now),
            0xC5 if !readonly && self.multiple > 0 && self.start(self.multiple as u32) => {
                self.want_block()
            }
            0x20 | 0x21 | 0x30 | 0x31 | 0xC4 | 0xC5 if self.failed => {}
            0x40 | 0x41 => {
                self.start(1);
                self.left = 0;
            }
            0x90 => self.error = 1,
            0x91 => (self.heads, self.spt) = ((self.dev & 15) + 1, self.count),
            0xC6 if self.count <= MAX_MULTIPLE
                && (self.count == 0 || self.count.is_power_of_two()) =>
            {
                self.multiple = self.count
            }
            0xEC => {
                self.buf = self.identify();
                self.pos = 0;
                self.xfer = Xfer::In;
            }
            0xEF => match self.features {
                0x01 => self.eight_bit = true,
                0x81 => self.eight_bit = false,
                0x02 | 0x82 | 0x55 | 0xAA | 0x66 | 0xCC => {}
                0x03 if self.count < 0x10 => {}
                _ => self.fail(ABRT),
            },
            _ => self.fail(ABRT),
        }
    }

    fn identify(&self) -> Vec<u8> {
        let mut w = [0u16; 256];
        let (c, h, s) = self.chs;
        let total = self.sectors();
        w[0] = 0x848A; // CompactFlash
        (w[1], w[3], w[6]) = (c, h as u16, s as u16);
        (w[7], w[8]) = ((total >> 16) as u16, total as u16);
        let mut text = |at: usize, n: usize, t: &str| {
            let t = format!("{t:n$}", n = n * 2);
            for (i, p) in t.as_bytes().chunks(2).take(n).enumerate() {
                w[at + i] = (p[0] as u16) << 8 | p[1] as u16;
            }
        };
        text(10, 10, "1984");
        text(23, 4, "1.0");
        text(27, 20, "MINDSET CF MODULE");
        w[47] = 0x8000 | MAX_MULTIPLE as u16;
        w[49] = 0x0200; // LBA
        w[51] = 0x0200;
        w[53] = 1;
        let cyls = (total / (self.heads as u32 * self.spt.max(1) as u32)).min(65_535);
        (w[54], w[55], w[56]) = (cyls as u16, self.heads as u16, self.spt as u16);
        let cap = cyls * self.heads as u32 * self.spt as u32;
        (w[57], w[58]) = (cap as u16, (cap >> 16) as u16);
        w[59] = if self.multiple > 0 {
            0x100 | self.multiple as u16
        } else {
            0
        };
        (w[60], w[61]) = (total as u16, (total >> 16) as u16);
        w.iter().flat_map(|w| w.to_le_bytes()).collect()
    }
}

impl Default for Ide {
    fn default() -> Self {
        Ide::new()
    }
}

state::state_enum!(Xfer { None, In, Out });
state::state!(Ide {
    disk, heads, spt, features, count, lba, dev, error, failed, control,
    eight_bit, multiple, xfer, buf, pos, next, left, block, busy_until,
} skip {
    slot, chs,
});

#[cfg(test)]
mod tests {
    use super::*;

    fn card() -> Ide {
        let mut d = Ide::new();
        let data = (0..1024 * SECTOR).map(|i| (i / SECTOR + i) as u8).collect();
        d.disk = Some(HardDisk::new(data, false));
        d.chs = (16, 4, 16);
        d.reset(0);
        d
    }

    /// Waits until the card is ready, then issues a command.
    fn cmd(d: &mut Ide, now: &mut u64, feat: u8, count: u8, lba: u32, op: u8) -> u8 {
        *now += TU_BUSY;
        for (r, v) in [
            (2, feat),
            (4, count),
            (6, lba as u8),
            (8, (lba >> 8) as u8),
            (10, (lba >> 16) as u8),
            (12, 0xE0),
            (14, op),
        ] {
            d.write(*now, 0x8180 + r, v, false);
        }
        assert_eq!(d.read(*now, 0x818E, false), BSY);
        *now += TU_BUSY;
        d.read(*now, 0x818E, false)
    }

    #[test]
    fn id_mode_and_ports() {
        let mut d = card();
        assert!(d.at(0x8180) && d.at(0x81BE) && !d.at(0x817E) && !d.at(0x81C0));
        d.write(TU_BUSY, 0x8184, 0x55, true);
        assert_eq!(d.read(TU_BUSY, 0x8184, true), 0x9D);
        assert_eq!(
            d.read(TU_BUSY, 0x8184, false),
            1,
            "write in ID mode is ignored"
        );
    }

    #[test]
    fn needs_8_bit_mode() {
        let (mut d, mut now) = (card(), 0);
        assert_eq!(cmd(&mut d, &mut now, 0, 1, 3, 0x20), DRDY | DSC | DRQ);
        assert_eq!([0; 3].map(|_| d.read(now, 0x8180, false)), [3, 5, 7]);
        assert_eq!(cmd(&mut d, &mut now, 1, 0, 0, 0xEF), DRDY | DSC);
        cmd(&mut d, &mut now, 0, 1, 3, 0x20);
        assert_eq!([0; 3].map(|_| d.read(now, 0x8180, false)), [3, 4, 5]);
    }

    #[test]
    fn write_multiple_and_range() {
        let (mut d, mut now) = (card(), 0);
        cmd(&mut d, &mut now, 1, 0, 0, 0xEF);
        assert_eq!(
            cmd(&mut d, &mut now, 0, 5, 9, 0xC5),
            DRDY | DSC | ERR,
            "not set up"
        );
        cmd(&mut d, &mut now, 0, 4, 0, 0xC6);
        cmd(&mut d, &mut now, 0, 5, 9, 0xC5);
        for i in 0..5 * SECTOR {
            if i == 4 * SECTOR {
                assert_eq!(d.read(now, 0x818E, false), BSY);
                now += TU_BUSY;
            }
            d.write(now, 0x8180, 0xA5, false);
        }
        let data = &d.disk.as_ref().unwrap().data;
        assert!(data[9 * SECTOR..14 * SECTOR].iter().all(|&b| b == 0xA5));
        assert_ne!(data[14 * SECTOR], 0xA5);
        assert_eq!(cmd(&mut d, &mut now, 0, 2, 1023, 0x20), DRDY | DSC | ERR);
    }
}

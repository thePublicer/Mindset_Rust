//! Slot 2 SASI hard disk module (Xebec S1410-style controller + drive),
//! ported from `mindset_sasi_hd.sv`.
//!
//! I/O 0x8100-0x813F, register = `addr[5:4]`, low byte lane only:
//!
//! | Reg | Read                                  | Write                       |
//! |-----|---------------------------------------|-----------------------------|
//! | 0   | 0xFF                                  | reset bus (abort command)   |
//! | 1   | status {REQ,1,I/O,C/D,MSG,BSY,1,1}    | reset + clear sense         |
//! | 2   | DIP switches (drive type)             | 0x01 = select               |
//! | 3   | data / status / message               | command / data              |
//!
//! In module-ID mode every read returns 0xEF. With no image mounted the
//! slot reads 0x00 (empty).
//!
//! Unlike the FPGA core, which only answers for unit (LUN) 0, the
//! controller can have a second drive as unit 1. Both BIOSes look for it.
//!
//! Like the FPGA core, sector transfers complete without seek or rotation
//! delays.

const SECTOR: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Cmd,
    DataIn,
    DataOut,
    SenseIn,
    InitOut,
    EccIn,
    Status,
    Message,
}

#[derive(Default)]
pub struct HardDisk {
    pub data: Vec<u8>,
    pub readonly: bool,
    pub dirty: bool,
    /// Drive type set on the module's DIP switches (0-7); `None` picks it
    /// from the image size like the FPGA core.
    pub drive_type: Option<u8>,
}

/// Geometry (cylinders, heads, sectors/track) that each BIOS reads from
/// a DIP drive type, from the tables in the ROMs: Hard Disk BIOS cart
/// (0x2D0 in the interleaved cart ROM) and Mindset II BIOS v2.10 (INT 41h
/// table at F000:7F01). Both index the table by `~dip & 0x70` and only
/// define types 0-3; translation uses the table's heads and sectors.
/// The Mindset II's slot scan also skips a module set to type 1 (F000:7CFA),
/// so it sees no hard disk there.
pub const CART_GEOMETRY: [(u16, u8, u8); 4] =
    [(306, 4, 17), (306, 4, 17), (612, 4, 17), (841, 8, 17)];
pub const MINDSET2_GEOMETRY: [(u16, u8, u8); 4] =
    [(306, 4, 17), (306, 4, 17), (306, 8, 17), (306, 12, 17)];

impl HardDisk {
    pub fn new(data: Vec<u8>, readonly: bool) -> Self {
        HardDisk {
            data,
            readonly,
            dirty: false,
            drive_type: None,
        }
    }

    /// A blank RAM disk for drive type `t` on one BIOS's `geometry` table:
    /// one FAT12 partition, formatted as DOS 2.11 expects, not bootable.
    /// `None` if the table has no such type.
    ///
    /// The partition starts on the second track, leaves the last cylinder
    /// free and is at most 16 MB (FAT12 with 4 KB clusters). DOS takes the
    /// format from the boot sector only if its OEM name is "MINDSET ";
    /// otherwise it assumes a 10 MB layout and corrupts larger disks.
    pub fn ram(t: u8, geometry: &[(u16, u8, u8); 4]) -> Option<Self> {
        const SPC: u32 = 8;
        const ROOT_ENTRIES: u16 = 512;
        const MAX_SECTORS: u32 = 32_623;
        let &(cyls, heads, spt) = geometry.get(t as usize)?;
        let (h, spt) = (heads as u32, spt as u32);
        let total = cyls as u32 * h * spt;
        let start = spt;
        let n = (total - start - h * spt).min(MAX_SECTORS);
        let root = ROOT_ENTRIES as u32 * 32 / SECTOR as u32;
        // Smallest FAT that covers the clusters left beside it.
        let fat = (1..)
            .find(|f| {
                let clusters = (n - 1 - 2 * f - root) / SPC;
                ((clusters + 2) * 3).div_ceil(2) <= f * SECTOR as u32
            })
            .unwrap();

        let mut d = vec![0u8; total as usize * SECTOR];
        let mut put = |at: usize, b: &[u8]| d[at..at + b.len()].copy_from_slice(b);
        // CHS as in a partition entry: head, sector + cylinder bits 9-8, cylinder.
        let chs = |lba: u32| {
            let (c, r) = (lba / (h * spt), lba % (h * spt));
            [(r / spt) as u8, (r % spt + 1) as u8 | (c >> 2) as u8 & 0xC0, c as u8]
        };
        // Partition table: one DOS FAT12 entry, not active.
        put(0x1BF, &chs(start));
        put(0x1C2, &[0x01]);
        put(0x1C3, &chs(start + n - 1));
        put(0x1C6, &start.to_le_bytes());
        put(0x1CA, &n.to_le_bytes());
        put(0x1FE, &[0x55, 0xAA]);
        // Boot sector with the BIOS parameter block.
        let b = start as usize * SECTOR;
        put(b, &[0xE9, 0x87, 0x00]);
        put(b + 3, b"MINDSET ");
        put(b + 11, &(SECTOR as u16).to_le_bytes());
        put(b + 13, &[SPC as u8]);
        put(b + 14, &1u16.to_le_bytes()); // reserved sectors
        put(b + 16, &[2]); // FATs
        put(b + 17, &ROOT_ENTRIES.to_le_bytes());
        put(b + 19, &(n as u16).to_le_bytes());
        put(b + 21, &[0xF8]);
        put(b + 22, &(fat as u16).to_le_bytes());
        put(b + 24, &(spt as u16).to_le_bytes());
        put(b + 26, &(h as u16).to_le_bytes());
        put(b + 28, &(start as u16).to_le_bytes());
        put(b + 510, &[0x55, 0xAA]);
        for k in 0..2 {
            put(b + SECTOR * (1 + k * fat as usize), &[0xF8, 0xFF, 0xFF]);
        }
        // Volume label, dated 1985-01-01.
        let r = b + SECTOR * (1 + 2 * fat as usize);
        put(r, b"RAMDISK    \x08");
        put(r + 24, &(5u16 << 9 | 1 << 5 | 1).to_le_bytes());

        let mut hd = HardDisk::new(d, false);
        hd.drive_type = Some(t);
        Some(hd)
    }

    /// Sectors addressable through the 21-bit SASI LBA.
    pub fn sectors(&self) -> u32 {
        ((self.data.len() / SECTOR) as u64).min(0x1F_FFFF) as u32
    }

    /// Drive type: the one set with [`HardDisk::drive_type`], else chosen
    /// from the image size like the FPGA core: type 0 (10 MB ST-412),
    /// type 2 (20 MB HH-725) or type 3 (57 MB), as the cart reads them.
    pub fn drive_type(&self) -> u8 {
        self.drive_type.unwrap_or(match self.data.len() {
            0..=12_582_912 => 0,
            12_582_913..=31_457_280 => 2,
            _ => 3,
        }) & 7
    }

    /// Drive-type DIP switches as read at register 2: the type inverted
    /// in bits 6-4, bits 3-0 high (type 0 = 0x7F, 2 = 0x5F, 3 = 0x4F).
    pub fn dip(&self) -> u8 {
        (!self.drive_type() & 7) << 4 | 0x0F
    }

    /// The type and the geometry each BIOS derives from it.
    pub fn type_name(&self) -> String {
        let t = self.drive_type() as usize;
        let g = |tab: &[(u16, u8, u8); 4]| {
            tab.get(t)
                .map_or("undefined".to_string(), |(c, h, s)| format!("{c}x{h}x{s}"))
        };
        let m2 = if t == 1 {
            "ignores the drive".to_string()
        } else {
            g(&MINDSET2_GEOMETRY)
        };
        format!(
            "type {t}: HD BIOS cart {}, Mindset II BIOS {}",
            g(&CART_GEOMETRY),
            m2
        )
    }
}

pub struct Sasi {
    /// Drives by unit number. The slot is empty without unit 0.
    pub disks: [Option<HardDisk>; 2],
    phase: Phase,
    cdb: [u8; 6],
    cmd_idx: usize,
    cur_lun: u8,
    cur_lba: u32,
    rem_blks: u32,
    buf_idx: usize,
    is_long: bool,
    is_buf_op: bool,
    is_alt_track: bool,
    status: u8,
    sense_err: u8,
    sense_lun: u8,
    sense_lba: u32,
    buf: [u8; SECTOR],
}

impl Default for Sasi {
    fn default() -> Self {
        Self::new()
    }
}

impl Sasi {
    pub fn new() -> Self {
        Sasi {
            disks: [None, None],
            phase: Phase::Idle,
            cdb: [0; 6],
            cmd_idx: 0,
            cur_lun: 0,
            cur_lba: 0,
            rem_blks: 0,
            buf_idx: 0,
            is_long: false,
            is_buf_op: false,
            is_alt_track: false,
            status: 0,
            sense_err: 0,
            sense_lun: 0,
            sense_lba: 0,
            buf: [0; SECTOR],
        }
    }

    /// Controller reset (the disks stay mounted).
    pub fn reset(&mut self) {
        let disks = std::mem::take(&mut self.disks);
        *self = Sasi::new();
        self.disks = disks;
    }

    fn active(&self) -> bool {
        self.disks[0].is_some()
    }

    /// The drive the current command addresses.
    fn unit(&self) -> Option<&HardDisk> {
        self.disks.get(self.cur_lun as usize)?.as_ref()
    }

    /// Activity LED.
    pub fn busy(&self) -> bool {
        self.active() && self.phase != Phase::Idle
    }

    fn sectors(&self) -> u32 {
        self.unit().map_or(0, |d| d.sectors())
    }

    fn last_idx(&self) -> usize {
        if self.is_long {
            515
        } else {
            511
        }
    }

    fn error(&mut self, err: u8, lun: u8, lba: u32) {
        self.status = 0x02;
        self.sense_err = err;
        self.sense_lun = lun;
        self.sense_lba = lba;
        self.phase = Phase::Status;
    }

    fn ok(&mut self) {
        self.status = 0;
        self.sense_err = 0;
        self.phase = Phase::Status;
    }

    fn load_sector(&mut self, lba: u32) {
        let d = self.disks[self.cur_lun as usize].as_ref().unwrap();
        let o = lba as usize * SECTOR;
        self.buf.copy_from_slice(&d.data[o..o + SECTOR]);
    }

    fn store_sector(&mut self, lba: u32) {
        let buf = self.buf;
        let d = self.disks[self.cur_lun as usize].as_mut().unwrap();
        let o = lba as usize * SECTOR;
        d.data[o..o + SECTOR].copy_from_slice(&buf);
        d.dirty = true;
    }

    fn status_reg(&self) -> u8 {
        // (REQ, I/O, C/D, MSG, BSY), all active low.
        let (req, io, cd, msg, bsy) = match self.phase {
            Phase::Idle => (false, false, false, false, false),
            Phase::Cmd => (true, false, true, false, true),
            Phase::DataIn | Phase::SenseIn | Phase::EccIn => (true, true, false, false, true),
            Phase::DataOut | Phase::InitOut => (true, false, false, false, true),
            Phase::Status => (true, true, true, false, true),
            Phase::Message => (true, true, true, true, true),
        };
        let n = |b: bool, bit: u8| if b { 0 } else { 1 << bit };
        n(req, 7) | 0x40 | n(io, 5) | n(cd, 4) | n(msg, 3) | n(bsy, 2) | 0x03
    }

    pub fn read(&mut self, reg: u8, module_id_mode: bool) -> u8 {
        if !self.active() {
            return 0x00;
        }
        if module_id_mode {
            return 0xEF;
        }
        match reg & 3 {
            1 => self.status_reg(),
            2 => self.disks[0].as_ref().unwrap().dip(),
            3 => self.data_read(),
            _ => 0xFF,
        }
    }

    /// Register value without the side effects of a read strobe.
    pub fn peek(&self, reg: u8, module_id_mode: bool) -> u8 {
        if !self.active() {
            return 0x00;
        }
        if module_id_mode {
            return 0xEF;
        }
        match reg & 3 {
            1 => self.status_reg(),
            2 => self.disks[0].as_ref().unwrap().dip(),
            3 => match self.phase {
                Phase::DataIn if self.buf_idx < SECTOR => self.buf[self.buf_idx],
                Phase::DataIn | Phase::EccIn | Phase::Message => 0,
                Phase::SenseIn if self.buf_idx == 0 => self.sense_err,
                Phase::SenseIn => 0,
                Phase::Status => self.status,
                _ => 0xFF,
            },
            _ => 0xFF,
        }
    }

    fn data_read(&mut self) -> u8 {
        match self.phase {
            Phase::DataIn => {
                let v = if self.buf_idx < SECTOR {
                    self.buf[self.buf_idx]
                } else {
                    0 // Read Long ECC bytes
                };
                if self.buf_idx == self.last_idx() {
                    self.buf_idx = 0;
                    if !self.is_buf_op && self.rem_blks > 1 {
                        let next = self.cur_lba + 1;
                        if next >= self.sectors() {
                            self.error(0x21, self.cur_lun, next);
                        } else {
                            self.cur_lba = next;
                            self.rem_blks -= 1;
                            self.load_sector(next);
                        }
                    } else {
                        self.ok();
                    }
                } else {
                    self.buf_idx += 1;
                }
                v
            }
            Phase::SenseIn => {
                let v = match self.buf_idx {
                    0 => self.sense_err,
                    1 => self.sense_lun << 5 | (self.sense_lba >> 16) as u8 & 0x1F,
                    2 => (self.sense_lba >> 8) as u8,
                    _ => self.sense_lba as u8,
                };
                if self.buf_idx == 3 {
                    self.buf_idx = 0;
                    self.status = 0;
                    self.phase = Phase::Status;
                } else {
                    self.buf_idx += 1;
                }
                v
            }
            Phase::EccIn => {
                self.status = 0;
                self.phase = Phase::Status;
                0
            }
            Phase::Status => {
                self.phase = Phase::Message;
                self.status
            }
            Phase::Message => {
                self.phase = Phase::Idle;
                0
            }
            _ => 0xFF,
        }
    }

    pub fn write(&mut self, reg: u8, v: u8, module_id_mode: bool) {
        if !self.active() || module_id_mode {
            return;
        }
        match reg & 3 {
            0 => self.phase = Phase::Idle,
            1 => {
                self.phase = Phase::Idle;
                self.status = 0;
                self.sense_err = 0;
                self.sense_lun = 0;
                self.sense_lba = 0;
            }
            2 => {
                if self.phase == Phase::Idle && v == 0x01 {
                    self.cmd_idx = 0;
                    self.phase = Phase::Cmd;
                }
            }
            _ => self.data_write(v),
        }
    }

    fn data_write(&mut self, v: u8) {
        match self.phase {
            Phase::Cmd => {
                self.cdb[self.cmd_idx] = v;
                if self.cmd_idx == 5 {
                    self.execute();
                } else {
                    self.cmd_idx += 1;
                }
            }
            Phase::DataOut => {
                if self.buf_idx < SECTOR {
                    self.buf[self.buf_idx] = v;
                }
                if self.buf_idx < self.last_idx() {
                    self.buf_idx += 1;
                    return;
                }
                self.buf_idx = 0;
                if self.is_buf_op {
                    self.ok();
                    return;
                }
                self.store_sector(self.cur_lba);
                if self.rem_blks > 1 {
                    let next = self.cur_lba + 1;
                    if next >= self.sectors() {
                        self.error(0x21, self.cur_lun, next);
                    } else {
                        self.cur_lba = next;
                        self.rem_blks -= 1;
                    }
                } else {
                    self.ok();
                }
            }
            Phase::InitOut => {
                let last = if self.is_alt_track { 2 } else { 7 };
                if self.buf_idx == last {
                    self.buf_idx = 0;
                    if self.unit().is_none() {
                        self.error(0x04, self.cur_lun, 0);
                    } else {
                        self.ok();
                    }
                } else {
                    self.buf_idx += 1;
                }
            }
            _ => {}
        }
    }

    fn execute(&mut self) {
        let op = self.cdb[0];
        let lun = self.cdb[1] >> 5;
        let lba =
            ((self.cdb[1] & 0x1F) as u32) << 16 | (self.cdb[2] as u32) << 8 | self.cdb[3] as u32;
        let cnt = if self.cdb[4] == 0 {
            256
        } else {
            self.cdb[4] as u32
        };
        self.cur_lun = lun;
        let absent = self.unit().is_none();
        let readonly = self.unit().is_some_and(|d| d.readonly);
        let sectors = self.sectors();
        self.cur_lba = lba;
        self.rem_blks = cnt;
        self.buf_idx = 0;
        self.is_long = false;
        self.is_buf_op = false;
        self.is_alt_track = false;
        let not_ready = |s: &mut Self| s.error(0x04, lun, 0);
        match op {
            // Test Drive Ready, Recalibrate, Drive Diagnostic
            0x00 | 0x01 | 0xE3 => {
                if absent {
                    not_ready(self)
                } else {
                    self.ok()
                }
            }
            // RAM / controller internal diagnostics
            0xE0 | 0xE4 => self.ok(),
            0x03 => self.phase = Phase::SenseIn,
            0x0D => self.phase = Phase::EccIn,
            0x0C => self.phase = Phase::InitOut,
            // Assign Alternate Track
            0x0E => {
                if absent {
                    not_ready(self)
                } else if readonly {
                    self.error(0x03, lun, lba)
                } else {
                    self.is_alt_track = true;
                    self.phase = Phase::InitOut;
                }
            }
            // Format Drive / Track / Bad Track
            0x04 | 0x06 | 0x07 => {
                if absent {
                    not_ready(self)
                } else if readonly {
                    self.error(0x03, lun, lba)
                } else {
                    self.ok()
                }
            }
            // Check Track Format, Seek
            0x05 | 0x0B => {
                if absent {
                    not_ready(self)
                } else if lba >= sectors {
                    self.error(0x21, lun, lba)
                } else {
                    self.ok()
                }
            }
            // Read, Read Long
            0x08 | 0xE5 => {
                self.is_long = op == 0xE5;
                if absent {
                    not_ready(self)
                } else if lba >= sectors {
                    self.error(0x21, lun, lba)
                } else {
                    self.load_sector(lba);
                    self.phase = Phase::DataIn;
                }
            }
            // Write, Write Long
            0x0A | 0xE6 => {
                self.is_long = op == 0xE6;
                if absent {
                    not_ready(self)
                } else if readonly {
                    self.error(0x03, lun, lba)
                } else if lba >= sectors {
                    self.error(0x21, lun, lba)
                } else {
                    self.phase = Phase::DataOut;
                }
            }
            0x0F => {
                self.is_buf_op = true;
                self.rem_blks = 1;
                self.phase = Phase::DataOut;
            }
            0x10 => {
                self.is_buf_op = true;
                self.rem_blks = 1;
                self.phase = Phase::DataIn;
            }
            _ => self.error(0x20, lun, lba),
        }
    }
}

state::state_enum!(Phase {
    Idle, Cmd, DataIn, DataOut, SenseIn, InitOut, EccIn, Status, Message,
});
state::state!(HardDisk {
    data, dirty,
} skip {
    readonly, drive_type,
});
state::state!(Sasi {
    disks, phase, cdb, cmd_idx, cur_lun, cur_lba, rem_blks, buf_idx, is_long,
    is_buf_op, is_alt_track, status, sense_err, sense_lun, sense_lba, buf,
});

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(s: &mut Sasi, cdb: [u8; 6]) {
        s.write(2, 0x01, false);
        assert_eq!(
            s.read(1, false) & 0xB0,
            0x20,
            "REQ + C/D low, I/O high in command phase"
        );
        for b in cdb {
            s.write(3, b, false);
        }
    }

    fn finish(s: &mut Sasi) -> u8 {
        let st = s.read(3, false);
        assert_eq!(s.read(3, false), 0); // message
        assert_eq!(s.read(1, false), 0xFF); // bus free
        st
    }

    #[test]
    fn write_then_read_two_sectors() {
        let mut s = Sasi::new();
        assert_eq!(s.read(1, false), 0x00, "empty slot");
        s.disks[0] = Some(HardDisk::new(vec![0; 306 * 4 * 17 * 512], false));
        assert_eq!(s.read(2, false), 0x7F);
        assert_eq!(s.read(0, true), 0xEF);

        cmd(&mut s, [0x0A, 0, 0, 5, 2, 0]);
        for i in 0..1024 {
            s.write(3, i as u8 ^ 0x5A, false);
        }
        assert_eq!(finish(&mut s), 0);
        assert!(s.disks[0].as_ref().unwrap().dirty);

        cmd(&mut s, [0x08, 0, 0, 5, 2, 0]);
        for i in 0..1024 {
            assert_eq!(s.read(3, false), i as u8 ^ 0x5A);
        }
        assert_eq!(finish(&mut s), 0);
    }

    #[test]
    fn errors_and_sense() {
        let mut s = Sasi::new();
        s.disks[0] = Some(HardDisk::new(vec![0; 10 * 512], true));
        cmd(&mut s, [0x08, 0, 0, 10, 1, 0]); // past the end
        assert_eq!(finish(&mut s), 0x02);
        cmd(&mut s, [0x03, 0, 0, 0, 4, 0]);
        let sense: Vec<u8> = (0..4).map(|_| s.read(3, false)).collect();
        assert_eq!(sense, [0x21, 0, 0, 10]);
        assert_eq!(finish(&mut s), 0);
        cmd(&mut s, [0x0A, 0, 0, 0, 1, 0]); // read-only
        assert_eq!(finish(&mut s), 0x02);
        cmd(&mut s, [0x00, 0x20, 0, 0, 0, 0]); // LUN 1
        assert_eq!(finish(&mut s), 0x02);
    }

    #[test]
    fn second_drive_is_separate() {
        let mut s = Sasi::new();
        s.disks = [
            Some(HardDisk::new(vec![0x11; 20 * 512], true)),
            Some(HardDisk::new(vec![0x22; 10 * 512], false)),
        ];
        cmd(&mut s, [0x00, 0x20, 0, 0, 0, 0]);
        assert_eq!(finish(&mut s), 0, "unit 1 ready");
        cmd(&mut s, [0x0A, 0x20, 0, 3, 1, 0]);
        for _ in 0..512 {
            s.write(3, 0x77, false);
        }
        assert_eq!(finish(&mut s), 0, "unit 0's write protect does not apply");
        for (unit, want) in [(0, 0x11), (0x20, 0x77)] {
            cmd(&mut s, [0x08, unit, 0, 3, 1, 0]);
            assert!((0..512).all(|_| s.read(3, false) == want));
            assert_eq!(finish(&mut s), 0);
        }
        cmd(&mut s, [0x08, 0x20, 0, 10, 1, 0]); // past unit 1's end
        assert_eq!(finish(&mut s), 0x02);
        cmd(&mut s, [0x03, 0, 0, 0, 4, 0]);
        let sense: Vec<u8> = (0..4).map(|_| s.read(3, false)).collect();
        assert_eq!(sense, [0x21, 0x20, 0, 10]);
        assert_eq!(finish(&mut s), 0);
        cmd(&mut s, [0x00, 0x40, 0, 0, 0, 0]); // no unit 2
        assert_eq!(finish(&mut s), 0x02);
        s.reset();
        assert!(s.disks.iter().all(|d| d.is_some()));
    }

    #[test]
    fn ram_disk_format() {
        for (tab, t, heads, total, n, fat) in [
            (&CART_GEOMETRY, 0, 4, 20_808, 20_723, 8),
            (&CART_GEOMETRY, 2, 4, 41_616, 32_623, 12),
            (&MINDSET2_GEOMETRY, 2, 8, 41_616, 32_623, 12),
            (&CART_GEOMETRY, 3, 8, 114_376, 32_623, 12),
        ] {
            let hd = HardDisk::ram(t, tab).unwrap();
            assert_eq!((hd.drive_type(), hd.sectors()), (t, total));
            let w = |o: usize| u16::from_le_bytes([hd.data[o], hd.data[o + 1]]);
            assert_eq!((w(0x1C6), w(0x1CA)), (17, n));
            let b = 17 * 512;
            assert_eq!(&hd.data[b + 3..b + 11], b"MINDSET ");
            assert_eq!((w(b + 19), w(b + 22), w(b + 26)), (n, fat, heads));
            let root = b + 512 * (1 + 2 * fat as usize);
            assert_eq!(&hd.data[root..root + 11], b"RAMDISK    ");
        }
        assert!(HardDisk::ram(4, &CART_GEOMETRY).is_none());
    }

    #[test]
    fn drive_type_dip_switches() {
        let mut hd = HardDisk::new(vec![0; 21_307_392], false);
        assert_eq!((hd.drive_type(), hd.dip()), (2, 0x5F));
        for (t, dip) in [(0, 0x7F), (1, 0x6F), (3, 0x4F), (7, 0x0F)] {
            hd.drive_type = Some(t);
            assert_eq!(hd.dip(), dip);
        }
        hd.drive_type = Some(2);
        assert_eq!(
            hd.type_name(),
            "type 2: HD BIOS cart 612x4x17, Mindset II BIOS 306x8x17"
        );
    }
}

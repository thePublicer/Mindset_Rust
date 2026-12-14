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
    pub disk: Option<HardDisk>,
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
            disk: None,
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

    /// Controller reset (the disk stays mounted).
    pub fn reset(&mut self) {
        let disk = self.disk.take();
        *self = Sasi::new();
        self.disk = disk;
    }

    fn active(&self) -> bool {
        self.disk.is_some()
    }

    /// Activity LED.
    pub fn busy(&self) -> bool {
        self.active() && self.phase != Phase::Idle
    }

    fn sectors(&self) -> u32 {
        self.disk.as_ref().map_or(0, |d| d.sectors())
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
        let d = self.disk.as_ref().unwrap();
        let o = lba as usize * SECTOR;
        self.buf.copy_from_slice(&d.data[o..o + SECTOR]);
    }

    fn store_sector(&mut self, lba: u32) {
        let buf = self.buf;
        let d = self.disk.as_mut().unwrap();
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
            2 => self.disk.as_ref().unwrap().dip(),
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
            2 => self.disk.as_ref().unwrap().dip(),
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
                    if self.cur_lun != 0 {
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
        let readonly = self.disk.as_ref().is_some_and(|d| d.readonly);
        let sectors = self.sectors();
        self.cur_lun = lun;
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
                if lun != 0 {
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
                if lun != 0 {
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
                if lun != 0 {
                    not_ready(self)
                } else if readonly {
                    self.error(0x03, lun, lba)
                } else {
                    self.ok()
                }
            }
            // Check Track Format, Seek
            0x05 | 0x0B => {
                if lun != 0 {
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
                if lun != 0 {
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
                if lun != 0 {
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
        s.disk = Some(HardDisk::new(vec![0; 306 * 4 * 17 * 512], false));
        assert_eq!(s.read(2, false), 0x7F);
        assert_eq!(s.read(0, true), 0xEF);

        cmd(&mut s, [0x0A, 0, 0, 5, 2, 0]);
        for i in 0..1024 {
            s.write(3, i as u8 ^ 0x5A, false);
        }
        assert_eq!(finish(&mut s), 0);
        assert!(s.disk.as_ref().unwrap().dirty);

        cmd(&mut s, [0x08, 0, 0, 5, 2, 0]);
        for i in 0..1024 {
            assert_eq!(s.read(3, false), i as u8 ^ 0x5A);
        }
        assert_eq!(finish(&mut s), 0);
    }

    #[test]
    fn errors_and_sense() {
        let mut s = Sasi::new();
        s.disk = Some(HardDisk::new(vec![0; 10 * 512], true));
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

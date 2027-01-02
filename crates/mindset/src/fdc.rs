//! Mindset floppy board: Intel i8272A (uPD765A) + DMA glue
//! (I/O 0x8050-0x8062), ported from `Mindset_MiSTer/rtl/i8272_fdc.sv`.
//!
//! Register map (MAME `mindset.cpp`):
//!   0x8050 W  control: bit2 one-shot FDC reset, bit1 motor, bit0 drive
//!   0x8054 RW DMA data port (decrements the DMA count; TC when it is 0)
//!   0x8058 W  DMA terminal count (N-1 transfers before TC)
//!   0x805C R  clear latched FDC interrupt
//!   0x8060 R  main status register
//!   0x8062 RW command / non-DMA data / result FIFO
//!
//! Differences from the RTL, chosen for accuracy: data bytes are paced at
//! the 250 kbit/s MFM rate (32 us/byte) instead of as fast as the bus
//! allows, and the disk rotates (300 RPM: 6,250 byte times per turn, IBM
//! MFM track layout), so a command waits for its sector to come round, a
//! missing sector takes two index pulses, Read ID returns the sector under
//! the head and Format runs from index to index. Seeks step at SPECIFY's
//! step rate, the head loads (HLT) when a command finds it unloaded and
//! unloads HUT after the last one, and ID fields are unreadable while the
//! head settles after a step (the drive's settle time). A drive's motor
//! takes SPIN_UP to reach speed; until then ID fields are unreadable while
//! index pulses still count, so an early read can fail with No Data. A
//! command for a drive whose motor is off waits for the motor. Data bytes
//! come every 32 us whatever the host does; one not taken (or, writing,
//! not given) before the next is due ends the command with Overrun.

use crate::timing::TU_PER_SEC;

const US: u64 = TU_PER_SEC / 1_000_000;
const RESET_DELAY: u64 = 100 * US;
const SEEK_DELAY: u64 = 100 * US;
const ID_DELAY: u64 = 50 * US;
/// One MFM byte at 250 kbit/s.
const BYTE_TIME: u64 = 32 * US;
/// Byte times per revolution at 300 RPM (200 ms).
const TRACK_BYTES: u64 = 6250;
const REV_TIME: u64 = TRACK_BYTES * BYTE_TIME;
/// IBM MFM layout: index gap (gap 4a 80 + sync 12 + IAM 4 + gap 1 50)
/// before the first ID field.
const INDEX_GAP: u64 = 146;
/// ID field (sync 12 + IDAM 4 + CHRN 4 + CRC 2).
const ID_FIELD: u64 = 22;
/// From the start of an ID field to the first data byte: ID field, gap 2
/// (22) and the data field's sync + address mark (16).
const ID_TO_DATA: u64 = ID_FIELD + 22 + 16;
/// Sector pitch of a standard 512-byte format: ID to data 60, data 512,
/// CRC 2, gap 3 80 (the PC's GPL 50h).
const SECTOR_PITCH: u64 = ID_TO_DATA + 512 + 2 + 80;
const MS: u64 = 1000 * US;
/// SPECIFY's units at 250 kbit/s (the 765 runs at half its 8" clock, so
/// the data sheet's 1/16/2 ms units double): step rate (16 - SRT) * 2 ms,
/// head unload HUT * 32 ms, head load HLT * 4 ms.
const SRT_UNIT: u64 = 2 * MS;
const HUT_UNIT: u64 = 32 * MS;
const HLT_UNIT: u64 = 4 * MS;
/// Head settle after the last step pulse (5.25" DD drives: 15 ms). The 765
/// does not wait for it; the drive cannot read ID fields until it ends.
const SETTLE_TIME: u64 = 15 * MS;
/// Motor start to full speed (the IBM PC's diskette table allows 500 ms
/// for 5.25" DD drives).
const SPIN_UP: u64 = 500 * MS;
/// Most step pulses RECALIBRATE issues before giving up.
const RECAL_STEPS: u8 = 77;

/// Largest sector an IMD image can hold (N = 6).
const MAX_SECTOR: usize = 8192;

/// One sector of a [`Disk::tracks`] track: its ID field and its data.
#[derive(Clone, Debug, Default)]
pub struct Sector {
    pub c: u8,
    pub h: u8,
    pub r: u8,
    pub n: u8,
    pub data: Vec<u8>,
}

/// A mounted disk image, flattened to 512-byte sectors, or (`tracks`) kept
/// track by track.
#[derive(Clone, Default)]
pub struct Disk {
    pub data: Vec<u8>,
    pub cyls: u8,
    pub heads: u8,
    pub spt: u8,
    /// Vyper single-sided format: track 0 has 10 sectors (+ sector 12).
    pub trk0_spt10: bool,
    /// GW-BASIC key: C=40, R=0x90 sectors stored at LBA 720/721.
    pub trk40_key: bool,
    pub write_protect: bool,
    pub dirty: bool,
    /// Decoded from an IMD file: writes go to memory only (IMD files are
    /// not written back).
    pub imd: bool,
    /// For an IMD image that does not fit the flat layout (other sector
    /// sizes, odd sector numbers or ID fields): the sectors of each track,
    /// cylinder by cylinder, in their order on the disk. `data` is empty.
    pub tracks: Option<Vec<Vec<Sector>>>,
}

impl Disk {
    /// Raw sector image, geometry from its size (table from the RTL).
    pub fn from_raw(data: Vec<u8>) -> Disk {
        let (cyls, heads, spt, t0, t40) = match data.len() {
            163_840 => (40, 1, 8, false, false),
            184_320 => (40, 1, 9, false, false),
            161_792 | 166_400 | 171_008 | 175_616 | 180_224 | 184_832 | 189_440 => {
                (42, 1, 9, true, false)
            }
            204_800 => (40, 1, 10, false, false),
            327_680 => (40, 2, 8, false, false),
            368_640 => (40, 2, 9, false, false),
            369_664 => (40, 2, 9, false, true),
            737_280 => (80, 2, 9, false, false),
            1_228_800 => (80, 2, 15, false, false),
            1_474_560 => (80, 2, 18, false, false),
            n if n < 262_144 => (42, 1, 9, false, false),
            _ => (40, 2, 9, false, false),
        };
        Disk {
            data,
            cyls,
            heads,
            spt,
            trk0_spt10: t0,
            trk40_key: t40,
            write_protect: false,
            dirty: false,
            imd: false,
            tracks: None,
        }
    }

    /// Decode an ImageDisk (.IMD) file (port of the simulator's decoder).
    pub fn from_imd(imd: &[u8]) -> Option<Disk> {
        if imd.len() < 5 || &imd[..4] != b"IMD " {
            return None;
        }
        let mut pos = imd.iter().position(|&b| b == 0x1A)? + 1;
        struct Sec {
            cyl: u8,
            head: u8,
            sec: u8,
            /// Cylinder and head in the ID field.
            id_c: u8,
            id_h: u8,
            n: u8,
            data: Vec<u8>,
        }
        let mut secs = Vec::new();
        let (mut max_cyl, mut max_head, mut trk0_spt, mut other_spt) = (0u8, 0u8, 0u8, 0u8);
        let mut has_key = false;
        while pos + 5 <= imd.len() {
            let cyl = imd[pos + 1];
            let hb = imd[pos + 2];
            let nsec = imd[pos + 3] as usize;
            let ssize = imd[pos + 4];
            pos += 5;
            let head = hb & 0x3F;
            // Sector numbers, then the optional cylinder, head and (size
            // code FFh: 16-bit byte counts) size maps.
            let mut map = |len: usize| {
                let m = imd.get(pos..pos + len).map(<[u8]>::to_vec);
                pos += len;
                m
            };
            let Some(smap) = map(nsec) else { break };
            let cmap = if hb & 0x80 != 0 {
                map(nsec)?
            } else {
                vec![cyl; nsec]
            };
            let hmap = if hb & 0x40 != 0 {
                map(nsec)?
            } else {
                vec![head; nsec]
            };
            let sizes: Vec<u8> = match ssize {
                0..=6 => vec![ssize; nsec],
                0xFF => map(2 * nsec)?
                    .chunks(2)
                    .map(|b| {
                        let len = u16::from_le_bytes([b[0], b[1]]);
                        let ok = len.is_power_of_two() && (128..=8192).contains(&len);
                        ok.then(|| len.trailing_zeros() as u8 - 7)
                    })
                    .collect::<Option<_>>()?,
                _ => return None,
            };
            if nsec >= 8 {
                max_cyl = max_cyl.max(cyl);
                max_head = max_head.max(head);
            }
            if cyl == 0 && head == 0 {
                trk0_spt = trk0_spt.max(nsec as u8);
            } else if nsec >= 8 {
                other_spt = other_spt.max(nsec as u8);
            }
            if cyl == 40 && head < 2 && nsec == 1 && smap[0] == 0x90 && sizes[0] == 2 {
                has_key = true;
            }
            for (i, &id) in smap.iter().enumerate() {
                let sec_bytes = 128usize << sizes[i];
                if pos >= imd.len() {
                    break;
                }
                let st = imd[pos];
                pos += 1;
                let buf = match st {
                    0 => vec![0; sec_bytes],
                    1 | 3 | 5 | 7 => {
                        if pos + sec_bytes > imd.len() {
                            break;
                        }
                        pos += sec_bytes;
                        imd[pos - sec_bytes..pos].to_vec()
                    }
                    2 | 4 | 6 | 8 => {
                        let f = *imd.get(pos)?;
                        pos += 1;
                        vec![f; sec_bytes]
                    }
                    _ => break,
                };
                secs.push(Sec {
                    cyl,
                    head,
                    sec: id,
                    id_c: cmap[i],
                    id_h: hmap[i],
                    n: sizes[i],
                    data: buf,
                });
            }
        }
        let cyls: u8 = if max_cyl >= 44 { 80 } else { 40 };
        let heads: u8 = if max_head > 0 { 2 } else { 1 };
        let vyper = heads == 1 && trk0_spt == 10 && other_spt == 9;
        let spt: u8 = if vyper {
            9
        } else if other_spt > 0 {
            other_spt
        } else if trk0_spt > 0 {
            trk0_spt
        } else {
            9
        };
        let key = cyls == 40 && heads == 2 && spt == 9 && has_key;
        let total =
            cyls as usize * heads as usize * spt as usize + vyper as usize + 2 * key as usize;
        let mut raw = vec![0xF6u8; total * 512];
        // Set when a sector has no place in the flat layout.
        let mut odd = false;
        for s in &secs {
            odd |= s.n != 2 || s.id_c != s.cyl || s.id_h != s.head;
            if key && s.cyl == 40 && s.head < 2 && s.sec == 0x90 {
                let dst = (720 + s.head as usize) * 512;
                let n = s.data.len().min(512);
                raw[dst..dst + n].copy_from_slice(&s.data[..n]);
                continue;
            }
            if s.sec == 0 || s.cyl >= cyls || s.head >= heads {
                odd |= s.sec == 0;
                continue;
            }
            let track = s.cyl as usize * heads as usize + s.head as usize;
            let mut id = s.sec;
            if id & 0x80 != 0 && (1..=spt).contains(&(id & 0x7F)) {
                id &= 0x7F;
            }
            let max = if vyper && track == 0 {
                10
            } else {
                spt as usize
            };
            let ofs = if vyper && track == 0 && s.sec == 12 {
                9
            } else {
                id as usize - 1
            };
            if ofs >= max {
                odd = true;
                continue;
            }
            let mut lba = track * spt as usize + ofs;
            if vyper && track != 0 {
                lba += 1;
            }
            let dst = lba * 512;
            let n = s.data.len().min(512);
            if dst + n <= raw.len() {
                raw[dst..dst + n].copy_from_slice(&s.data[..n]);
            }
        }
        if odd {
            let last = secs.iter().map(|s| s.cyl).max().unwrap_or(0);
            let heads = if secs.iter().any(|s| s.head == 1) {
                2
            } else {
                1
            };
            let mut tracks = vec![Vec::new(); (last as usize + 1) * heads as usize];
            for s in secs {
                if s.head < heads {
                    tracks[s.cyl as usize * heads as usize + s.head as usize].push(Sector {
                        c: s.id_c,
                        h: s.id_h,
                        r: s.sec,
                        n: s.n,
                        data: s.data,
                    });
                }
            }
            return Some(Disk {
                data: Vec::new(),
                cyls: last + 1,
                heads,
                spt: tracks.iter().map(Vec::len).max().unwrap_or(0) as u8,
                trk0_spt10: false,
                trk40_key: false,
                write_protect: false,
                dirty: false,
                imd: true,
                tracks: Some(tracks),
            });
        }
        Some(Disk {
            data: raw,
            cyls: if vyper { 42 } else { cyls },
            heads,
            spt,
            trk0_spt10: vyper,
            trk40_key: key,
            // IMD records no write-protect tab: the disk takes writes, kept
            // in memory (IMD files are not written back).
            write_protect: false,
            dirty: false,
            imd: true,
            tracks: None,
        })
    }

    pub fn load(path: &std::path::Path) -> std::io::Result<Disk> {
        let d = std::fs::read(path)?;
        if let Some(disk) = Disk::from_imd(&d) {
            return Ok(disk);
        }
        Ok(Disk::from_raw(d))
    }

    /// The sectors on a track of a disk kept track by track (none if it
    /// was never formatted); None for a flat image.
    fn track(&self, c: u8, h: u8) -> Option<&[Sector]> {
        let t = self.tracks.as_ref()?;
        let i = c as usize * self.heads as usize + h as usize;
        Some(match t.get(i) {
            Some(t) if h < self.heads => t,
            _ => &[],
        })
    }

    /// FORMAT TRACK's next sector on a disk kept track by track; the
    /// `first` replaces what the track held.
    fn format_sector(&mut self, cyl: u8, head: u8, first: bool, s: Sector) {
        let heads = self.heads as usize;
        let Some(t) = self.tracks.as_mut() else {
            return;
        };
        if head as usize >= heads {
            return;
        }
        let i = cyl as usize * heads + head as usize;
        if i >= t.len() {
            t.resize((cyl as usize + 1) * heads, Vec::new());
        }
        if first {
            t[i].clear();
        }
        let len = |s: &Sector| ID_TO_DATA + s.data.len() as u64 + 2;
        // What does not fit before the index pulse is lost.
        if t[i].iter().map(len).sum::<u64>() + len(&s) <= TRACK_BYTES - INDEX_GAP {
            t[i].push(s);
        }
        self.dirty = true;
    }

    fn sec_valid(&self, c: u8, h: u8, r: u8) -> bool {
        if self.trk40_key && c == 40 && h < self.heads && r == 0x90 {
            return true;
        }
        let t0 = self.trk0_spt10 && c == 0 && h == 0;
        let highbit = c == 0 && h == 0 && self.heads == 1 && self.spt == 8 && r & 0x80 != 0;
        let max_r = if t0 { 10 } else { self.spt };
        let r_eff = if highbit { r & 0x7F } else { r };
        if c >= self.cyls || h >= self.heads || r_eff == 0 {
            return false;
        }
        r_eff <= max_r || (t0 && r == 12)
    }

    fn lba(&self, c: u8, h: u8, r: u8) -> usize {
        if self.trk40_key && c == 40 && r == 0x90 {
            return 720 + h as usize;
        }
        let track = c as usize * self.heads as usize + h as usize;
        let highbit = track == 0 && self.heads == 1 && self.spt == 8 && r & 0x80 != 0;
        let r_eff = if highbit { r & 0x7F } else { r };
        let ofs = if self.trk0_spt10 && track == 0 && r == 12 {
            9
        } else {
            (r_eff as usize).wrapping_sub(1)
        };
        let mut lin = track * self.spt as usize + ofs;
        if self.trk0_spt10 && track != 0 {
            lin += 1;
        }
        lin
    }

    fn read_sector(&self, lba: usize, buf: &mut [u8; 512]) {
        let o = lba * 512;
        if o + 512 <= self.data.len() {
            buf.copy_from_slice(&self.data[o..o + 512]);
        } else {
            buf.fill(0);
        }
    }

    fn write_sector(&mut self, lba: usize, buf: &[u8; 512]) {
        let o = lba * 512;
        if o + 512 <= self.data.len() {
            self.data[o..o + 512].copy_from_slice(buf);
            self.dirty = true;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum St {
    Idle,
    CmdArg,
    IdWait,
    /// A command waiting for its drive's motor to be switched on.
    MotorWait,
    RdXfer,
    WrXfer,
    FmtId,
    Result,
}

pub struct Fdc {
    pub drives: [Option<Disk>; 2],
    /// Latched interrupt (rising edge of INTRQ) -> INT0 and System MCU T1.
    pub int: bool,
    intrq: bool,
    pub drq: bool,
    pub motor: [bool; 2],
    dma_count: u16,
    non_dma: bool,

    st: St,
    op: u8,
    mt: bool,
    args: [u8; 8],
    nargs: usize,
    argi: usize,
    res: [u8; 7],
    res_n: usize,
    res_i: usize,

    pcn: [u8; 4],
    busy: u8,
    seek_pend: u8,
    seek_st0: [u8; 4],

    cur_us: u8,
    cur_hd: u8,
    cur_c: u8,
    cur_h: u8,
    cur_r: u8,
    cur_n: u8,
    eot: u8,
    sec_len: usize,
    byte_i: usize,
    tc_latched: bool,
    fmt_sc: u8,
    fmt_fill: u8,
    fmt_idx: u8,
    fmt_pos: u8,
    /// The sector being transferred on a disk kept track by track.
    cur_sec: usize,
    buf: [u8; MAX_SECTOR],

    now: u64,
    reset_at: Option<u64>,
    seek_at: Option<(u64, u8, u8, u8)>,
    id_at: Option<u64>,
    /// Earliest time the next data byte is available (MFM pacing).
    byte_ready_at: u64,
    /// SPECIFY: step rate, head unload and head load times (raw fields).
    srt: u8,
    hut: u8,
    hlt: u8,
    /// Drive whose head is loaded, and until when (HUT after the last
    /// command; u64::MAX while one runs).
    head_us: u8,
    head_until: u64,
    /// Per drive: when the head has settled after its last step.
    settle_until: [u64; 4],
    /// The current command may not see an ID field before this time
    /// (head load, settle, spin-up).
    search_from: u64,
    /// The current command's search began here (head loaded): the 765
    /// counts index pulses from it.
    index_from: u64,
    /// Per drive: when its motor reached speed (None: motor off).
    speed_at: [Option<u64>; 2],
}

impl Default for Fdc {
    fn default() -> Self {
        Self::new()
    }
}

impl Fdc {
    pub fn new() -> Self {
        Fdc {
            drives: [None, None],
            int: false,
            intrq: false,
            drq: false,
            motor: [false; 2],
            dma_count: 0,
            non_dma: false,
            st: St::Idle,
            op: 0,
            mt: false,
            args: [0; 8],
            nargs: 0,
            argi: 0,
            res: [0; 7],
            res_n: 0,
            res_i: 0,
            pcn: [0; 4],
            busy: 0,
            seek_pend: 0,
            seek_st0: [0; 4],
            cur_us: 0,
            cur_hd: 0,
            cur_c: 0,
            cur_h: 0,
            cur_r: 1,
            cur_n: 2,
            eot: 9,
            sec_len: 512,
            byte_i: 0,
            tc_latched: false,
            fmt_sc: 9,
            fmt_fill: 0xF6,
            fmt_idx: 0,
            fmt_pos: 0,
            cur_sec: 0,
            buf: [0; MAX_SECTOR],
            now: 0,
            reset_at: None,
            seek_at: None,
            id_at: None,
            byte_ready_at: 0,
            srt: 0,
            hut: 0,
            hlt: 0,
            head_us: 0,
            head_until: 0,
            settle_until: [0; 4],
            search_from: 0,
            index_from: 0,
            speed_at: [None; 2],
        }
    }

    /// Board reset (disks stay mounted).
    pub fn reset(&mut self) {
        let drives = std::mem::take(&mut self.drives);
        *self = Fdc::new();
        self.drives = drives;
    }

    fn set_intrq(&mut self, v: bool) {
        if v && !self.intrq {
            self.int = true;
        }
        self.intrq = v;
    }

    fn sw_reset(&mut self) {
        self.st = St::Idle;
        self.set_intrq(false);
        self.non_dma = false;
        self.pcn = [0; 4];
        self.seek_st0 = [0; 4];
        self.busy = 0;
        self.seek_pend = 0;
        self.seek_at = None;
        self.id_at = None;
        self.tc_latched = false;
        self.reset_at = Some(self.now + RESET_DELAY);
    }

    /// Process timed events up to `t`.
    pub fn run_until(&mut self, t: u64) {
        self.now = t;
        if let Some(at) = self.reset_at {
            if t >= at && self.st == St::Idle {
                self.reset_at = None;
                for i in 0..4 {
                    self.seek_st0[i] = 0xC0 | i as u8;
                }
                self.seek_pend = 0xF;
                self.set_intrq(true);
            }
        }
        if let Some((at, us, pcn, st0)) = self.seek_at {
            if t >= at {
                self.seek_at = None;
                self.pcn[us as usize] = pcn;
                self.seek_st0[us as usize] = st0;
                self.seek_pend |= 1 << us;
                self.set_intrq(true);
            }
        }
        if let Some(at) = self.id_at {
            if t >= at {
                self.id_at = None;
                self.set_intrq(true);
                self.st = St::Result;
            }
        }
        // The next byte comes off (or must go onto) the disk one byte time
        // after this one was due: if the host has not serviced it by then,
        // the 765 stops with Overrun.
        if matches!(self.st, St::RdXfer | St::WrXfer | St::FmtId)
            && t >= self.byte_ready_at + BYTE_TIME
        {
            self.overrun(self.byte_ready_at + BYTE_TIME);
        }
        self.update_drq();
    }

    /// End the transfer with Overrun (ST1 bit 4) at time `at`.
    fn overrun(&mut self, at: u64) {
        let base = self.cur_hd << 2 | self.cur_us;
        let (c, h, r, n) = (self.cur_c, self.cur_h, self.cur_r, self.cur_n);
        let now = self.now;
        self.now = at;
        self.result_now_int([0x40 | base, 0x10, 0, c, h, r, n]);
        self.now = now;
    }

    fn update_drq(&mut self) {
        self.drq = !self.non_dma
            && matches!(self.st, St::RdXfer | St::WrXfer | St::FmtId)
            && self.now >= self.byte_ready_at;
    }

    pub fn msr(&self) -> u8 {
        let cb = (self.st != St::Idle) as u8;
        let ready = self.now >= self.byte_ready_at;
        let (rqm, dio, ndm) = match self.st {
            St::Idle | St::CmdArg => (true, false, false),
            St::RdXfer if self.non_dma => (ready, true, true),
            St::WrXfer | St::FmtId if self.non_dma => (ready, false, true),
            St::Result => (true, true, false),
            _ => (false, false, false),
        };
        (rqm as u8) << 7 | (dio as u8) << 6 | (ndm as u8) << 5 | cb << 4 | self.busy
    }

    pub fn ctrl_write(&mut self, v: u8, now: u64) {
        self.now = now;
        if v & 1 == 0 {
            self.motor = [v & 2 != 0, false];
        } else {
            self.motor = [false, v & 2 != 0];
        }
        for i in 0..2 {
            if !self.motor[i] {
                self.speed_at[i] = None;
            } else if self.speed_at[i].is_none() {
                self.speed_at[i] = Some(now + SPIN_UP);
            }
        }
        if v & 4 != 0 {
            self.sw_reset();
        } else if self.st == St::MotorWait && self.motor_on(self.args[0] & 3) {
            self.dispatch();
        }
    }

    fn motor_on(&self, us: u8) -> bool {
        us < 2 && self.motor[us as usize]
    }

    pub fn dma_count_write(&mut self, v: u16) {
        self.dma_count = v;
    }

    pub fn irq_clear(&mut self) {
        self.int = false;
    }

    /// TC is pulsed on a DMA data access while the count is zero.
    fn dma_tick(&mut self) -> bool {
        if self.dma_count == 0 {
            true
        } else {
            self.dma_count -= 1;
            false
        }
    }

    pub fn dma_read(&mut self) -> u8 {
        let tc = self.dma_tick();
        if self.st == St::RdXfer && !self.non_dma {
            self.read_byte(tc)
        } else {
            self.buf[self.byte_i & (MAX_SECTOR - 1)]
        }
    }

    pub fn dma_write(&mut self, v: u8) {
        let tc = self.dma_tick();
        if !self.non_dma {
            match self.st {
                St::WrXfer => self.write_byte(v, tc),
                St::FmtId => self.fmt_byte(v, tc),
                _ => {}
            }
        }
    }

    pub fn fifo_read(&mut self, now: u64) -> u8 {
        self.now = now;
        match self.st {
            St::Result => {
                let v = self.res[self.res_i];
                if self.op != 0x08 {
                    self.set_intrq(false);
                }
                self.res_i += 1;
                if self.res_i >= self.res_n {
                    self.st = St::Idle;
                }
                v
            }
            St::RdXfer if self.non_dma => self.read_byte(false),
            _ => self.buf[self.byte_i & (MAX_SECTOR - 1)],
        }
    }

    pub fn fifo_write(&mut self, v: u8, now: u64) {
        self.now = now;
        match self.st {
            St::Idle => {
                self.op = v & 0x1F;
                self.mt = v & 0x80 != 0;
                self.argi = 0;
                self.nargs = match self.op {
                    0x03 => 2,
                    0x04 | 0x07 | 0x0A => 1,
                    0x05 | 0x06 | 0x09 | 0x0C => 8,
                    0x0D => 5,
                    0x0F => 2,
                    _ => 0,
                };
                self.set_intrq(false);
                if self.nargs == 0 {
                    self.dispatch();
                } else {
                    self.st = St::CmdArg;
                }
            }
            St::CmdArg => {
                self.args[self.argi] = v;
                self.argi += 1;
                if self.argi >= self.nargs {
                    self.dispatch();
                }
            }
            St::WrXfer if self.non_dma => self.write_byte(v, false),
            St::FmtId if self.non_dma => self.fmt_byte(v, false),
            _ => {}
        }
        self.update_drq();
    }

    fn result(&mut self, bytes: &[u8]) {
        self.res[..bytes.len()].copy_from_slice(bytes);
        self.res_n = bytes.len();
        self.res_i = 0;
        self.st = St::Result;
    }

    /// Result after the ID-search delay (INT on completion).
    fn result_delayed(&mut self, bytes: [u8; 7]) {
        self.result_at(bytes, self.now + ID_DELAY);
    }

    /// Result (INT) at time `at`.
    fn result_at(&mut self, bytes: [u8; 7], at: u64) {
        self.unload_after(at);
        self.res = bytes;
        self.res_n = 7;
        self.res_i = 0;
        self.st = St::IdWait;
        self.id_at = Some(at.max(self.now));
    }

    fn step_time(&self) -> u64 {
        (16 - self.srt as u64) * SRT_UNIT
    }

    /// The head unloads HUT after a command ends (HUT 0 = 16 units).
    fn unload_after(&mut self, end: u64) {
        let hut = if self.hut == 0 { 16 } else { self.hut as u64 };
        self.head_until = end + hut * HUT_UNIT;
    }

    /// A read/write-type command on drive `us` starts: load the head if
    /// it is not (HLT; 0 = 128 units), and set when the ID search can
    /// begin (after the head load and any head settle).
    fn start_search(&mut self, us: u8) {
        let load = if self.head_us == us && self.now < self.head_until {
            0
        } else {
            let hlt = if self.hlt == 0 { 128 } else { self.hlt as u64 };
            hlt * HLT_UNIT
        };
        self.head_us = us;
        self.head_until = u64::MAX;
        self.index_from = self.now + load;
        let speed = if us < 2 {
            self.speed_at[us as usize].unwrap_or(0)
        } else {
            0
        };
        self.search_from = self
            .index_from
            .max(self.settle_until[us as usize & 3])
            .max(speed);
    }

    /// When the current command can first read an ID field.
    fn origin(&self) -> u64 {
        self.now.max(self.search_from)
    }

    /// Seek drive `us` by `steps` to cylinder `pcn`: the interrupt follows
    /// the last step pulse; the head settles after it.
    fn seek(&mut self, us: u8, steps: u64, pcn: u8, st0: u8) {
        let t = if steps == 0 {
            SEEK_DELAY
        } else {
            steps * self.step_time()
        };
        let at = self.now + t;
        if steps > 0 {
            self.settle_until[us as usize & 3] = at + SETTLE_TIME;
        }
        self.seek_at = Some((at, us, pcn, st0));
    }

    /// The first time at or after `t` that the head is `ofs` byte times
    /// past the index pulse. The disk turns continuously.
    fn time_at(t: u64, ofs: u64) -> u64 {
        let target = (ofs * BYTE_TIME) % REV_TIME;
        t + (target + REV_TIME - t % REV_TIME) % REV_TIME
    }

    /// Sector pitch for a track of `n` sectors (standard gaps, shrunk to
    /// fit when there are more sectors than a standard track holds).
    fn pitch(n: u8) -> u64 {
        Self::pitch_of(n, 512)
    }

    /// The same for sectors of `len` bytes.
    fn pitch_of(n: u8, len: u64) -> u64 {
        (SECTOR_PITCH - 512 + len).min((TRACK_BYTES - INDEX_GAP) / n.max(1) as u64)
    }

    /// Byte offset from the index pulse of each ID field on a track of a
    /// disk kept track by track: standard gaps, shrunk to fit; evenly
    /// spaced if the sectors alone are more than a turn.
    fn id_offsets(track: &[Sector]) -> Vec<u64> {
        let room = TRACK_BYTES - INDEX_GAP;
        let n = track.len().max(1) as u64;
        let used: u64 = track
            .iter()
            .map(|s| ID_TO_DATA + s.data.len() as u64 + 2)
            .sum();
        let gap = (room.saturating_sub(used) / n).min(80);
        let mut at = INDEX_GAP;
        (0..n)
            .zip(track)
            .map(|(i, s)| {
                if used > room {
                    return INDEX_GAP + i * room / n;
                }
                let ofs = at;
                at += ID_TO_DATA + s.data.len() as u64 + 2 + gap;
                ofs
            })
            .collect()
    }

    /// On a disk kept track by track: the next sector to come round whose
    /// ID field is `cur_c/h/r/n`, as its place on the track and the time of
    /// its ID field; else ST2 (Wrong Cylinder if an ID names another one).
    fn find(&self) -> Result<(usize, u64), u8> {
        let track = self
            .disk(self.cur_us)
            .and_then(|d| d.track(self.pcn[self.cur_us as usize & 3], self.cur_hd))
            .unwrap_or(&[]);
        let id = (self.cur_c, self.cur_h, self.cur_r, self.cur_n);
        track
            .iter()
            .zip(Self::id_offsets(track))
            .enumerate()
            .filter(|(_, (s, _))| (s.c, s.h, s.r, s.n) == id)
            .map(|(i, (_, ofs))| (i, Self::time_at(self.origin(), ofs)))
            .min_by_key(|&(_, at)| at)
            .ok_or(if track.iter().any(|s| s.c != self.cur_c) {
                0x10
            } else {
                0
            })
    }

    /// Start on the sector `find` gave.
    fn begin_sector(&mut self, i: usize, id_at: u64) {
        self.cur_sec = i;
        self.byte_i = 0;
        if self.st == St::RdXfer {
            self.load_sector();
        }
        self.byte_ready_at = id_at + (ID_TO_DATA + 1) * BYTE_TIME;
    }

    /// Sectors on track (c, h) of drive `us` and the physical slot of
    /// sector `r` (a flat image's sectors are laid out in order, without
    /// the interleave an IMD file may record).
    fn layout(&self, us: u8, c: u8, h: u8) -> u8 {
        match self.disk(us) {
            Some(d) if d.trk40_key && c == 40 => 1,
            Some(d) if d.trk0_spt10 && c == 0 && h == 0 => 11,
            Some(d) => d.spt,
            None => 9,
        }
    }

    fn slot(&self, us: u8, c: u8, r: u8) -> u8 {
        let n = self.layout(us, c, 0);
        match self.disk(us) {
            Some(d) if d.trk40_key && c == 40 => 0,
            Some(d) if d.trk0_spt10 && c == 0 && r == 12 => 10,
            _ => (r & 0x7F).wrapping_sub(1) % n.max(1),
        }
    }

    /// Byte offset from the index pulse of sector `r`'s ID field.
    fn id_offset(&self, us: u8, c: u8, h: u8, r: u8) -> u64 {
        INDEX_GAP + self.slot(us, c, r) as u64 * Self::pitch(self.layout(us, c, h))
    }

    /// When sector `r`'s first data byte is available, searching from now.
    fn data_ready_at(&self, us: u8, c: u8, h: u8, r: u8) -> u64 {
        Self::time_at(self.origin(), self.id_offset(us, c, h, r)) + (ID_TO_DATA + 1) * BYTE_TIME
    }

    /// The 765 gives up a search at the second index pulse after `from`.
    fn not_found_at(from: u64) -> u64 {
        Self::time_at(from + 1, 0) + REV_TIME
    }

    /// The current command's search deadline (second index pulse after
    /// the head loaded; index pulses come while the disk spins up).
    fn deadline(&self) -> u64 {
        Self::not_found_at(self.index_from)
    }

    /// ST1 for a search that read nothing usable by the deadline: Missing
    /// Address Mark if no ID field was readable at all (still spinning up),
    /// else No Data.
    fn search_st1(&self) -> u8 {
        if self.search_from >= self.deadline() {
            0x01
        } else {
            0x04
        }
    }

    fn result_now_int(&mut self, bytes: [u8; 7]) {
        self.unload_after(self.now);
        self.res = bytes;
        self.res_n = 7;
        self.res_i = 0;
        self.st = St::Result;
        self.set_intrq(true);
    }

    fn disk(&self, us: u8) -> Option<&Disk> {
        if us < 2 {
            self.drives[us as usize].as_ref()
        } else {
            None
        }
    }

    fn dispatch(&mut self) {
        let a = self.args;
        let us = a[0] & 3;
        let hd = (a[0] >> 2) & 1;
        let st0_err = 0x40 | (hd << 2) | us;
        match self.op {
            0x03 => {
                self.srt = a[0] >> 4;
                self.hut = a[0] & 0xF;
                self.hlt = a[1] >> 1;
                self.non_dma = a[1] & 1 != 0;
                self.st = St::Idle;
            }
            0x04 => {
                let (wp, two) = match self.disk(us) {
                    Some(d) => (d.write_protect, d.heads == 2),
                    None => (false, false),
                };
                let st3 = (wp as u8) << 6
                    | 0x20
                    | ((us < 2 && self.pcn[us as usize] == 0) as u8) << 4
                    | ((us < 2 && two) as u8) << 3
                    | hd << 2
                    | us;
                self.result(&[st3]);
            }
            0x07 => {
                self.busy |= 1 << us;
                let st0 = if us >= 2 { 0x70 | us } else { 0x20 | us };
                // Steps out until TRK0 (the head is where the PCN says).
                let steps = self.pcn[us as usize].min(RECAL_STEPS) as u64;
                let steps = if us >= 2 { 0 } else { steps };
                self.seek(us, steps, 0, st0);
                self.st = St::Idle;
            }
            0x08 => {
                self.set_intrq(false);
                if self.seek_pend != 0 {
                    let d = self.seek_pend.trailing_zeros() as usize;
                    self.seek_pend &= !(1 << d);
                    self.busy &= !(1 << d);
                    self.result(&[self.seek_st0[d], self.pcn[d]]);
                } else {
                    self.result(&[0x80]);
                }
            }
            0x0F => {
                self.busy |= 1 << us;
                let steps = self.pcn[us as usize].abs_diff(a[1]) as u64;
                self.seek(us, steps, a[1], 0x20 | (hd << 2) | us);
                self.st = St::Idle;
            }
            0x0A => {
                if self.disk(us).is_some() && !self.motor_on(us) {
                    self.st = St::MotorWait;
                    return;
                }
                self.start_search(us);
                let pcn = self.pcn[us as usize];
                if let Some(track) = self.disk(us).and_then(|d| d.track(pcn, hd)) {
                    // The next ID field to pass the head, as recorded.
                    let next = track
                        .iter()
                        .zip(Self::id_offsets(track))
                        .map(|(s, ofs)| (Self::time_at(self.origin(), ofs), [s.c, s.h, s.r, s.n]))
                        .min();
                    let d = self.deadline();
                    match next {
                        Some((at, [c, h, r, n])) if at < d => self
                            .result_at([hd << 2 | us, 0, 0, c, h, r, n], at + ID_FIELD * BYTE_TIME),
                        _ => self.result_at([st0_err, 0x01, 0, pcn, hd, 1, 2], d),
                    }
                    return;
                }
                let (ok, key) = match self.disk(us) {
                    Some(d) => {
                        let key = d.trk40_key && pcn == 40;
                        (key || (pcn < d.cyls && hd < d.heads), key)
                    }
                    None => (false, false),
                };
                if !ok {
                    let at = if self.disk(us).is_some() {
                        self.deadline()
                    } else {
                        self.now + ID_DELAY
                    };
                    self.result_at([st0_err, 0x05, 0, pcn, hd, 1, 2], at);
                } else {
                    // The next ID field to pass the head.
                    let n = self.layout(us, pcn, hd);
                    let pitch = Self::pitch(n);
                    let (at, slot) = (0..n)
                        .map(|s| {
                            (
                                Self::time_at(self.origin(), INDEX_GAP + s as u64 * pitch),
                                s,
                            )
                        })
                        .min()
                        .unwrap_or((self.now, 0));
                    let r = if key {
                        0x90
                    } else if slot == 10 {
                        12
                    } else {
                        slot + 1
                    };
                    if at >= self.deadline() {
                        // Nothing readable before the second index pulse.
                        let d = self.deadline();
                        self.result_at([st0_err, 0x01, 0, pcn, hd, 1, 2], d);
                    } else {
                        self.result_at(
                            [hd << 2 | us, 0, 0, pcn, hd, r, 2],
                            at + ID_FIELD * BYTE_TIME,
                        );
                    }
                }
            }
            0x06 | 0x0C | 0x05 | 0x09 => {
                if self.disk(us).is_some() && !self.motor_on(us) {
                    self.st = St::MotorWait;
                    return;
                }
                self.start_search(us);
                let write = matches!(self.op, 0x05 | 0x09);
                self.cur_us = us;
                self.cur_hd = hd;
                self.cur_c = a[1];
                self.cur_h = a[2];
                self.cur_r = a[3];
                self.cur_n = a[4];
                self.eot = a[5];
                self.tc_latched = false;
                self.byte_i = 0;
                self.sec_len = match a[4] {
                    0 => 128,
                    1 => 256,
                    _ => 512,
                };
                let chrn = [a[1], a[2], a[3], a[4]];
                let fail =
                    |st1: u8, st2: u8| [st0_err, st1, st2, chrn[0], chrn[1], chrn[2], chrn[3]];
                let pcn = self.pcn[us as usize];
                match self.disk(us) {
                    None => self.result_delayed(fail(0x05, 0)),
                    Some(d) if write && d.write_protect => self.result_delayed(fail(0x02, 0)),
                    Some(d) if d.tracks.is_some() => match self.find() {
                        Ok((i, id_at)) if id_at < self.deadline() => {
                            self.sec_len = 128 << a[4];
                            self.st = if write { St::WrXfer } else { St::RdXfer };
                            self.begin_sector(i, id_at);
                        }
                        found => {
                            let at = self.deadline();
                            let st1 = self.search_st1();
                            self.result_at(fail(st1, found.err().unwrap_or(0)), at)
                        }
                    },
                    Some(d) if a[1] != pcn || !d.sec_valid(a[1], a[2], a[3]) => {
                        let at = self.deadline();
                        let st1 = self.search_st1();
                        self.result_at(fail(st1, if a[1] != pcn { 0x10 } else { 0 }), at)
                    }
                    Some(_)
                        if Self::time_at(self.origin(), self.id_offset(us, pcn, a[2], a[3]))
                            >= self.deadline() =>
                    {
                        // The sector's ID field does not come round (the
                        // disk still spinning up) before the second index.
                        let at = self.deadline();
                        let st1 = self.search_st1();
                        self.result_at(fail(st1, 0), at)
                    }
                    Some(_) => {
                        if write {
                            self.st = St::WrXfer;
                        } else {
                            self.load_sector();
                            self.st = St::RdXfer;
                        }
                        self.byte_ready_at = self.data_ready_at(us, pcn, a[2], a[3]);
                    }
                }
            }
            0x0D => {
                if self.disk(us).is_some() && !self.motor_on(us) {
                    self.st = St::MotorWait;
                    return;
                }
                self.start_search(us);
                let pcn = self.pcn[us as usize];
                self.cur_us = us;
                self.cur_hd = hd;
                self.cur_c = pcn;
                self.cur_h = hd;
                self.cur_r = 1;
                self.cur_n = a[1];
                self.fmt_sc = a[2];
                self.fmt_fill = a[4];
                self.fmt_idx = 0;
                self.fmt_pos = 0;
                self.tc_latched = false;
                let (ok, wp) = match self.disk(us) {
                    Some(d) => (true, d.write_protect),
                    None => (false, false),
                };
                if !ok || wp {
                    self.result_delayed([
                        st0_err,
                        if wp { 0x02 } else { 0x05 },
                        0,
                        pcn,
                        hd,
                        1,
                        a[1],
                    ]);
                } else if a[2] == 0 {
                    self.result_delayed([hd << 2 | us, 0, 0, pcn, hd, 1, a[1]]);
                } else {
                    // Formatting starts at the index pulse; the 765 asks
                    // for each sector's C, H, R, N before its ID field.
                    self.st = St::FmtId;
                    self.byte_ready_at = Self::time_at(self.origin(), INDEX_GAP);
                }
            }
            _ => self.result(&[0x80]),
        }
        self.update_drq();
    }

    fn load_sector(&mut self) {
        let us = self.cur_us as usize;
        let pcn = self.pcn[us & 3];
        if let Some(d) = self.drives[us & 1].as_ref() {
            if let Some(t) = d.track(pcn, self.cur_hd) {
                if let Some(s) = t.get(self.cur_sec) {
                    self.buf[..s.data.len()].copy_from_slice(&s.data);
                }
                self.byte_i = 0;
                return;
            }
            let lba = d.lba(self.cur_c, self.cur_h, self.cur_r);
            let mut b = [0u8; 512];
            d.read_sector(lba, &mut b);
            self.buf[..512].copy_from_slice(&b);
        }
        self.byte_i = 0;
    }

    fn store_sector(&mut self) {
        let us = self.cur_us as usize;
        let (c, h, r) = (self.cur_c, self.cur_h, self.cur_r);
        let mut b = [0u8; 512];
        b.copy_from_slice(&self.buf[..512]);
        let (pcn, hd) = (self.pcn[us & 3], self.cur_hd);
        if let Some(d) = self.drives[us & 1].as_mut() {
            let track = pcn as usize * d.heads as usize + hd as usize;
            if let Some(t) = d.tracks.as_mut() {
                if let Some(s) = t.get_mut(track).and_then(|t| t.get_mut(self.cur_sec)) {
                    let n = s.data.len();
                    s.data.copy_from_slice(&self.buf[..n]);
                    d.dirty = true;
                }
                return;
            }
            let lba = d.lba(c, h, r);
            d.write_sector(lba, &b);
        }
    }

    /// Advance C/H/R after a sector; returns (next CHR, EOT reached without TC).
    fn next_chr(&self, tc: bool) -> (u8, u8, u8, bool) {
        let heads = self.disk(self.cur_us).map_or(1, |d| d.heads);
        if self.cur_r != self.eot {
            (self.cur_c, self.cur_h, self.cur_r.wrapping_add(1), false)
        } else if self.mt && self.cur_h == 0 && heads == 2 {
            (self.cur_c, 1, 1, false)
        } else if !tc {
            (self.cur_c, self.cur_h, self.cur_r, true)
        } else {
            (
                self.cur_c.wrapping_add(1),
                if self.mt { 0 } else { self.cur_h },
                1,
                false,
            )
        }
    }

    /// End of a sector: finish with a result or continue to the next one.
    fn sector_done(&mut self, tc: bool) {
        let (c, h, r, eot_no_tc) = self.next_chr(tc);
        self.cur_c = c;
        self.cur_h = h;
        self.cur_r = r;
        let base = self.cur_hd << 2 | self.cur_us;
        if tc || eot_no_tc {
            let st0 = if eot_no_tc { 0x40 | base } else { base };
            let st1 = if eot_no_tc { 0x80 } else { 0 };
            self.result_now_int([st0, st1, 0, c, h, r, self.cur_n]);
        } else if self.disk(self.cur_us).is_some_and(|d| d.tracks.is_some()) {
            // Multi-track goes on to side 1; otherwise the head stays.
            if self.mt && r == 1 && h == 1 {
                self.cur_hd = 1;
            }
            match self.find() {
                Ok((i, id_at)) => self.begin_sector(i, id_at),
                Err(st2) => {
                    let at = Self::not_found_at(self.now);
                    self.result_at([0x40 | base, 0x04, st2, c, h, r, self.cur_n], at);
                }
            }
        } else if !self.disk(self.cur_us).is_some_and(|d| d.sec_valid(c, h, r)) {
            let at = Self::not_found_at(self.now);
            self.result_at([0x40 | base, 0x04, 0, c, h, r, self.cur_n], at);
        } else {
            if self.st == St::RdXfer {
                self.load_sector();
            } else {
                self.byte_i = 0;
            }
            // The next sector's data comes round after its ID field.
            self.byte_ready_at = self.data_ready_at(self.cur_us, c, h, r);
        }
    }

    fn read_byte(&mut self, tc_pulse: bool) -> u8 {
        let v = self.buf[self.byte_i & (MAX_SECTOR - 1)];
        let hit_tc = self.tc_latched || tc_pulse;
        self.byte_ready_at += BYTE_TIME;
        if hit_tc || self.byte_i + 1 >= self.sec_len {
            self.sector_done(hit_tc);
        } else {
            self.byte_i += 1;
        }
        self.update_drq();
        v
    }

    fn write_byte(&mut self, v: u8, tc_pulse: bool) {
        self.buf[self.byte_i & (MAX_SECTOR - 1)] = v;
        let hit_tc = self.tc_latched || tc_pulse;
        if hit_tc {
            self.tc_latched = true;
        }
        self.byte_ready_at += BYTE_TIME;
        if hit_tc || self.byte_i + 1 >= self.sec_len {
            for b in &mut self.buf[self.byte_i + 1..] {
                *b = 0;
            }
            self.store_sector();
            let tc = self.tc_latched;
            self.sector_done(tc);
        } else {
            self.byte_i += 1;
        }
        self.update_drq();
    }

    fn fmt_byte(&mut self, v: u8, tc_pulse: bool) {
        if tc_pulse {
            self.tc_latched = true;
        }
        match self.fmt_pos {
            0 => self.cur_c = v,
            1 => self.cur_h = v,
            2 => self.cur_r = v,
            _ => self.cur_n = v,
        }
        self.byte_ready_at += BYTE_TIME;
        if self.fmt_pos == 3 {
            self.fmt_pos = 0;
            if self.disk(self.cur_us).is_some_and(|d| d.tracks.is_some()) {
                let s = Sector {
                    c: self.cur_c,
                    h: self.cur_h,
                    r: self.cur_r,
                    n: self.cur_n.min(6),
                    data: vec![self.fmt_fill; 128 << self.cur_n.min(6)],
                };
                let us = self.cur_us as usize;
                let (pcn, hd, first) = (self.pcn[us & 3], self.cur_hd, self.fmt_idx == 0);
                if let Some(d) = self.drives[us & 1].as_mut() {
                    d.format_sector(pcn, hd, first, s);
                }
            } else {
                self.buf = [self.fmt_fill; MAX_SECTOR];
                self.store_sector();
            }
            if self.tc_latched || self.fmt_idx + 1 >= self.fmt_sc {
                // The 765 writes gap 4b to the next index pulse.
                let base = self.cur_hd << 2 | self.cur_us;
                let at = Self::time_at(self.now + 1, 0);
                self.result_at(
                    [base, 0, 0, self.cur_c, self.cur_h, self.cur_r, self.cur_n],
                    at,
                );
            } else {
                self.fmt_idx += 1;
                // The next sector's ID bytes, one pitch after this one's.
                let len = 128 << self.args[1].min(6);
                self.byte_ready_at += (Self::pitch_of(self.fmt_sc, len) - 4) * BYTE_TIME;
            }
        } else {
            self.fmt_pos += 1;
        }
        self.update_drq();
    }
}

state::state!(Sector {
    c, h, r, n, data,
});
state::state!(Disk {
    data, cyls, heads, spt, trk0_spt10, trk40_key, write_protect, dirty, imd,
    tracks,
});
state::state_enum!(St {
    Idle, CmdArg, IdWait, MotorWait, RdXfer, WrXfer, FmtId, Result,
});
state::state!(Fdc {
    drives, int, intrq, drq, motor, dma_count, non_dma, st, op, mt, args,
    nargs, argi, res, res_n, res_i, pcn, busy, seek_pend, seek_st0, cur_us,
    cur_hd, cur_c, cur_h, cur_r, cur_n, eot, sec_len, byte_i, tc_latched,
    fmt_sc, fmt_fill, fmt_idx, fmt_pos, cur_sec, buf, now, reset_at, seek_at,
    id_at, byte_ready_at, srt, hut, hlt, head_us, head_until, settle_until,
    search_from, index_from, speed_at,
});

#[cfg(test)]
mod tests {
    use super::*;

    /// Drive A's motor on and already at speed.
    fn spun(f: &mut Fdc) {
        f.motor = [true, false];
        f.speed_at = [Some(0), None];
    }

    fn disk360() -> Disk {
        let mut d = vec![0u8; 368_640];
        for (i, b) in d.iter_mut().enumerate() {
            *b = (i / 512) as u8;
        }
        Disk::from_raw(d)
    }

    #[test]
    fn read_sector_non_dma() {
        let mut f = Fdc::new();
        f.drives[0] = Some(disk360());
        spun(&mut f);
        let mut t = 0;
        // SPECIFY non-DMA
        for b in [0x03, 0xDF, 0x03] {
            f.fifo_write(b, t);
        }
        // READ DATA C=0 H=1 R=3 N=2 EOT=9 (LBA 9*1+2 = 11)
        for b in [0x46, 0x04, 0x00, 0x01, 0x03, 0x02, 0x09, 0x2A, 0xFF] {
            f.fifo_write(b, t);
        }
        let mut got = Vec::new();
        // Sector 3's data comes round after the index gap and two sectors.
        t = f.byte_ready_at - BYTE_TIME;
        assert_eq!(t, (INDEX_GAP + 2 * SECTOR_PITCH + ID_TO_DATA) * BYTE_TIME);
        for _ in 0..512 {
            t += BYTE_TIME;
            f.run_until(t);
            assert_eq!(f.msr() & 0xE0, 0xE0, "RQM|DIO|NDM during execution");
            got.push(f.fifo_read(t));
        }
        assert!(got.iter().all(|&b| b == 11));
        // No TC in non-DMA mode: continues with R=4; stop after one more byte via EOT? read on.
        assert_eq!(f.st, St::RdXfer);
    }

    /// Start READ DATA (non-DMA) of C=0 H=0 R=`r` at time `t`.
    fn start_read(f: &mut Fdc, t: u64, r: u8) {
        for b in [0x03, 0xDF, 0x03] {
            f.fifo_write(b, t);
        }
        for b in [0x46, 0x00, 0x00, 0x00, r, 0x02, 0x09, 0x2A, 0xFF] {
            f.fifo_write(b, t);
        }
    }

    #[test]
    fn rotation_latency() {
        let mut f = Fdc::new();
        f.drives[0] = Some(disk360());
        spun(&mut f);
        // Just past sector 1's ID field: almost a whole turn to wait.
        let t = REV_TIME * 3 + (INDEX_GAP + 1) * BYTE_TIME;
        start_read(&mut f, t, 1);
        let wait = f.byte_ready_at - t;
        assert_eq!(wait, REV_TIME + (ID_TO_DATA) * BYTE_TIME);
        assert!(f.msr() & 0x80 == 0, "no RQM while the sector comes round");
    }

    #[test]
    fn consecutive_sectors_follow_without_a_lost_turn() {
        let mut f = Fdc::new();
        f.drives[0] = Some(disk360());
        spun(&mut f);
        start_read(&mut f, 0, 1);
        let mut t = f.byte_ready_at;
        for _ in 0..512 {
            f.run_until(t);
            f.fifo_read(t);
            t += BYTE_TIME;
        }
        // Sector 2: CRC, gap 3 and its ID field pass first.
        let gap = f.byte_ready_at - (t - BYTE_TIME);
        assert_eq!(gap, (SECTOR_PITCH - 512 + 1) * BYTE_TIME);
        assert_eq!(f.cur_r, 2);
    }

    #[test]
    fn missing_sector_takes_two_index_pulses() {
        let mut f = Fdc::new();
        f.drives[0] = Some(disk360());
        spun(&mut f);
        start_read(&mut f, 100 * BYTE_TIME, 20);
        assert_eq!(f.st, St::IdWait);
        f.run_until(REV_TIME + 10);
        assert_eq!(f.st, St::IdWait, "first index pulse");
        f.run_until(2 * REV_TIME);
        assert_eq!(f.st, St::Result);
        assert_eq!(f.res[1], 0x04, "No Data");
    }

    #[test]
    fn read_id_returns_the_sector_under_the_head() {
        let mut f = Fdc::new();
        f.drives[0] = Some(disk360());
        spun(&mut f);
        // Between sector 4's and sector 5's ID fields.
        let t = (INDEX_GAP + 3 * SECTOR_PITCH + 30) * BYTE_TIME;
        specify_bios(&mut f, t); // head load 4 ms: still before sector 5
        for b in [0x4A, 0x00] {
            f.fifo_write(b, t);
        }
        f.run_until(t + REV_TIME);
        assert_eq!(f.st, St::Result);
        assert_eq!(f.res[5], 5);
    }

    /// SPECIFY SRT=C (8 ms steps), HUT=F (480 ms), HLT=1 (4 ms), DMA.
    fn specify_bios(f: &mut Fdc, t: u64) {
        for b in [0x03, 0xCF, 0x02] {
            f.fifo_write(b, t);
        }
    }

    /// Time of the seek interrupt after `cmd` at `t`.
    fn seek_done(f: &mut Fdc, t: u64, cmd: &[u8]) -> u64 {
        for &b in cmd {
            f.fifo_write(b, t);
        }
        let mut u = t;
        while !f.int {
            u += 100 * US;
            f.run_until(u);
        }
        f.irq_clear();
        f.fifo_write(0x08, u); // SENSE INTERRUPT STATUS
        f.fifo_read(u);
        f.fifo_read(u);
        u - t
    }

    #[test]
    fn seek_steps_at_the_specified_rate() {
        let mut f = Fdc::new();
        f.drives[0] = Some(disk360());
        spun(&mut f);
        specify_bios(&mut f, 0);
        // SEEK 0 -> 10: ten 8 ms steps.
        let d = seek_done(&mut f, 0, &[0x0F, 0x00, 10]);
        assert!((80 * MS..80 * MS + 100 * US).contains(&d), "{d}");
        assert_eq!(f.pcn[0], 10);
        // SEEK 10 -> 7: three steps.
        let d = seek_done(&mut f, MS * 1000, &[0x0F, 0x00, 7]);
        assert!((24 * MS..24 * MS + 100 * US).contains(&d), "{d}");
        // RECALIBRATE from 7: seven steps out to track 0.
        let d = seek_done(&mut f, MS * 2000, &[0x07, 0x00]);
        assert!((56 * MS..56 * MS + 100 * US).contains(&d), "{d}");
        assert_eq!(f.pcn[0], 0);
        // Already there: no steps.
        let d = seek_done(&mut f, MS * 3000, &[0x0F, 0x00, 0]);
        assert!(d <= SEEK_DELAY + 100 * US);
    }

    #[test]
    fn head_settles_before_ids_are_read() {
        let mut f = Fdc::new();
        f.drives[0] = Some(disk360());
        spun(&mut f);
        specify_bios(&mut f, 0);
        // Seek to cylinder 1 so the last step ends at a known angle, then
        // read at once: sector 1's ID passes during the 15 ms settle.
        let t0 = REV_TIME * 5;
        let d = seek_done(&mut f, t0, &[0x0F, 0x00, 1]);
        let t = t0 + d;
        let step_end = t0 + 8 * MS;
        for b in [0x46, 0x00, 0x01, 0x00, 0x01, 0x02, 0x09, 0x2A, 0xFF] {
            f.fifo_write(b, t);
        }
        let id1 = f.byte_ready_at - (ID_TO_DATA + 1) * BYTE_TIME;
        assert!(id1 >= step_end + SETTLE_TIME, "ID found during settle");
        assert!(id1 >= t + 4 * MS, "head load (HLT) first");
    }

    #[test]
    fn head_stays_loaded_for_hut() {
        let mut f = Fdc::new();
        f.drives[0] = Some(disk360());
        spun(&mut f);
        specify_bios(&mut f, 0);
        f.start_search(0);
        assert_eq!(f.search_from, 4 * MS, "unloaded: HLT");
        f.unload_after(10 * MS);
        f.now = 400 * MS;
        f.start_search(0);
        assert_eq!(f.search_from, 400 * MS, "within HUT: loaded");
        f.unload_after(400 * MS);
        f.now = 900 * MS;
        f.start_search(0);
        assert_eq!(f.search_from, 904 * MS, "HUT (480 ms) expired: HLT again");
    }

    #[test]
    fn command_waits_for_the_motor() {
        let mut f = Fdc::new();
        f.drives[0] = Some(disk360());
        start_read(&mut f, 0, 1);
        assert_eq!(f.st, St::MotorWait);
        assert_eq!(f.msr() & 0x90, 0x10, "busy, no RQM");
        // Motor on: the read starts. Spin-up (500 ms) outlasts two index
        // pulses (200, 400 ms), so it ends with Missing Address Mark.
        f.ctrl_write(0x02, 50 * MS);
        assert_eq!(f.st, St::IdWait);
        assert_eq!(f.id_at, Some(400 * MS));
    }

    #[test]
    fn read_during_spin_up_fails_at_the_second_index() {
        let mut f = Fdc::new();
        f.drives[0] = Some(disk360());
        f.ctrl_write(0x02, 0); // motor on: full speed at 500 ms
        start_read(&mut f, 10 * MS, 1);
        // Head load 4 ms, then index pulses at 200 and 400 ms: nothing is
        // readable by then.
        assert_eq!(f.st, St::IdWait);
        f.run_until(400 * MS);
        assert_eq!(f.st, St::Result);
        assert_eq!(f.res[0] & 0xC0, 0x40, "abnormal termination");
        assert_eq!(f.res[1], 0x01, "Missing Address Mark");
        // The retry, once the disk is up to speed, reads the sector.
        f.res_i = f.res_n;
        f.st = St::Idle;
        start_read(&mut f, 520 * MS, 1);
        assert_eq!(f.st, St::RdXfer);
    }

    #[test]
    fn selecting_the_other_drive_stops_the_motor() {
        let mut f = Fdc::new();
        f.ctrl_write(0x02, 0);
        assert_eq!(f.speed_at[0], Some(SPIN_UP));
        f.ctrl_write(0x03, 600 * MS); // drive B, motor on
        assert_eq!(f.speed_at, [None, Some(600 * MS + SPIN_UP)]);
        f.ctrl_write(0x02, 700 * MS); // back to A: spins up again
        assert_eq!(f.speed_at[0], Some(700 * MS + SPIN_UP));
    }

    #[test]
    fn late_read_overruns() {
        let mut f = Fdc::new();
        f.drives[0] = Some(disk360());
        spun(&mut f);
        start_read(&mut f, 0, 1);
        let t0 = f.byte_ready_at;
        // Bytes 0 and 1 taken on time (one a little late: still in its
        // window), then byte 2 is missed.
        f.run_until(t0);
        f.fifo_read(t0);
        let t1 = t0 + BYTE_TIME + BYTE_TIME / 2;
        f.run_until(t1);
        assert_eq!(f.st, St::RdXfer);
        f.fifo_read(t1);
        // Byte 2 was due at t0 + 2 bytes; byte 3 comes at t0 + 3 bytes.
        f.run_until(t0 + 3 * BYTE_TIME);
        assert_eq!(f.st, St::Result);
        assert_eq!(f.res[0] & 0xC0, 0x40);
        assert_eq!(f.res[1], 0x10, "Overrun");
        assert!(f.int);
    }

    #[test]
    fn late_write_overruns() {
        let mut f = Fdc::new();
        f.drives[0] = Some(disk360());
        spun(&mut f);
        for b in [0x03, 0xDF, 0x03] {
            f.fifo_write(b, 0);
        }
        // WRITE DATA C=0 H=0 R=1, non-DMA: no byte ever supplied.
        for b in [0x45, 0x00, 0x00, 0x00, 0x01, 0x02, 0x09, 0x2A, 0xFF] {
            f.fifo_write(b, 0);
        }
        let due = f.byte_ready_at;
        f.run_until(due + BYTE_TIME - 1);
        assert_eq!(f.st, St::WrXfer);
        f.run_until(due + BYTE_TIME);
        assert_eq!(f.res[1], 0x10, "Overrun (underrun on write)");
    }

    /// An IMD track: (sector numbers, size code) with every sector filled
    /// with its number (compressed records).
    fn imd_track(out: &mut Vec<u8>, cyl: u8, head: u8, ids: &[u8], size: u8) {
        out.extend([5, cyl, head, ids.len() as u8, size]);
        out.extend(ids);
        for &id in ids {
            out.extend([2, id]);
        }
    }

    /// Flight Simulator's layout: eight 512-byte sectors on track 0, then
    /// five 1024-byte ones numbered 101-105, interleaved.
    fn disk_1024(heads: u8) -> Disk {
        let mut d = b"IMD test\x1a".to_vec();
        for c in 0..40 {
            for h in 0..heads {
                if (c, h) == (0, 0) {
                    imd_track(&mut d, 0, 0, &[1, 2, 3, 4, 5, 6, 7, 8], 2);
                } else {
                    imd_track(&mut d, c, h, &[101, 103, 105, 102, 104], 3);
                }
            }
        }
        Disk::from_imd(&d).unwrap()
    }

    /// Issue `cmd` (after a non-DMA SPECIFY) with the head on `pcn`.
    fn command(f: &mut Fdc, t: u64, pcn: u8, cmd: &[u8]) {
        f.pcn[0] = pcn;
        f.st = St::Idle;
        for &b in [0x03, 0xDF, 0x03].iter().chain(cmd) {
            f.fifo_write(b, t);
        }
    }

    /// Read `n` bytes as they come; the time of the last one.
    fn take(f: &mut Fdc, n: usize) -> (Vec<u8>, u64) {
        let mut t = 0;
        let v = (0..n)
            .map(|_| {
                t = f.byte_ready_at;
                f.run_until(t);
                assert_eq!(f.st, St::RdXfer);
                f.fifo_read(t)
            })
            .collect();
        (v, t)
    }

    #[test]
    fn ordinary_imd_stays_flat() {
        let mut d = b"IMD test\x1a".to_vec();
        for c in 0..40 {
            for h in 0..2 {
                imd_track(&mut d, c, h, &[1, 2, 3, 4, 5, 6, 7, 8, 9], 2);
            }
        }
        let d = Disk::from_imd(&d).unwrap();
        assert!(d.tracks.is_none());
        assert_eq!((d.cyls, d.heads, d.spt, d.data.len()), (40, 2, 9, 368_640));
    }

    #[test]
    fn reads_1024_byte_sectors_in_disk_order() {
        let mut f = Fdc::new();
        f.drives[0] = Some(disk_1024(1));
        spun(&mut f);
        // READ DATA C=3 H=0 R=102 N=3: the fourth sector on the track.
        command(&mut f, 0, 3, &[0x46, 0, 3, 0, 102, 3, 105, 0x2A, 0xFF]);
        let pitch = SECTOR_PITCH + 512;
        assert_eq!(
            f.byte_ready_at,
            (INDEX_GAP + 3 * pitch + ID_TO_DATA + 1) * BYTE_TIME
        );
        let (v, _) = take(&mut f, 1024);
        assert!(v.iter().all(|&b| b == 102));
        // No TC: goes on with 103, which has just gone by.
        assert_eq!((f.st, f.cur_r), (St::RdXfer, 103));
        let (v, _) = take(&mut f, 1024);
        assert!(v.iter().all(|&b| b == 103));
        // Track 0 keeps its 512-byte sectors.
        command(&mut f, 0, 0, &[0x46, 0, 0, 0, 8, 2, 8, 0x2A, 0xFF]);
        let (v, _) = take(&mut f, 512);
        assert!(v.iter().all(|&b| b == 8));
        assert_eq!(f.st, St::Result, "EOT");
        assert_eq!(f.res[..3], [0x40, 0x80, 0]);
    }

    #[test]
    fn the_whole_id_field_must_match() {
        let mut f = Fdc::new();
        f.drives[0] = Some(disk_1024(1));
        spun(&mut f);
        // Size 512, a number that is not there, another cylinder's ID.
        for (c, r, n, st2) in [(3, 101, 2, 0), (3, 1, 3, 0), (4, 101, 3, 0x10)] {
            command(&mut f, 0, 3, &[0x46, 0, c, 0, r, n, 105, 0x2A, 0xFF]);
            assert_eq!(f.st, St::IdWait);
            f.run_until(2 * REV_TIME);
            assert_eq!(f.res, [0x40, 0x04, st2, c, 0, r, n]);
        }
    }

    #[test]
    fn read_id_reports_the_recorded_id() {
        let mut f = Fdc::new();
        f.drives[0] = Some(disk_1024(1));
        spun(&mut f);
        // Past the first sector's ID field.
        command(&mut f, (INDEX_GAP + 1) * BYTE_TIME, 7, &[0x4A, 0]);
        f.run_until(REV_TIME);
        assert_eq!(f.res, [0, 0, 0, 7, 0, 103, 3]);
        // A track that was never formatted.
        command(&mut f, 0, 41, &[0x4A, 0]);
        f.run_until(2 * REV_TIME);
        assert_eq!(f.res[..2], [0x40, 0x01]);
    }

    #[test]
    fn id_maps_and_size_maps_are_kept() {
        // Sector 0 says cylinder 232, head 127; sizes come from a table.
        let mut d = b"IMD test\x1a".to_vec();
        d.extend([5, 0, 0xC0, 2, 0xFF, 1, 0, 0, 232, 0, 127]);
        d.extend([0x00, 0x02, 0x80, 0x00]); // 512, 128
        d.extend([2, 0x11, 2, 0x22]);
        let d = Disk::from_imd(&d).unwrap();
        let t = d.track(0, 0).unwrap();
        let ids: Vec<_> = t.iter().map(|s| (s.c, s.h, s.r, s.n)).collect();
        assert_eq!(ids, [(0, 0, 1, 2), (232, 127, 0, 0)]);
        assert_eq!((t[0].data.len(), t[1].data.len()), (512, 128));
    }

    #[test]
    fn multi_track_read_goes_on_to_side_1() {
        let mut f = Fdc::new();
        f.drives[0] = Some(disk_1024(2));
        spun(&mut f);
        command(&mut f, 0, 2, &[0xC6, 0, 2, 0, 1, 3, 1, 0x2A, 0xFF]);
        assert_eq!(f.st, St::IdWait, "no sector 1");
        f.drives[0].as_mut().unwrap().tracks.as_mut().unwrap()[4][0].r = 1;
        f.drives[0].as_mut().unwrap().tracks.as_mut().unwrap()[5][0] = Sector {
            c: 2,
            h: 1,
            r: 1,
            n: 3,
            data: vec![0x77; 1024],
        };
        f.id_at = None;
        command(&mut f, 0, 2, &[0xC6, 0, 2, 0, 1, 3, 1, 0x2A, 0xFF]);
        take(&mut f, 1024);
        let (v, _) = take(&mut f, 1024);
        assert!(v.iter().all(|&b| b == 0x77));
    }

    #[test]
    fn writes_and_formats_1024_byte_sectors() {
        let mut f = Fdc::new();
        f.drives[0] = Some(disk_1024(1));
        spun(&mut f);
        let give = |f: &mut Fdc, v: &[u8]| {
            for &b in v {
                let t = f.byte_ready_at;
                f.run_until(t);
                f.fifo_write(b, t);
            }
        };
        command(&mut f, 0, 5, &[0x45, 0, 5, 0, 104, 3, 104, 0x2A, 0xFF]);
        assert_eq!(f.st, St::WrXfer);
        give(&mut f, &[0x5A; 1024]);
        let d = f.drives[0].as_ref().unwrap();
        assert!(d.dirty);
        for s in d.track(5, 0).unwrap() {
            let want = if s.r == 104 { 0x5A } else { s.r };
            assert!(s.data.iter().all(|&b| b == want), "sector {}", s.r);
        }
        // FORMAT TRACK: two 256-byte sectors take the five's place.
        command(&mut f, 0, 5, &[0x4D, 0, 1, 2, 0x20, 0xE5]);
        give(&mut f, &[5, 0, 9, 1, 5, 0, 10, 1]);
        let t = f.drives[0].as_ref().unwrap().track(5, 0).unwrap();
        let got: Vec<_> = t
            .iter()
            .map(|s| (s.r, s.n, s.data.len(), s.data[0]))
            .collect();
        assert_eq!(got, [(9, 1, 256, 0xE5), (10, 1, 256, 0xE5)]);
    }

    #[test]
    fn imd_rejects_garbage() {
        assert!(Disk::from_imd(b"not an imd").is_none());
    }
}

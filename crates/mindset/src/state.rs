//! Save states: everything that changes while the machine runs, with its
//! disks. Running on from a loaded state gives exactly what the saved machine
//! went on to do (`tests/golden.rs`).
//!
//! The ROMs are not in it, only their checksums: a state loads into a machine
//! with the same ROMs, memory, modules and hard disk type. Settings of the
//! host (volume, composite, mouse port, the RS-232 cable) stay as they are.

use state::{hash, Io, State};

use crate::Machine;

/// Changes when a state means something else though its fields are the same.
const VERSION: u32 = 2;

/// What must be the same in both machines, with the words for it.
const HARDWARE: [&str; 11] = [
    "system ROM",
    "amount of memory",
    "amount of video memory",
    "Stereo Sound Module setting",
    "RS-232 module setting",
    "printer setting",
    "cartridge 1",
    "cartridge 2",
    "hard disk C:",
    "hard disk D:",
    "CompactFlash module",
];

fn hardware(m: &Machine) -> [u64; 11] {
    let b = &m.board;
    let roms = [&b.bios[..], &b.sys.rom, &b.snd.rom, &b.kbd.rom];
    let roms: Vec<u8> = roms.iter().flat_map(|r| hash(r).to_le_bytes()).collect();
    let cart = |i: usize| {
        let c = &b.carts[i];
        let rom = |r: &[u8]| if c.rom_loaded { hash(r) | 1 } else { 0 };
        let upper = c.upper.as_deref().map_or(0, rom);
        rom(&c.data).wrapping_mul(3) ^ upper ^ (c.nvram_en as u64) << 63
    };
    let disk = |i: usize| {
        let d = b.sasi.disks[i].as_ref();
        d.map_or(0, |d| (d.data.len() as u64) << 8 | 8 | d.drive_type() as u64)
    };
    [
        hash(&roms),
        b.ram_top as u64,
        b.vram_128k as u64,
        b.stereo_en as u64,
        b.rs232.enabled as u64,
        b.printer.enabled as u64,
        cart(0),
        cart(1),
        disk(0),
        disk(1),
        b.ide.disk.as_ref().map_or(0, |d| {
            let (c, h, s) = b.ide.chs;
            let chs = (c as u64) << 16 | (h as u64) << 8 | s as u64;
            hash(&(d.data.len() as u64).to_le_bytes()) ^ chs << 8 | 8 | b.ide.slot as u64
        }),
    ]
}

impl Machine {
    /// The machine as it is now. This only reads it.
    pub fn save_state(&mut self) -> Vec<u8> {
        let mut io = Io::save();
        VERSION.clone().state(&mut io);
        hardware(self).state(&mut io);
        self.state(&mut io);
        io.finish().expect("writing to memory")
    }

    /// Go on from a saved state. On an error the machine stays as it was.
    pub fn load_state(&mut self, data: Vec<u8>) -> Result<(), String> {
        let mut io = Io::load(data);
        let mut version = 0u32;
        version.state(&mut io);
        if version != VERSION {
            return Err("the state was saved by another version of the emulator".into());
        }
        let mut theirs = [0u64; 11];
        theirs.state(&mut io);
        if io.failed() {
            return Err("the state is cut short".into());
        }
        let ours = hardware(self);
        if let Some(i) = (0..10).find(|&i| ours[i] != theirs[i]) {
            return Err(format!(
                "the state is from a machine with another {}",
                HARDWARE[i]
            ));
        }
        let was = self.board.now;
        let before = self.save_state();
        self.state(&mut io);
        if let Err(e) = io.finish() {
            let mut io = Io::load(before);
            VERSION.clone().state(&mut io);
            theirs.state(&mut io);
            self.state(&mut io);
            return Err(e);
        }
        if let Some(r) = &mut self.recorder {
            r.jump(was, self.board.now);
        }
        if self.watch.is_some() {
            self.watch = Some(Box::default());
        }
        Ok(())
    }
}

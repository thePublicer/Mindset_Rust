//! Top-level machine: the 80186 plus the board, run on a shared timebase.

use crate::watch::Watch;
use i186::I186;

use crate::board::Board;
use crate::notes::Recorder;
use crate::roms::RomSet;
use crate::timing::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Model {
    /// Pick from the BIOS size (32 KB -> M1001, 64 KB -> Mindset II).
    Auto,
    /// 256 KB RAM / 32 KB VRAM.
    M1001,
    /// 512 KB RAM / 128 KB VRAM.
    Mindset2,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub model: Model,
    pub stereo: bool,
    /// System RAM in KB (256, 384 or 512), overriding the model's. The
    /// original Mindset takes 384 KB at most: 256 KB with the disk unit's
    /// 192 KB, plus a RAM card in the rear expansion slots.
    pub ram_kb: Option<u32>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            model: Model::Auto,
            stereo: false,
            ram_kb: None,
        }
    }
}

pub struct Machine {
    pub cpu: I186,
    pub board: Board,
    int_state: [bool; 4],
    drq_state: [bool; 2],
    /// Optional per-instruction trace callback threshold (instructions).
    pub trace: bool,
    /// Writes down the notes that play, if there is one.
    pub recorder: Option<Box<Recorder>>,
    /// Remembers where the processor was, if there is one.
    pub watch: Option<Box<Watch>>,
}

impl Machine {
    pub fn new(roms: &RomSet, cfg: &Config) -> Self {
        let mut board = Board::new();
        board.bios_64k = roms.is_mindset2();
        let big = match cfg.model {
            Model::Auto => board.bios_64k,
            Model::M1001 => false,
            Model::Mindset2 => true,
        };
        let ram_kb = cfg.ram_kb.unwrap_or(if big { 512 } else { 256 });
        board.ram_top = ram_kb.clamp(64, 512) * 1024;
        board.vram_128k = big;
        board.stereo_en = cfg.stereo;
        board.bios[..roms.bios.len()].copy_from_slice(&roms.bios);
        board.sys.load_rom(&roms.sys_mcu);
        board.snd.load_rom(&roms.snd_mcu);
        board.stereo.load_rom(&roms.snd_mcu);
        board.kbd.load_rom(&roms.kbd_mcu);
        let mut m = Machine {
            cpu: I186::new(),
            board,
            int_state: [false; 4],
            drq_state: [false; 2],
            trace: false,
            recorder: None,
            watch: None,
        };
        m.reset();
        m
    }

    /// Hardware reset (RAM and battery-backed state are kept).
    pub fn reset(&mut self) {
        if self.watch.is_some() {
            self.watch = Some(Box::default());
        }
        self.cpu.reset();
        self.board.reset();
        self.int_state = [false; 4];
        self.drq_state = [false; 2];
        for n in 0..4 {
            self.cpu.pcb.set_int(n, false);
        }
    }

    /// Current emulated time in TU.
    pub fn now(&self) -> u64 {
        self.board.now
    }

    /// Begin to write down the notes that play.
    pub fn record(&mut self) {
        self.recorder = Some(Box::new(Recorder::new(self.board.now)));
    }

    /// Execute one CPU step and bring the board up to date.
    #[inline]
    pub fn step(&mut self) -> u32 {
        if self.trace {
            eprintln!("{:05X} {}", self.cpu.cpu.pc(), self.cpu.cpu.state());
        }
        if let Some(w) = &mut self.watch {
            w.see(&self.cpu.cpu, &self.board);
        }
        let c = self.cpu.step(&mut self.board);
        self.board.now += c as u64 * TU_CPU;
        let now = self.board.now;
        self.board.sync(now);
        if let Some(r) = &mut self.recorder {
            let b = &self.board;
            r.watch(now, &b.snd, b.stereo_en.then_some(&b.stereo));
        }
        if std::mem::take(&mut self.board.iotrap.nmi) {
            self.cpu.cpu.nmi = true;
        }
        let ints = self.board.int_lines();
        for (n, &lvl) in ints.iter().enumerate() {
            if lvl != self.int_state[n] {
                self.int_state[n] = lvl;
                self.cpu.pcb.set_int(n, lvl);
            }
        }
        let drqs = self.board.drq_lines();
        for (n, &lvl) in drqs.iter().enumerate() {
            if lvl != self.drq_state[n] {
                self.drq_state[n] = lvl;
                self.cpu.pcb.set_drq(n, lvl);
            }
        }
        c
    }

    /// Run until `tu` time units have elapsed.
    pub fn run_for(&mut self, tu: u64) {
        let end = self.board.now + tu;
        while self.board.now < end {
            self.step();
        }
    }

    /// Run until the VDP completes the current frame.
    pub fn run_frame(&mut self) {
        self.board.new_frame = false;
        let limit = self.board.now + 2 * TU_FRAME;
        while !self.board.new_frame && self.board.now < limit {
            self.step();
        }
    }

    /// The 752x480 0x00RRGGBB framebuffer of the last completed lines.
    pub fn frame(&self) -> &[u32] {
        &self.board.vdp.frame
    }
}

state::state!(Machine {
    cpu, board, int_state, drq_state,
} skip {
    trace, recorder, watch,
});

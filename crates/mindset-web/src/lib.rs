//! The emulator as plain C functions, for `web/index.html`.
//!
//! JavaScript calls them directly, without generated glue code. Files go in
//! through [`buffer`]: the page asks for room, copies the bytes there and then
//! calls the function that takes them. Pictures, sound and saved files come
//! out as an address in the module's memory and a length ([`out_len`]).
//! Everything runs on the page's one thread.

use mindset::fdc::Disk;
use mindset::ide::default_chs;
use mindset::keyboard::{Key, Typer};
use mindset::sasi::HardDisk;
use mindset::vdp::{H_VIS, V_VIS};
use mindset::watch::Step;
use mindset::{card, Config, Machine, RomSet, Rtc};

pub struct Web {
    m: Machine,
    typer: Typer,
    /// The picture, 4 bytes (red, green, blue, 255) for each dot.
    rgba: Vec<u8>,
    sound: Vec<[i16; 2]>,
    /// Bytes the page hands over.
    input: Vec<u8>,
    /// Bytes the page picks up.
    output: Vec<u8>,
    /// What the processor did during the last [`watch_steps`].
    steps: Vec<Step>,
}

impl Web {
    pub fn new() -> Self {
        Web {
            m: blank(),
            typer: Typer::default(),
            rgba: vec![255; H_VIS * V_VIS * 4],
            sound: Vec::new(),
            input: Vec::new(),
            output: Vec::new(),
            steps: Vec::new(),
        }
    }

    /// For tests: hand over a file as the page does.
    pub fn give(&mut self, data: &[u8]) {
        self.input = data.to_vec();
    }

    pub fn instructions(&self) -> u64 {
        self.m.cpu.cpu.instructions
    }

    pub fn samples(&self) -> &[[i16; 2]] {
        &self.sound
    }

    pub fn output(&self) -> &[u8] {
        &self.output
    }
}

impl Default for Web {
    fn default() -> Self {
        Self::new()
    }
}

/// A machine without ROMs, until the page has them.
fn blank() -> Machine {
    let roms = RomSet {
        bios: vec![0xFF; 0x8000],
        sys_mcu: vec![0; 0x800],
        snd_mcu: vec![0; 0x800],
        kbd_mcu: vec![0; 0x800],
    };
    Machine::new(&roms, &Config::default())
}

/// The one [`Web`] of a page. It lives until the page closes.
#[no_mangle]
pub extern "C" fn create() -> *mut Web {
    Box::into_raw(Box::default())
}

/// Room for `n` bytes, which the next call that takes a file uses.
#[no_mangle]
pub extern "C" fn buffer(w: &mut Web, n: usize) -> *mut u8 {
    w.input = vec![0; n];
    w.input.as_mut_ptr()
}

/// Switch on, with the `boot.rom` in the buffer. Disks and cartridges stay
/// in; memory is empty. False if the buffer is no `boot.rom`.
#[no_mangle]
pub extern "C" fn power_on(w: &mut Web, rate: u32, stereo: bool, ram_kb: u32) -> bool {
    let Some(roms) = RomSet::from_boot_bytes(&std::mem::take(&mut w.input)) else {
        return false;
    };
    let cfg = Config {
        stereo,
        ram_kb: (ram_kb > 0).then_some(ram_kb),
        ..Config::default()
    };
    let mut new = Machine::new(&roms, &cfg);
    new.watch = w.m.watch.is_some().then(Box::default);
    let old = &mut w.m.board;
    new.board.fdc.drives = std::mem::take(&mut old.fdc.drives);
    std::mem::swap(&mut new.board.carts, &mut old.carts);
    std::mem::swap(&mut new.board.ide, &mut old.ide);
    new.board.ide.reset(0);
    new.board.keys.mouse_on_a = old.keys.mouse_on_a;
    new.board.audio.set_rate(rate);
    w.m = new;
    w.typer = Typer::default();
    w.sound.clear();
    true
}

#[no_mangle]
pub extern "C" fn reset(w: &mut Web) {
    w.m.reset();
}

/// The clock at power-on. `dow` 1 is Sunday, `year` has two digits.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn set_clock(w: &mut Web, y: u8, mo: u8, d: u8, dow: u8, h: u8, mi: u8, s: u8) {
    w.m.board.rtc = Some(Rtc {
        sec: s,
        min: mi,
        hour: h,
        dow,
        day: d,
        month: mo,
        year: y,
    });
}

/// Use the 32 saved bytes in the buffer as the settings memory.
#[no_mangle]
pub extern "C" fn set_nvram(w: &mut Web) {
    w.m.board.sys_nvram = std::mem::take(&mut w.input).try_into().ok();
}

/// The settings memory, to save it.
#[no_mangle]
pub extern "C" fn get_nvram(w: &mut Web) -> *const u8 {
    w.output = w.m.board.sys_nvram_snapshot().to_vec();
    w.output.as_ptr()
}

#[no_mangle]
pub extern "C" fn out_len(w: &Web) -> usize {
    w.output.len()
}

/// Put the disk image in the buffer (IMD or plain) into drive 0 or 1.
#[no_mangle]
pub extern "C" fn insert_disk(w: &mut Web, drive: usize) {
    let d = std::mem::take(&mut w.input);
    let disk = Disk::from_imd(&d).unwrap_or_else(|| Disk::from_raw(d));
    w.m.board.fdc.drives[drive] = Some(disk);
}

#[no_mangle]
pub extern "C" fn eject_disk(w: &mut Web, drive: usize) {
    w.m.board.fdc.drives[drive] = None;
}

/// Has the Mindset written to this disk since it was put in or saved?
#[no_mangle]
pub extern "C" fn disk_changed(w: &Web, drive: usize) -> bool {
    w.m.board.fdc.drives[drive]
        .as_ref()
        .is_some_and(|d| d.dirty)
}

/// The disk as a plain image. Empty for one that only an IMD file can hold
/// (odd sector sizes, copy protection).
#[no_mangle]
pub extern "C" fn read_disk(w: &mut Web, drive: usize) -> *const u8 {
    w.output = match &mut w.m.board.fdc.drives[drive] {
        Some(d) if d.tracks.is_none() => {
            d.dirty = false;
            d.data.clone()
        }
        _ => Vec::new(),
    };
    w.output.as_ptr()
}

/// Put the cartridge in the buffer into slot 0 or 1. False if it is too big.
#[no_mangle]
pub extern "C" fn insert_cartridge(w: &mut Web, slot: usize) -> bool {
    let rom = std::mem::take(&mut w.input);
    w.m.board.carts[slot].load_rom(&rom).is_ok()
}

#[no_mangle]
pub extern "C" fn eject_cartridge(w: &mut Web, slot: usize) {
    let c = &mut w.m.board.carts[slot];
    c.data.fill(0);
    c.upper = None;
    c.rom_loaded = false;
}

fn put_card(w: &mut Web, data: Vec<u8>) {
    let ide = &mut w.m.board.ide;
    ide.chs = default_chs((data.len() / 512) as u32);
    ide.disk = Some(HardDisk::new(data, false));
    ide.reset(0);
}

/// Put the raw image in the buffer into the CompactFlash module. The Mindset
/// finds it at the next power-on. False if it has no whole sectors.
#[no_mangle]
pub extern "C" fn insert_card(w: &mut Web) -> bool {
    let d = std::mem::take(&mut w.input);
    let good = !d.is_empty() && d.len().is_multiple_of(512);
    if good {
        put_card(w, d);
    }
    good
}

/// Put in a blank, formatted card. False if there is none of this size.
#[no_mangle]
pub extern "C" fn new_card(w: &mut Web, mb: u32) -> bool {
    let good = card::SIZES.contains(&mb);
    if good {
        put_card(w, card::blank(mb));
    }
    good
}

#[no_mangle]
pub extern "C" fn eject_card(w: &mut Web) {
    w.m.board.ide.disk = None;
}

/// Has the Mindset written to the card since it was put in or saved?
#[no_mangle]
pub extern "C" fn card_changed(w: &Web) -> bool {
    w.m.board.ide.disk.as_ref().is_some_and(|d| d.dirty)
}

#[no_mangle]
pub extern "C" fn card_len(w: &Web) -> usize {
    w.m.board.ide.disk.as_ref().map_or(0, |d| d.data.len())
}

/// The card itself, [`card_len`] bytes, to save it: it can be too big for
/// another copy.
#[no_mangle]
pub extern "C" fn read_card(w: &mut Web) -> *const u8 {
    match &mut w.m.board.ide.disk {
        Some(d) => {
            d.dirty = false;
            d.data.as_ptr()
        }
        None => std::ptr::null(),
    }
}

/// A key by its place in the keyboard's matrix, see `keyboard::keys`.
#[no_mangle]
pub extern "C" fn key(w: &mut Web, row: u8, col: u8, down: bool) {
    if row < 11 && col < 9 {
        w.m.board.keys.set(Key { row, col }, down);
    }
}

#[no_mangle]
pub extern "C" fn release_keys(w: &mut Web) {
    w.m.board.keys.release_all();
}

/// Type a character, as if somebody pressed its key.
#[no_mangle]
pub extern "C" fn type_char(w: &mut Web, c: u32) {
    if let Some(c) = char::from_u32(c) {
        w.typer.push(c.encode_utf8(&mut [0; 4]));
    }
}

/// Bits: up, down, left, right, button 1, button 2.
#[no_mangle]
pub extern "C" fn joystick(w: &mut Web, bits: u8) {
    w.m.board.keys.joystick = bits;
}

#[no_mangle]
pub extern "C" fn mouse(w: &mut Web, dx: i32, dy: i32, left: bool, right: bool) {
    w.m.board.mouse_motion(dx, dy);
    let k = &mut w.m.board.keys;
    k.mouse_left = left;
    k.mouse_right = right;
}

/// Where the mouse is plugged in; the joystick gets the other port.
#[no_mangle]
pub extern "C" fn mouse_on_a(w: &mut Web, on: bool) {
    w.m.board.keys.mouse_on_a = on;
}

/// Lights at the front: bit 0 yellow, 1 green, 2 red.
#[no_mangle]
pub extern "C" fn lights(w: &Web) -> u8 {
    let (y, g, r) = w.m.board.leds();
    y as u8 | (g as u8) << 1 | (r as u8) << 2
}

/// Run one picture (1/60 second) and make its sound.
#[no_mangle]
pub extern "C" fn run_frame(w: &mut Web) {
    w.typer.frame(&mut w.m.board.keys);
    w.m.run_frame();
    w.sound = w.m.board.audio.take_samples();
}

/// The current picture, `width` x `height` dots of 4 bytes.
#[no_mangle]
pub extern "C" fn picture(w: &mut Web) -> *const u8 {
    for (o, p) in w.rgba.as_chunks_mut::<4>().0.iter_mut().zip(w.m.frame()) {
        let [_, r, g, b] = p.to_be_bytes();
        *o = [r, g, b, 255];
    }
    w.rgba.as_ptr()
}

#[no_mangle]
pub extern "C" fn width() -> usize {
    H_VIS
}

#[no_mangle]
pub extern "C" fn height() -> usize {
    V_VIS
}

/// The last picture's sound: left and right in turn, 16 bits each.
#[no_mangle]
pub extern "C" fn sound(w: &Web) -> *const [i16; 2] {
    w.sound.as_ptr()
}

#[no_mangle]
pub extern "C" fn sound_len(w: &Web) -> usize {
    w.sound.len()
}

/// Begin to write down the notes that play, or stop and forget them.
#[no_mangle]
pub extern "C" fn record(w: &mut Web, on: bool) {
    if on {
        w.m.record();
    } else {
        w.m.recorder = None;
    }
}

/// How many notes the recording has.
#[no_mangle]
pub extern "C" fn record_len(w: &Web) -> usize {
    w.m.recorder.as_ref().map_or(0, |r| r.len())
}

/// The recording as a MIDI file. It goes on after this.
#[no_mangle]
pub extern "C" fn read_midi(w: &mut Web) -> *const u8 {
    let now = w.m.now();
    w.output = w.m.recorder.as_ref().map_or(Vec::new(), |r| r.midi(now));
    w.output.as_ptr()
}

/// Remember where the processor goes, for [`watch_way`], or stop and forget it.
#[no_mangle]
pub extern "C" fn watch(w: &mut Web, on: bool) {
    w.m.watch = on.then(Box::default);
    w.steps.clear();
}

fn put_steps(w: &mut Web, steps: &[Step]) -> *const u8 {
    w.output.clear();
    for s in steps {
        s.write(&mut w.output);
    }
    w.output.as_ptr()
}

/// Run some pictures and write down every step, 38 bytes each: AX CX DX BX SP
/// BP SI DI ES CS SS DS IP flags, 8 bytes of code, 1 if halted, 0.
#[no_mangle]
pub extern "C" fn watch_steps(w: &mut Web, frames: u32) -> *const u8 {
    if let Some(x) = &mut w.m.watch {
        x.steps = Some(Vec::new());
    }
    for _ in 0..frames {
        run_frame(w);
    }
    let steps = w.m.watch.as_mut().and_then(|x| x.steps.take());
    w.steps = steps.unwrap_or_default();
    let steps = std::mem::take(&mut w.steps);
    put_steps(w, &steps);
    w.steps = steps;
    w.output.as_ptr()
}

/// The last `n` places from `low` up to `high` where the processor was before
/// those of [`watch_steps`]. Only `INT` instructions have all registers.
#[no_mangle]
pub extern "C" fn watch_way(w: &mut Web, low: u32, high: u32, n: usize) -> *const u8 {
    let way = w.m.watch.as_ref().map_or(Vec::new(), |x| {
        x.way(&w.m.board, &w.steps, n, |at| at < low || at >= high)
    });
    put_steps(w, &way)
}

/// If the processor has left all code: the last step before, and the first
/// after it. Otherwise nothing.
#[no_mangle]
pub extern "C" fn watch_stray(w: &mut Web) -> *const u8 {
    let x = w.m.watch.as_ref();
    match x.and_then(|x| x.stray(&w.m.board)) {
        Some((from, to)) => put_steps(w, &[from, to]),
        None => put_steps(w, &[]),
    }
}

/// The main memory.
#[no_mangle]
pub extern "C" fn read_memory(w: &mut Web) -> *const u8 {
    let b = &w.m.board;
    w.output = b.ram[..b.ram_top as usize].to_vec();
    w.output.as_ptr()
}

/// Processor instructions since power-on, to compare with other builds.
#[no_mangle]
pub extern "C" fn instructions(w: &Web) -> f64 {
    w.instructions() as f64
}

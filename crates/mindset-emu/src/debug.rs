//! The debug window: the machine's memory and graphics while it runs. It is a
//! window of its own, so that a program can be used and watched at once.
//! [`Debug`] holds what is shown and reacts to keys; [`DebugWindow`] connects
//! it to the system.

use std::mem::ManuallyDrop;
use std::sync::Mutex;

use mindset::debug::{find, flags, linear, REGS, SREGS};
use mindset::gcp::Blit;
use mindset::vdp::Display;
use mindset::Machine;
use minifb::{Key as HK, KeyRepeat, MouseButton, MouseMode, Window, WindowOptions};

use crate::menu::glyph;
use crate::pointer;

pub const W: usize = 960;
pub const H: usize = 640;
const CHAR_W: usize = 12;
const LINE: usize = 18;
/// Left edge of the text, and the top of the first line.
const X0: usize = 12;
const Y0: usize = 6;

/// Memory page: 16 bytes a row.
const HEX_LINE: usize = 6;
const HEX_ROWS: usize = 24;
const HEX_BYTES: u32 = 16 * HEX_ROWS as u32;
/// Columns (characters) where the bytes and their letters start.
const HEX_COL: usize = 7;
const TEXT_COL: usize = HEX_COL + 16 * 3 + 1;
/// How long a changed byte stays marked, in frames.
const MARKED: u8 = 30;

/// Graphics page: the picture of the memory.
const PIC_Y: usize = 34;
const PIC_W: usize = 640;
const PIC_H: usize = 400;
const SIDE_X: usize = X0 + PIC_W + 12;
const ROWS: u32 = 200;
const LIST: usize = 4;

const BACK: u32 = 0x0018_1C2C;
const EDGE: u32 = 0x0070_80B0;
const TEXT: u32 = 0x00E0_E4F0;
const VALUE: u32 = 0x0090_D0FF;
const SELECTED: u32 = 0x0034_4C90;
const HINT: u32 = 0x0098_A0B8;
const WARN: u32 = 0x00FF_D070;
const CHANGED: u32 = 0x00FF_9050;
const OUTLINE: u32 = 0x00FF_40FF;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Memory,
    Graphics,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Enter,
    Escape,
    Delete,
    Tab,
    Char(char),
}

/// What the window loop has to do for a key.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Act {
    Pause,
    /// Run to the end of the frame, or one instruction, and stop there.
    Frame,
    Step,
    /// Save everything to files.
    Dump,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Ask {
    Goto,
    Change,
    Find,
}

/// A part of memory shown as pixels.
#[derive(Clone, Copy, PartialEq, Debug)]
struct View {
    start: u32,
    stride: u32,
    bits: u32,
}

pub struct Debug {
    page: Page,
    cursor: u32,
    /// Address of the first byte on the page.
    top: u32,
    /// The bytes shown last, and for how many more frames each is marked.
    old: (u32, Vec<u8>),
    marks: Vec<u8>,
    ask: Option<(Ask, String)>,
    message: String,
    wanted: Option<(Vec<u8>, bool)>,
    /// `None`: what the display shows.
    view: Option<View>,
    grey: bool,
    outlines: bool,
    /// Blits and frames at the last look, and the blits in the last frame.
    seen: (u64, u64),
    in_frame: u64,
    pointer: Option<(usize, usize)>,
    pub px: Vec<u32>,
}

/// What is drawn, copied from the machine so that it can go on meanwhile.
pub struct Look {
    regs: [u16; 8],
    sregs: [u16; 4],
    ip: u16,
    flags: u16,
    halted: bool,
    code: [u8; 12],
    area: &'static str,
    at_cursor: [u8; 2],
    mem: Vec<u8>,
    display: Option<Display>,
    palette: [u32; 16],
    keyed: [bool; 16],
    border: u8,
    control: u16,
    position: (u16, u16),
    line: u16,
    frames: u64,
    modes: [(&'static str, bool); 3],
    pixels: Vec<u8>,
    blits: u64,
    recent: Vec<Blit>,
}

impl Debug {
    pub fn new(page: Page) -> Self {
        Debug {
            page,
            cursor: 0x400,
            top: 0x400,
            old: (0, Vec::new()),
            marks: vec![0; HEX_BYTES as usize],
            ask: None,
            message: String::new(),
            wanted: None,
            view: None,
            grey: false,
            outlines: false,
            seen: (0, 0),
            in_frame: 0,
            pointer: None,
            px: vec![BACK; W * H],
        }
    }

    pub fn show(&mut self, page: Page) {
        self.page = page;
        self.ask = None;
        self.message.clear();
    }

    pub fn say(&mut self, s: impl Into<String>) {
        self.message = s.into();
    }

    fn go(&mut self, a: u32) {
        self.cursor = a & 0xFFFFF;
        self.top = self.cursor & !15;
        self.scroll();
    }

    /// Keep the cursor on the page and the page in memory.
    fn scroll(&mut self) {
        let row = self.cursor & !15;
        let low = (row + 16).saturating_sub(HEX_BYTES);
        self.top = self.top.clamp(low, row).min(0x10_0000 - HEX_BYTES);
    }

    fn display(m: &Machine) -> Option<Display> {
        m.board.vdp.display(m.board.vram_128k)
    }

    /// The part shown, as a start for a part of one's own.
    fn own_view(&self, m: &Machine) -> View {
        self.view.unwrap_or_else(|| match Self::display(m) {
            Some(d) => View {
                start: d.address(0, 0),
                stride: d.stride,
                bits: d.bits,
            },
            None => View {
                start: 0xB8000,
                stride: 160,
                bits: 4,
            },
        })
    }

    pub fn key(&mut self, k: Key, m: &mut Machine) -> Option<Act> {
        if let Some((what, mut s)) = self.ask.take() {
            match k {
                Key::Escape => return None,
                Key::Enter => {
                    if let Err(e) = self.answer(what, &s, m) {
                        self.say(e);
                        self.ask = Some((what, s));
                    }
                    return None;
                }
                Key::Delete => {
                    s.pop();
                }
                Key::Char(c) if s.len() < 48 => s.push(c),
                _ => {}
            }
            self.message.clear();
            self.ask = Some((what, s));
            return None;
        }
        self.message.clear();
        match k {
            Key::Tab => {
                self.page = match self.page {
                    Page::Memory => Page::Graphics,
                    Page::Graphics => Page::Memory,
                }
            }
            Key::Char(' ') => return Some(Act::Pause),
            Key::Char('n') => return Some(Act::Frame),
            Key::Char('s') => return Some(Act::Step),
            Key::Char('w') => return Some(Act::Dump),
            Key::Char('g') => self.ask = Some((Ask::Goto, String::new())),
            k if self.page == Page::Memory => self.memory_key(k, m),
            k => self.graphics_key(k, m),
        }
        None
    }

    fn memory_key(&mut self, k: Key, m: &Machine) {
        let c = &m.cpu.cpu;
        let move_by = |d: i32| self.cursor.saturating_add_signed(d).min(0xFFFFF);
        let same_column = |a: u32, old: u32| if a % 16 == old % 16 { a } else { old };
        match k {
            Key::Left => self.cursor = move_by(-1),
            Key::Right => self.cursor = move_by(1),
            Key::Up => self.cursor = same_column(move_by(-16), self.cursor),
            Key::Down => self.cursor = same_column(move_by(16), self.cursor),
            Key::PageUp | Key::PageDown => {
                let d = if k == Key::PageUp { -1 } else { 1 } * HEX_BYTES as i32;
                self.cursor = same_column(move_by(d), self.cursor);
                self.top = self.top.saturating_add_signed(d);
            }
            Key::Enter | Key::Char('e') => self.ask = Some((Ask::Change, String::new())),
            Key::Char('f') => self.ask = Some((Ask::Find, String::new())),
            Key::Char('r') => match self.wanted.take() {
                Some(w) => self.look_for(w, m),
                None => self.say("Nothing to find yet: press F first."),
            },
            Key::Char('1') => return self.go(c.pc()),
            Key::Char('2') => return self.go(linear(c.sregs[3], 0)),
            Key::Char('3') => return self.go(linear(c.sregs[0], 0)),
            Key::Char('4') => return self.go(linear(c.sregs[2], c.regs[4])),
            Key::Char('5') => {
                return self.go(Self::display(m).map_or(0xB8000, |d| d.address(0, 0)))
            }
            Key::Char('6') => return self.go(0x80000),
            Key::Char('7') => return self.go(0xC0000),
            Key::Char('8') => return self.go(if m.board.bios_64k { 0xF0000 } else { 0xF8000 }),
            _ => {}
        }
        self.scroll();
    }

    fn graphics_key(&mut self, k: Key, m: &Machine) {
        let mut v = self.own_view(m);
        let back = |a: u32, n: u32| (a + 0x10_0000 - n) & 0xFFFFF;
        match k {
            Key::Left => v.start = back(v.start, 1),
            Key::Right => v.start += 1,
            Key::Up => v.start = back(v.start, 8 * v.stride),
            Key::Down => v.start += 8 * v.stride,
            Key::PageUp => v.start = back(v.start, ROWS * v.stride),
            Key::PageDown => v.start += ROWS * v.stride,
            Key::Char('b') => v.bits = if v.bits == 4 { 1 } else { v.bits * 2 },
            Key::Char('z') => v.stride = (v.stride - 1).max(1),
            Key::Char('x') => v.stride = (v.stride + 1).min(320),
            Key::Char('d') => {
                self.view = None;
                return;
            }
            Key::Char('c') => {
                self.grey = !self.grey;
                return;
            }
            Key::Char('o') => {
                self.outlines = !self.outlines;
                return;
            }
            _ => return,
        }
        v.start &= 0xFFFFF;
        self.view = Some(v);
    }

    fn answer(&mut self, what: Ask, s: &str, m: &mut Machine) -> Result<(), String> {
        self.message.clear();
        match what {
            Ask::Goto => {
                let a = address(s, m).ok_or("An address like B8000, 1234:0010 or DS:SI.")?;
                match self.page {
                    Page::Memory => self.go(a),
                    Page::Graphics => {
                        let v = self.own_view(m);
                        self.view = Some(View { start: a, ..v });
                    }
                }
            }
            Ask::Change => {
                let b = bytes(s).ok_or("Bytes like 41 or 12 34 ab.")?;
                let n = b.len() as u32;
                if self.cursor + n > 0x10_0000 {
                    return Err("That goes past the end of memory.".into());
                }
                for (a, v) in (self.cursor..).zip(&b) {
                    if !m.board.poke(a, *v) {
                        return Err(format!("{a:05X} can't be changed ({}).", m.board.area(a)));
                    }
                }
                self.say(format!("Changed {n} at {:05X}.", self.cursor));
                self.cursor = (self.cursor + n).min(0xFFFFF);
                self.scroll();
            }
            Ask::Find => {
                let w = match s.strip_prefix('\'') {
                    Some(t) => (t.trim_end_matches('\'').as_bytes().to_vec(), true),
                    None => (bytes(s).unwrap_or_default(), false),
                };
                if w.0.is_empty() {
                    return Err("Bytes like 12 34, or ' and then a text.".into());
                }
                self.look_for(w, m);
            }
        }
        Ok(())
    }

    fn look_for(&mut self, w: (Vec<u8>, bool), m: &Machine) {
        match find(m, self.cursor, &w.0, w.1) {
            Some(a) => {
                self.go(a);
                self.say(format!("Found at {a:05X}. R finds the next one."));
            }
            None => self.say("Not found."),
        }
        self.wanted = Some(w);
    }

    /// The pointer, in pixels; `click` on a left press.
    pub fn point(&mut self, at: Option<(usize, usize)>, click: bool, m: &Machine) {
        self.pointer = at;
        let Some((x, y)) = at.filter(|_| click) else {
            return;
        };
        let col = x.saturating_sub(X0) / CHAR_W;
        let line = y.saturating_sub(Y0) / LINE;
        if line == 0 {
            match col {
                0..=7 => self.show(Page::Memory),
                8..=17 => self.show(Page::Graphics),
                _ => {}
            }
        } else if self.page == Page::Memory {
            let row = line.wrapping_sub(HEX_LINE);
            let i = match col {
                HEX_COL..TEXT_COL => (col - HEX_COL) / 3,
                TEXT_COL.. => col - TEXT_COL,
                _ => return,
            };
            if row < HEX_ROWS && i < 16 {
                self.ask = None;
                self.cursor = self.top + (16 * row + i) as u32;
            }
        } else if let Some((a, ..)) = self.under(x, y, Self::display(m).as_ref()) {
            self.show(Page::Memory);
            self.go(a);
        }
    }

    /// The picture's format: bits per pixel, bytes and rows, and how much
    /// larger a pixel is drawn.
    fn format(&self, d: Option<&Display>) -> Option<(u32, u32, u32, usize, usize)> {
        let (bits, stride, rows) = match (self.view, d) {
            (Some(v), _) => (v.bits, v.stride, ROWS),
            (None, Some(d)) => (d.bits, d.stride, d.rows),
            _ => return None,
        };
        let sx = if stride * 8 / bits <= 320 { 2 } else { 1 };
        Some((bits, stride, rows, sx, PIC_H / rows as usize))
    }

    fn address_of(&self, d: Option<&Display>, row: u32, byte: u32) -> u32 {
        match (self.view, d) {
            (Some(v), _) => (v.start + row * v.stride + byte) & 0xFFFFF,
            (None, Some(d)) => d.address(row, byte),
            _ => 0,
        }
    }

    /// Address, pixel column and row of a point in the picture.
    fn under(&self, x: usize, y: usize, d: Option<&Display>) -> Option<(u32, u32, u32)> {
        let (x, y) = (x.checked_sub(X0)?, y.checked_sub(PIC_Y)?);
        let (bits, stride, _, sx, sy) = self.format(d)?;
        let (col, row) = ((x / sx) as u32, (y / sy) as u32);
        (x < PIC_W && y < PIC_H && col * bits < stride * 8)
            .then(|| (self.address_of(d, row, col * bits / 8), col, row))
    }

    /// Copy from the machine what the page shows.
    pub fn look(&mut self, m: &Machine) -> Look {
        let (c, b) = (&m.cpu.cpu, &m.board);
        let v = &b.vdp;
        let display = Self::display(m);
        let pc = c.pc();
        let mut pixels = Vec::new();
        let mut recent = Vec::new();
        if self.seen.1 != v.frames || self.seen.0 > b.gcp.blits {
            let frames = v.frames.saturating_sub(self.seen.1).max(1);
            self.in_frame = b.gcp.blits.saturating_sub(self.seen.0) / frames;
            self.seen = (b.gcp.blits, v.frames);
        }
        let mut mem = Vec::new();
        match self.page {
            Page::Memory => mem = (self.top..).take(HEX_BYTES as usize).map(|a| b.peek(a)).collect(),
            Page::Graphics => {
                if let Some((_, stride, rows, ..)) = self.format(display.as_ref()) {
                    let d = display.as_ref();
                    pixels = (0..rows)
                        .flat_map(|r| (0..stride).map(move |i| (r, i)))
                        .map(|(r, i)| b.peek(self.address_of(d, r, i)))
                        .collect();
                }
                if let Some(r) = &b.gcp.recent {
                    recent.extend(r.iter().skip(r.len() - r.len().min((self.in_frame as usize).max(LIST))));
                }
            }
        }
        Look {
            regs: c.regs,
            sregs: c.sregs,
            ip: c.ip,
            flags: c.flags,
            halted: c.halted,
            code: std::array::from_fn(|i| b.peek((pc + i as u32) & 0xFFFFF)),
            area: b.area(self.cursor),
            at_cursor: [0, 1].map(|i| b.peek((self.cursor + i) & 0xFFFFF)),
            mem,
            display,
            palette: std::array::from_fn(|i| v.rgb(i as u8)),
            keyed: std::array::from_fn(|i| v.keyed(i)),
            border: v.borderidx,
            control: v.dispctrl,
            position: (v.screen_dx(), v.screen_dy()),
            line: v.vcnt,
            frames: v.frames,
            modes: [
                ("Interlaced", v.interlaced()),
                ("Genlock", v.genlock()),
                ("Fixed phase", v.fixed_phase()),
            ],
            pixels,
            blits: b.gcp.blits,
            recent,
        }
    }

    /// Draw the page. `new_frame`: the machine has moved on since last time.
    pub fn draw(&mut self, l: &Look, paused: bool, new_frame: bool) {
        self.px.fill(BACK);
        for (n, (p, s)) in [(Page::Memory, "Memory"), (Page::Graphics, "Graphics")]
            .into_iter()
            .enumerate()
        {
            if p == self.page {
                self.fill(X0 - 6 + 8 * CHAR_W * n, 2, (s.len() + 1) * CHAR_W, 20, SELECTED);
            }
            self.put(0, 8 * n, s, TEXT);
        }
        let state = if paused { "PAUSED" } else { "running" };
        self.put(0, 50, &format!("frame {}", l.frames), HINT);
        self.put(0, 70, state, if paused { WARN } else { HINT });
        self.fill(X0, 26, W - 2 * X0, 2, EDGE);
        match self.page {
            Page::Memory => self.draw_memory(l, new_frame),
            Page::Graphics => self.draw_graphics(l),
        }
        let (line, hints) = match self.page {
            Page::Memory => (
                31,
                [
                    "G go to  Enter change  F find  R find next  W save to files  Tab graphics",
                    "1 code 2 DS 3 ES 4 stack 5 screen 6,7 cartridges 8 ROM",
                    "Space pause or run  N next frame  S next instruction",
                ],
            ),
            Page::Graphics => (
                32,
                [
                    "D as displayed  G go to  Arrows move  Z,X row length  B bits  C colors",
                    "O outline blits  Click: its memory  Space pause  N next frame  Tab memory",
                    "",
                ],
            ),
        };
        for (i, h) in hints.iter().enumerate() {
            self.put(line + i, 0, h, HINT);
        }
        if let Some((what, s)) = &self.ask {
            let q = match what {
                Ask::Goto => "Go to",
                Ask::Change => "New bytes",
                Ask::Find => "Find (bytes, or ' and text)",
            };
            let s = format!("{q}: {s}_");
            self.put(line - 1, 0, &s, WARN);
            // An error goes where there is room next to it.
            let (msg, room) = (self.message.clone(), 78usize.saturating_sub(s.len() + 2));
            if msg.len() <= room {
                self.put(line - 1, 78 - msg.len(), &msg, CHANGED);
            }
        } else {
            let msg = self.message.clone();
            self.put(line - 1, 0, &msg, WARN);
        }
    }

    fn draw_memory(&mut self, l: &Look, new_frame: bool) {
        let pairs: Vec<(&str, u16)> = REGS.into_iter().zip(l.regs).collect();
        for (n, i) in [0, 3, 1, 2, 6, 7, 5, 4].into_iter().enumerate() {
            self.pair(2, 9 * n, pairs[i].0, pairs[i].1);
        }
        let pairs: Vec<(&str, u16)> = SREGS.into_iter().zip(l.sregs).collect();
        for (n, (name, v)) in [pairs[1], ("IP", l.ip), pairs[3], pairs[0], pairs[2]]
            .into_iter()
            .enumerate()
        {
            self.pair(3, 9 * n, name, v);
        }
        self.put(3, 45, "flags", HINT);
        self.put(3, 51, &flags(l.flags), VALUE);
        let pc = linear(l.sregs[1], l.ip);
        let code: String = l.code.iter().map(|b| format!("{b:02X} ")).collect();
        self.put(4, 0, if l.halted { "waiting (HLT) at" } else { "next" }, HINT);
        let col = if l.halted { 17 } else { 5 };
        self.put(4, col, &format!("{pc:05X}: {code}"), VALUE);

        // What changed since the last look at the same place.
        if self.old.0 != self.top || self.old.1.len() != l.mem.len() {
            self.marks.fill(0);
        } else {
            for ((m, a), b) in self.marks.iter_mut().zip(&self.old.1).zip(&l.mem) {
                if a != b {
                    *m = MARKED;
                } else if new_frame {
                    *m = m.saturating_sub(1);
                }
            }
        }
        self.old = (self.top, l.mem.clone());
        let at = self.cursor.wrapping_sub(self.top) as usize;
        for (r, row) in l.mem.chunks(16).enumerate() {
            let line = HEX_LINE + r;
            self.put(line, 0, &format!("{:05X}", self.top + 16 * r as u32), HINT);
            for (i, b) in row.iter().enumerate() {
                let n = 16 * r + i;
                let (col, tcol) = (HEX_COL + 3 * i, TEXT_COL + i);
                if n == at {
                    let y = Y0 + line * LINE - 2;
                    self.fill(X0 + col * CHAR_W - 2, y, 2 * CHAR_W + 2, LINE, SELECTED);
                    self.fill(X0 + tcol * CHAR_W - 1, y, CHAR_W, LINE, SELECTED);
                }
                let c = match (self.marks[n], *b) {
                    (1.., _) => CHANGED,
                    (_, 0) => HINT,
                    _ => TEXT,
                };
                self.put(line, col, &format!("{b:02X}"), c);
                self.put(line, tcol, &printable(*b).to_string(), c);
            }
        }
        if self.ask.is_none() && self.message.is_empty() {
            let [a, b] = l.at_cursor;
            let s = format!(
                "{:05X} {}: byte {a:02X} = {a}, word {:04X} = {}",
                self.cursor,
                l.area,
                u16::from_le_bytes([a, b]),
                u16::from_le_bytes([a, b])
            );
            self.put(30, 0, &s, VALUE);
        }
    }

    fn draw_graphics(&mut self, l: &Look) {
        let d = l.display.as_ref();
        self.fill(X0, PIC_Y, PIC_W, PIC_H, 0);
        let format = self.format(d);
        let mut shown = [0u32; 16];
        if let Some((bits, stride, _, sx, sy)) = format {
            let same = d.filter(|d| d.bits == bits);
            for (i, c) in shown.iter_mut().enumerate() {
                *c = if self.grey {
                    (i as u32 * 255 / ((1 << bits) - 1)).min(255) * 0x0001_0101
                } else {
                    let map = match (same, bits) {
                        (Some(d), _) => d.colors[i],
                        (_, 2) => [0, 4, 8, 12][i & 3],
                        (_, 1) => [0, 4][i & 1],
                        _ => i as u8,
                    };
                    l.palette[map as usize]
                };
            }
            let across = ((stride * 8 / bits) as usize).min(PIC_W / sx);
            for (r, row) in l.pixels.chunks(stride as usize).enumerate() {
                let y = PIC_Y + r * sy;
                let line = y * W + X0;
                for p in 0..across {
                    let v = pixel(row, p, bits);
                    self.px[line + p * sx..line + (p + 1) * sx].fill(shown[v]);
                }
                for i in 1..sy {
                    self.px.copy_within(line..line + PIC_W, line + i * W);
                }
            }
            if self.outlines {
                let n = (self.in_frame as usize).min(l.recent.len());
                for b in &l.recent[l.recent.len() - n..] {
                    self.outline(b, d, bits, stride, sx, sy);
                }
            }
        }

        // Beside it: the display's settings and colours.
        let mut side = Vec::new();
        match d {
            Some(d) => {
                side.push(("Display", format!("{}x{}", d.width, d.rows)));
                side.push(("Colors", (1 << d.bits).to_string()));
                side.push(("Starts at", format!("{:05X}", d.address(0, 0))));
                side.push(("Row", format!("{} bytes", d.stride)));
            }
            None => side.push(("Display", "black".into())),
        }
        side.push(("Control", format!("{:04X}", l.control)));
        side.push(("Position", format!("{},{}", l.position.0, l.position.1)));
        side.push(("Border", l.border.to_string()));
        side.push(("Line", l.line.to_string()));
        for (name, on) in l.modes {
            side.push((name, if on { "on" } else { "off" }.into()));
        }
        for (i, (name, v)) in side.iter().enumerate() {
            let y = PIC_Y + i * LINE;
            self.text(SIDE_X, y, name, HINT);
            self.text(W - X0 - v.len() * CHAR_W, y, v, VALUE);
        }
        let y = PIC_Y + 12 * LINE;
        self.text(SIDE_X, y, "Palette", HINT);
        self.text(SIDE_X + 8 * CHAR_W, y, "(* key bit)", HINT);
        for i in 0..16 {
            let (x, y) = (SIDE_X + i % 4 * 70, y + LINE + 4 + i / 4 * 40);
            self.fill(x, y, 62, 16, EDGE);
            self.fill(x + 1, y + 1, 60, 14, l.palette[i]);
            let key = if l.keyed[i] { "*" } else { "" };
            self.text(x, y + 19, &format!("{i}{key}"), HINT);
        }

        // Below: what is shown, what is under the pointer, and the blits.
        let line = 24;
        if let Some((bits, stride, ..)) = format {
            let what = match self.view {
                None => "As displayed".to_string(),
                Some(v) => format!("{:05X}: {stride} bytes a row, {bits} bits a pixel", v.start),
            };
            self.put(line, 0, &what, TEXT);
            if let Some((a, x, y)) = self.pointer.and_then(|(x, y)| self.under(x, y, d)) {
                let v = l
                    .pixels
                    .chunks(stride as usize)
                    .nth(y as usize)
                    .map_or(0, |r| pixel(r, x as usize, bits));
                let s = format!("{x},{y} at {a:05X}: pixel {v}, color {:06X}", shown[v]);
                self.put(line, 78 - s.len(), &s, VALUE);
            }
        } else {
            self.put(line, 0, "The display shows black in this mode.", TEXT);
        }
        let s = format!("Blits: {} a frame, {} in all. The last ones:", self.in_frame, l.blits);
        self.put(line + 1, 0, &s, HINT);
        for (i, b) in l.recent.iter().rev().take(LIST).enumerate() {
            let hit = if b.collided { " collision" } else { "" };
            self.put(line + 2 + i, 1, &format!("{}{hit}", b.packet.describe()), VALUE);
        }
    }

    /// Mark where a blit wrote, if its rows are the picture's.
    fn outline(
        &mut self,
        b: &Blit,
        d: Option<&Display>,
        bits: u32,
        stride: u32,
        sx: usize,
        sy: usize,
    ) {
        let p = &b.packet;
        let down = p.dy as u32 == stride;
        let up = p.dy.wrapping_neg() as u32 == stride;
        if p.fills() || !(down || up || p.height == 1) || p.width == 0 || p.height == 0 {
            return;
        }
        let at = match (self.view, d) {
            (Some(v), _) => p.dst().checked_sub(v.start).map(|o| (o / stride, o % stride)),
            (None, Some(d)) if !d.ibm => d.locate(p.dst()),
            _ => None,
        };
        let Some((row, byte)) = at else { return };
        let (w, h) = (p.width as i64, p.height as i64);
        let first = 15 - (p.dst_sft & 15) as i64;
        let mut x = byte as i64 * 8 + first;
        if p.mode & (1 << 5) != 0 {
            // Right to left: the address is that of the last word.
            x -= (w - 1 + first) / 16 * 16;
        }
        let y = row as i64 - if up { h - 1 } else { 0 };
        let bits = bits as i64;
        let (x0, x1) = (x / bits * sx as i64, (x + w) / bits * sx as i64 - 1);
        let (y0, y1) = (y * sy as i64, (y + h) * sy as i64 - 1);
        let mut dot = |x: i64, y: i64| {
            if (0..PIC_W as i64).contains(&x) && (0..PIC_H as i64).contains(&y) {
                self.px[(PIC_Y + y as usize) * W + X0 + x as usize] = OUTLINE;
            }
        };
        for x in x0.max(0)..=x1.min(PIC_W as i64) {
            dot(x, y0);
            dot(x, y1);
        }
        for y in y0.max(0)..=y1.min(PIC_H as i64) {
            dot(x0, y);
            dot(x1, y);
        }
    }

    fn pair(&mut self, line: usize, col: usize, name: &str, v: u16) {
        self.put(line, col, name, HINT);
        self.put(line, col + 3, &format!("{v:04X}"), VALUE);
    }

    /// Text at a line and column.
    fn put(&mut self, line: usize, col: usize, s: &str, c: u32) {
        self.text(X0 + col * CHAR_W, Y0 + line * LINE, s, c);
    }

    fn text(&mut self, x: usize, y: usize, s: &str, c: u32) {
        for (n, ch) in s.chars().enumerate() {
            for (col, bits) in glyph(ch).iter().enumerate() {
                for row in (0..8).filter(|r| bits >> r & 1 != 0) {
                    self.fill(x + n * CHAR_W + col * 2, y + row * 2, 2, 2, c);
                }
            }
        }
    }

    fn fill(&mut self, x: usize, y: usize, w: usize, h: usize, c: u32) {
        let (x0, x1) = (x.min(W), (x + w).min(W));
        for y in y..(y + h).min(H) {
            self.px[y * W + x0..y * W + x1].fill(c);
        }
    }
}

/// Pixel `p` of a row: the first is in the highest bits of the first byte.
fn pixel(row: &[u8], p: usize, bits: u32) -> usize {
    let bit = p * bits as usize;
    (row[bit / 8] >> (8 - bits as usize - bit % 8)) as usize & ((1 << bits) - 1)
}

fn printable(b: u8) -> char {
    match b {
        0x20..=0x7E => b as char,
        _ => '.',
    }
}

/// `B8000`, `1234:0010`, `ds:si`: hex numbers or registers.
fn address(s: &str, m: &Machine) -> Option<u32> {
    let c = &m.cpu.cpu;
    let part = |s: &str, max: u32| {
        let s = s.trim().to_uppercase();
        if let Some(i) = REGS.iter().position(|r| *r == s) {
            return Some(c.regs[i] as u32);
        }
        if let Some(i) = SREGS.iter().position(|r| *r == s) {
            return Some(c.sregs[i] as u32);
        }
        if s == "IP" {
            return Some(c.ip as u32);
        }
        u32::from_str_radix(&s, 16).ok().filter(|v| *v <= max)
    };
    match s.split_once(':') {
        Some((a, b)) => Some(linear(part(a, 0xFFFF)? as u16, part(b, 0xFFFF)? as u16)),
        None => part(s, 0xFFFFF),
    }
}

/// `41`, `12 34 ab` or `1234ab`: at least one byte.
fn bytes(s: &str) -> Option<Vec<u8>> {
    let mut v = Vec::new();
    for w in s.split_whitespace() {
        if w.len() > 1 && w.len() % 2 != 0 || !w.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        for i in (0..w.len()).step_by(2) {
            v.push(u8::from_str_radix(&w[i..(i + 2).min(w.len())], 16).ok()?);
        }
    }
    (!v.is_empty()).then_some(v)
}

/// The Graphics page as a picture, for a dump to files.
pub fn graphics(m: &Machine) -> Vec<u32> {
    let mut d = Debug::new(Page::Graphics);
    let l = d.look(m);
    d.draw(&l, true, true);
    d.px
}

fn key_of(k: HK) -> Option<Key> {
    Some(match k {
        HK::Up => Key::Up,
        HK::Down => Key::Down,
        HK::Left => Key::Left,
        HK::Right => Key::Right,
        HK::PageUp => Key::PageUp,
        HK::PageDown => Key::PageDown,
        HK::Enter | HK::NumPadEnter => Key::Enter,
        HK::Escape => Key::Escape,
        HK::Backspace | HK::Delete => Key::Delete,
        HK::Tab => Key::Tab,
        HK::Space => Key::Char(' '),
        HK::Semicolon => Key::Char(':'),
        HK::Apostrophe => Key::Char('\''),
        k => match crate::window::menu_key(k)? {
            crate::menu::Key::Char(c) => Key::Char(c),
            _ => return None,
        },
    })
}

pub struct DebugWindow {
    pub debug: Debug,
    /// minifb hands the system a pointer to its `Window`: it must not move,
    /// and on macOS not go away either (see `drop`).
    win: ManuallyDrop<Box<Window>>,
    screen: crate::screen::Screen,
    presses: pointer::Presses,
    /// Keys from before this window had the focus.
    blocked: Vec<HK>,
    drawn: Option<u64>,
}

impl DebugWindow {
    /// Open it a little down and right of the Mindset's window.
    pub fn open(page: Page, main: &Window) -> Result<Self, String> {
        let win = Window::new("Mindset — debug", W, H, WindowOptions::default())
            .map_err(|e| e.to_string())?;
        let mut win = Box::new(win);
        #[cfg(target_os = "macos")]
        crate::window::ignore_early_keys(&win);
        let (x, y) = main.get_position();
        win.set_position(x + 60, y + 60);
        Ok(DebugWindow {
            debug: Debug::new(page),
            win: ManuallyDrop::new(win),
            screen: Default::default(),
            presses: pointer::Presses::new(),
            blocked: Vec::new(),
            drawn: None,
        })
    }

    pub fn is_open(&self) -> bool {
        self.win.is_open()
    }

    /// Whether keys go to this window.
    pub fn has_keys(&mut self) -> bool {
        pointer::has_keys(&mut self.win)
    }

    /// Whether the pointer is on this window, and no other is in front.
    pub fn under_pointer(&mut self) -> bool {
        pointer::over(&mut self.win)
    }

    /// Handle the window's input and draw what has changed. `frame` counts
    /// the machine's frames.
    pub fn update(
        &mut self,
        machine: &Mutex<&mut Machine>,
        frame: u64,
        paused: bool,
    ) -> Result<Vec<Act>, String> {
        let held = self.win.get_keys();
        if !self.has_keys() {
            self.blocked = held.clone();
        }
        self.blocked.retain(|k| held.contains(k));
        let chord = held.iter().any(|k| {
            matches!(
                k,
                HK::LeftCtrl | HK::RightCtrl | HK::LeftSuper | HK::RightSuper | HK::LeftAlt | HK::RightAlt
            )
        });
        let mut keys: Vec<Key> = self
            .win
            .get_keys_pressed(KeyRepeat::Yes)
            .into_iter()
            .filter(|k| !chord && !self.blocked.contains(k))
            .filter_map(key_of)
            .collect();
        if let Some((_, dy)) = self.win.get_scroll_wheel().filter(|s| s.1 != 0.0) {
            keys.extend([if dy > 0.0 { Key::Up } else { Key::Down }; 3]);
        }
        let left = self.win.get_mouse_down(MouseButton::Left);
        let [press, _] = self.presses.poll(&mut self.win, [left, false]);
        let click = press && self.under_pointer();
        let at = self
            .win
            .get_mouse_pos(MouseMode::Discard)
            .map(|(x, y)| (x as usize, y as usize))
            .filter(|(x, y)| *x < W && *y < H);
        let new_frame = self.drawn != Some(frame);
        let mut acts = Vec::new();
        if new_frame || click || !keys.is_empty() || at != self.debug.pointer {
            let look = {
                let mut g = machine.lock().unwrap();
                let m: &mut Machine = &mut g;
                // The machine may be a new one after a restart.
                m.board.gcp.recent.get_or_insert_default();
                acts.extend(keys.into_iter().filter_map(|k| self.debug.key(k, m)));
                self.debug.point(at, click, m);
                self.debug.look(m)
            };
            self.debug.draw(&look, paused, new_frame);
            self.drawn = Some(frame);
        }
        if !acts.is_empty() {
            // What they do shows next time.
            self.drawn = None;
        }
        self.screen.show(&mut self.win, &self.debug.px, W, H)?;
        Ok(acts)
    }

    /// Draw again, although no frame has passed.
    pub fn stale(&mut self) {
        self.drawn = None;
    }
}

impl Drop for DebugWindow {
    fn drop(&mut self) {
        // macOS keeps the closed window, which can still get events, and
        // minifb then uses the `Window`: hide it and leave it in memory.
        #[cfg(target_os = "macos")]
        pointer::hide(&mut self.win);
        // SAFETY: dropped once, here.
        #[cfg(not(target_os = "macos"))]
        unsafe {
            ManuallyDrop::drop(&mut self.win)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mindset::{Config, RomSet};

    fn machine() -> Machine {
        let mut rom = vec![0u8; 38 * 1024];
        rom[0x7FF0..0x7FF4].copy_from_slice(b"Boot");
        let mut m = Machine::new(&RomSet::from_boot_bytes(&rom).unwrap(), &Config::default());
        m.cpu.cpu.sregs[3] = 0x1234;
        m.cpu.cpu.regs[6] = 0x0010;
        m
    }

    fn enter(d: &mut Debug, m: &mut Machine, key: char, s: &str) {
        d.key(Key::Char(key), m);
        for c in s.chars() {
            assert_eq!(d.key(Key::Char(c), m), None);
        }
        d.key(Key::Enter, m);
    }

    #[test]
    fn memory_page_moves_changes_and_finds() {
        let mut m = machine();
        let mut d = Debug::new(Page::Memory);
        enter(&mut d, &mut m, 'g', "1234:0010");
        assert_eq!(d.cursor, 0x12350);
        enter(&mut d, &mut m, 'g', "b8003");
        enter(&mut d, &mut m, 'g', "ds:si");
        assert_eq!((d.cursor, d.top), (0x12350, 0x12350));
        // Wrong input stays to be corrected.
        enter(&mut d, &mut m, 'g', "xyz");
        assert!(d.ask.is_some() && !d.message.is_empty());
        d.key(Key::Escape, &mut m);
        enter(&mut d, &mut m, 'e', "56 79 7065 5");
        assert_eq!(&m.board.ram[0x12350..0x12355], b"Vype\x05");
        assert_eq!(d.cursor, 0x12355);
        enter(&mut d, &mut m, 'f', "'vype");
        assert_eq!(d.cursor, 0x12350);
        enter(&mut d, &mut m, 'f', "70 65");
        assert_eq!(d.cursor, 0x12352);
        d.key(Key::Char('r'), &mut m);
        assert_eq!(d.cursor, 0x12352);
        // The ROM says no.
        enter(&mut d, &mut m, 'f', "'boot'");
        assert_eq!(d.cursor, 0xFFFF0);
        enter(&mut d, &mut m, 'e', "12");
        assert!(d.message.contains("system ROM"), "{}", d.message);
        d.key(Key::Escape, &mut m);
        // Both ends of memory.
        for k in [Key::PageDown, Key::Down, Key::Right] {
            (0..20).for_each(|_| assert_eq!(d.key(k, &mut m), None));
            assert!(d.cursor <= 0xFFFFF && d.top + HEX_BYTES == 0x10_0000);
        }
        for k in [Key::PageUp, Key::Up, Key::Left] {
            (0..3000).for_each(|_| assert_eq!(d.key(k, &mut m), None));
        }
        assert_eq!((d.cursor, d.top), (0, 0));
        assert_eq!(bytes("123"), None);
        assert_eq!(bytes(" "), None);
    }

    #[test]
    fn changed_bytes_are_marked_for_a_while() {
        let mut m = machine();
        let mut d = Debug::new(Page::Memory);
        let frame = |d: &mut Debug, m: &Machine| {
            let l = d.look(m);
            d.draw(&l, false, true);
            d.marks[5]
        };
        assert_eq!(frame(&mut d, &m), 0);
        m.board.poke(0x405, 1);
        assert_eq!(frame(&mut d, &m), MARKED);
        assert!((0..MARKED).map(|_| frame(&mut d, &m)).last() == Some(0));
        // Moving is not a change.
        d.key(Key::PageDown, &mut m);
        assert_eq!(frame(&mut d, &m), 0);
    }

    #[test]
    fn graphics_page_shows_the_screen_memory() {
        let mut m = machine();
        m.board.vdp.dispctrl = 0x0100; // 320x200, 16 colors
        m.board.vdp.palette[5] = 0x1FF;
        m.board.poke(0xB8000 + 160 * 3 + 2, 0x05); // pixel 5 of row 3
        let mut d = Debug::new(Page::Graphics);
        let draw = |d: &mut Debug, m: &Machine| {
            let l = d.look(m);
            d.draw(&l, false, true);
        };
        draw(&mut d, &m);
        let at = (X0 + 5 * 2, PIC_Y + 3 * 2);
        let px = |d: &Debug, x: usize, y: usize| d.px[y * W + x];
        assert_eq!(px(&d, at.0, at.1), 0xFF_FFFF);
        assert_eq!(px(&d, at.0 + 1, at.1 + 1), 0xFF_FFFF);
        assert_eq!(px(&d, at.0 + 2, at.1), 0);
        // One's own view: a row further, so the pixel is a row higher.
        enter(&mut d, &mut m, 'g', "b80a0");
        draw(&mut d, &m);
        assert_eq!(px(&d, at.0, at.1 - 2), 0xFF_FFFF);
        for k in "bbbzxco".chars() {
            d.key(Key::Char(k), &mut m);
            draw(&mut d, &m);
        }
        for _ in 0..400 {
            d.key(Key::Char('x'), &mut m);
        }
        d.key(Key::PageUp, &mut m);
        draw(&mut d, &m);
        d.key(Key::Char('d'), &mut m);
        // A click goes to the pixel's byte.
        d.point(Some(at), true, &m);
        assert_eq!((d.page, d.cursor), (Page::Memory, 0xB8000 + 160 * 3 + 2));
        // And one on a byte selects it.
        let p = (X0 + (HEX_COL + 3) * CHAR_W, Y0 + (HEX_LINE + 1) * LINE);
        d.point(Some(p), true, &m);
        assert_eq!(d.cursor, d.top + 17);
        // A mode that shows black.
        m.board.vdp.dispctrl = 3 << 9;
        d.show(Page::Graphics);
        draw(&mut d, &m);
    }

    #[test]
    fn blits_are_outlined_where_they_wrote() {
        let mut m = machine();
        m.board.vdp.dispctrl = 0x0100;
        let packet = mindset::gcp::Packet {
            mode: 0x0100 | 2 << 11,
            dst_seg: 0xB800,
            dst_adr: 160 * 10 + 4, // pixel 8 of row 10
            dst_sft: 11,           // and one more
            width: 40,
            height: 6,
            dy: 160,
            ..Default::default()
        };
        let blit = Blit {
            packet,
            collided: false,
        };
        m.board.gcp.recent = Some([blit].into());
        m.board.gcp.blits = 1;
        m.board.vdp.frames = 1;
        let mut d = Debug::new(Page::Graphics);
        d.outlines = true;
        let l = d.look(&m);
        d.draw(&l, false, true);
        let marked = |x: usize, y: usize| d.px[(PIC_Y + y) * W + X0 + x] == OUTLINE;
        assert!(marked(18, 20) && marked(37, 31));
        assert!(!marked(17, 20) && !marked(38, 31) && !marked(20, 22) && !marked(18, 32));
    }
}

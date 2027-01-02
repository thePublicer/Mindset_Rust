//! The settings menu, drawn over the Mindset's picture so that it works the
//! same on every platform. It edits a copy of the options; the window loop
//! carries out the [`Action`]s.

use std::path::{Path, PathBuf};

use mindset::vdp::{H_VIS, V_VIS};

use crate::{card, serial, settings, states, Args, CF_SLOT};

pub enum Action {
    None,
    Close,
    /// Put this image in drive A (0) or B (1); `None` ejects.
    Floppy(usize, Option<PathBuf>),
    /// Show this picture or video through genlock; `None` for black.
    Genlock(Option<PathBuf>),
    /// A setting that applies to the running machine changed.
    Live,
    /// Rebuild the machine with the edited settings.
    Restart,
    Reset,
    Screenshot,
    /// Push the page out of the printer.
    EjectPage,
    /// Open the debug window.
    Debug,
    /// Save the machine's state in this slot, or go on from it.
    SaveState(usize),
    LoadState(usize),
    /// Back to where the machine was before the last load.
    UndoLoad,
    /// Start or stop the video.
    Record,
    Save,
    Quit,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Back,
    PageUp,
    PageDown,
    Tab,
    Char(char),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Main,
    Display,
    Input,
    Machine,
    Serial,
    Cart(usize),
    States,
    Files(Pick),
}

/// What a file is being chosen for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pick {
    Floppy(usize),
    Genlock,
    Bios,
    Hd,
    Cf,
    Cart(usize),
    CartLo(usize),
    CartHi(usize),
}

impl Pick {
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Pick::Floppy(_) => &["imd", "img", "ima", "dsk"],
            Pick::Genlock => &["png", "rgb", "rgb24", "raw"],
            Pick::Hd => &["hdv", "img", "hda", "dsk"],
            Pick::Cf => &["img", "hdv", "raw", "dsk"],
            _ => &["rom", "bin"],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Item {
    Resume,
    Open(Page),
    KeepFloppies,
    Screenshot,
    Reset,
    Save,
    Quit,
    Composite,
    Scale,
    Volume,
    Beeper,
    MousePort,
    Ghosting,
    Ram,
    Stereo,
    HdReadonly,
    HdType,
    HdRam,
    CfSlot,
    Printer,
    EjectPage,
    Debug,
    SaveState(usize),
    LoadState(usize),
    UndoLoad,
    Record,
    Cable,
    TcpPort,
    Baud,
    CartNvram(usize),
    Restart,
    /// Make a blank CompactFlash card in this folder.
    NewCard,
    /// File list: nothing in this slot, the parent folder, or an entry.
    NoFile,
    Parent,
    Entry(usize),
}

struct Row {
    label: String,
    value: String,
    item: Item,
}

struct Entry {
    name: String,
    path: PathBuf,
    is_dir: bool,
}

pub struct Menu {
    pub open: bool,
    /// The options as edited; machine options wait for a restart.
    pub args: Args,
    /// The running machine's options.
    applied: Vec<String>,
    /// Port for the RS-232 TCP server, kept while another cable is chosen.
    tcp_port: u16,
    page: Page,
    sel: usize,
    top: usize,
    /// Where to return to: page and selected row.
    back: Vec<(Page, usize)>,
    dir: PathBuf,
    entries: Vec<Entry>,
    all_files: bool,
    /// Size of a new CompactFlash card in MB.
    card_mb: u32,
    message: String,
    /// A floppy whose unsaved changes the user was warned about.
    confirm: Option<usize>,
    sound: bool,
    /// No machine to run yet: there is no usable system ROM.
    waiting: bool,
    /// What the save state slots hold, and whether a load can be undone.
    pub slots: [Option<String>; states::SLOTS],
    pub can_undo: bool,
    /// A video is being recorded.
    pub recording: bool,
    /// Last pointer position, to select a row only when it moves.
    mouse: Option<(f32, f32)>,
}

const TCP_PORT: u16 = 2323;
pub const NEEDS_XTIDE: &str = "The card needs the XTIDE Universal BIOS cartridge.";

/// Rows that fit on the panel.
const ROWS: usize = 16;
const ROW_H: usize = 20;
const LIST_Y: usize = 76;
const PANEL_X: usize = 40;
const PANEL_Y: usize = 24;
const CHAR_W: usize = 12;
const COLS: usize = (H_VIS - 2 * PANEL_X - 24) / CHAR_W;

impl Menu {
    pub fn new(args: &Args, sound: bool) -> Self {
        Menu {
            open: false,
            args: args.clone(),
            applied: hardware(args),
            tcp_port: serial::port(args).unwrap_or(TCP_PORT),
            page: Page::Main,
            sel: 0,
            top: 0,
            back: Vec::new(),
            dir: PathBuf::new(),
            entries: Vec::new(),
            all_files: false,
            card_mb: 16,
            message: String::new(),
            confirm: None,
            sound,
            waiting: false,
            slots: states::slots(),
            can_undo: false,
            recording: false,
            mouse: None,
        }
    }

    pub fn show(&mut self) {
        self.open = true;
        self.page = Page::Main;
        self.back.clear();
        self.mouse = None;
        self.go(Page::Main, 0);
    }

    /// Open the menu on a problem at startup. `wanted` are the options that
    /// were asked for; without a running machine the menu stays open until
    /// one starts.
    pub fn problem(&mut self, wanted: Args, running: bool, why: &str) {
        self.show();
        self.waiting = !running;
        self.args = wanted;
        self.tcp_port = serial::port(&self.args).unwrap_or(TCP_PORT);
        if !running && self.args.bios.is_none() && self.args.rom_dir.is_none() {
            self.back.push((Page::Main, 1));
            self.go(Page::Files(Pick::Bios), 0);
            self.browse(Pick::Bios);
        }
        self.say(why);
    }

    /// Close the menu, if there is a machine to go back to.
    pub fn try_close(&mut self) {
        if self.waiting {
            self.say("Choose a system ROM first.");
        } else {
            self.open = false;
        }
    }

    /// The machine stands still, except on the page whose settings (volume,
    /// composite) are judged by hearing and seeing them.
    pub fn pauses(&self) -> bool {
        self.waiting || self.open && self.page != Page::Display
    }

    pub fn say(&mut self, s: impl Into<String>) {
        self.message = s.into();
    }

    /// Ask once before dropping a floppy's unsaved changes: true when the
    /// same choice was already warned about.
    pub fn confirmed(&mut self, drive: usize) -> bool {
        let yes = self.confirm == Some(drive);
        self.confirm = (!yes).then_some(drive);
        yes
    }

    /// The machine now runs with the edited options.
    pub fn restarted(&mut self) {
        self.applied = hardware(&self.args);
        self.waiting = false;
    }

    /// The cable couldn't be changed: show the one that is in.
    pub fn keep_cable(&mut self, args: &Args) {
        self.args.rs232 = args.rs232.clone();
        self.tcp_port = serial::port(args).unwrap_or(self.tcp_port);
    }

    pub fn pending(&self) -> bool {
        hardware(&self.args) != self.applied
    }

    /// No machine to run yet.
    pub fn waiting(&self) -> bool {
        self.waiting
    }

    /// The port offered for the RS-232 TCP server.
    pub fn tcp_port(&self) -> u16 {
        self.tcp_port
    }

    /// The drive whose unsaved changes the last refusal was about.
    pub fn unconfirmed(&self) -> Option<usize> {
        self.confirm
    }

    pub fn forget_confirm(&mut self) {
        self.confirm = None;
    }

    /// The name of the file in this slot.
    pub fn current(&self, pick: Pick) -> Option<String> {
        let a = &self.args;
        let p = match pick {
            Pick::Floppy(i) => &a.floppy[i],
            Pick::Genlock => return a.genlock.as_deref().map(|g| name_of(Path::new(g))),
            Pick::Bios if a.bios.is_none() => &a.rom_dir,
            Pick::Bios => &a.bios,
            Pick::Hd => &a.hd,
            Pick::Cf => &a.cf,
            Pick::Cart(i) => &a.cart[i].rom,
            Pick::CartLo(i) => &a.cart[i].lo,
            Pick::CartHi(i) => &a.cart[i].hi,
        };
        p.as_deref().map(name_of)
    }

    fn go(&mut self, page: Page, sel: usize) {
        self.page = page;
        self.sel = sel;
        self.top = 0;
        self.message.clear();
        self.confirm = None;
    }

    /// Back to the page that led here.
    pub fn leave(&mut self) {
        let (p, s) = self.back.pop().unwrap_or((Page::Main, 0));
        self.go(p, s);
    }

    fn rows(&self) -> Vec<Row> {
        let a = &self.args;
        let row = |label: &str, value: String, item| Row {
            label: label.into(),
            value,
            item,
        };
        let onoff = |b: bool| String::from(if b { "on" } else { "off" });
        let file = |p: &Option<PathBuf>, none: &str| p.as_ref().map_or(none.into(), |p| name_of(p));
        let more = || String::from(">");
        let mut v = match self.page {
            Page::Main => {
                let mut v = vec![
                    row("Resume", String::new(), Item::Resume),
                    row(
                        "Floppy A:",
                        file(&a.floppy[0], "(empty)"),
                        Item::Open(Page::Files(Pick::Floppy(0))),
                    ),
                    row(
                        "Floppy B:",
                        file(&a.floppy[1], "(empty)"),
                        Item::Open(Page::Files(Pick::Floppy(1))),
                    ),
                    row(
                        "Save changes to floppy images",
                        onoff(a.save_disks),
                        Item::KeepFloppies,
                    ),
                    row("Display and sound", more(), Item::Open(Page::Display)),
                    row("Keyboard and mouse", more(), Item::Open(Page::Input)),
                    row(
                        "Machine, hard disk, cartridges",
                        more(),
                        Item::Open(Page::Machine),
                    ),
                    row("Save states", more(), Item::Open(Page::States)),
                    row("Take a screenshot", String::new(), Item::Screenshot),
                    row(
                        if self.recording {
                            "Stop the video"
                        } else {
                            "Record a video"
                        },
                        String::new(),
                        Item::Record,
                    ),
                    row("Debug window", String::new(), Item::Debug),
                    row("Reset the machine", String::new(), Item::Reset),
                    row("Save settings", String::new(), Item::Save),
                    row("Quit", String::new(), Item::Quit),
                ];
                if self.prints() {
                    let eject = row("Eject the printed page", String::new(), Item::EjectPage);
                    let at = v.iter().position(|r| r.item == Item::Reset);
                    v.insert(at.unwrap_or(v.len()), eject);
                }
                v
            }
            Page::Display => vec![
                row("Window size", format!("{}x", a.scale), Item::Scale),
                row(
                    "Picture",
                    if a.composite {
                        "composite (TV)"
                    } else {
                        "RGB monitor"
                    }
                    .into(),
                    Item::Composite,
                ),
                row(
                    "Volume",
                    match (self.sound, a.volume) {
                        (false, _) => "no sound output".into(),
                        (_, 0) => "off".into(),
                        (_, v) => format!("{v}%"),
                    },
                    Item::Volume,
                ),
                row(
                    "Beeper pitch",
                    match a.beeper_hz {
                        0 => "silent".into(),
                        hz => format!("{hz} Hz"),
                    },
                    Item::Beeper,
                ),
                row(
                    "Genlock picture or video",
                    match a.genlock.as_deref() {
                        None => "(none)".into(),
                        Some("-") => "standard input".into(),
                        Some(g) => name_of(Path::new(g)),
                    },
                    Item::Open(Page::Files(Pick::Genlock)),
                ),
            ],
            Page::Input => vec![
                row(
                    "Mouse / joystick ports",
                    if a.mouse_on_a {
                        "mouse A, joystick B"
                    } else {
                        "joystick A, mouse B"
                    }
                    .into(),
                    Item::MousePort,
                ),
                row(
                    "Keyboard ghost keys",
                    if a.no_ghosting {
                        "off"
                    } else {
                        "on, as on the real one"
                    }
                    .into(),
                    Item::Ghosting,
                ),
            ],
            Page::Machine => {
                let bios = if a.bios.is_some() {
                    &a.bios
                } else {
                    &a.rom_dir
                };
                let cart = |i: usize| {
                    let c = &a.cart[i];
                    let nv = if c.nvram { " + NVRAM" } else { "" };
                    match c.rom.as_ref().or(c.lo.as_ref()).or(c.hi.as_ref()) {
                        Some(p) => format!("{}{nv}", name_of(p)),
                        None if c.nvram => "NVRAM".into(),
                        None => "(empty)".into(),
                    }
                };
                vec![
                    row(
                        "System ROM",
                        file(bios, "(none)"),
                        Item::Open(Page::Files(Pick::Bios)),
                    ),
                    row(
                        "Memory",
                        a.ram_kb.map_or("standard".into(), |k| format!("{k} KB")),
                        Item::Ram,
                    ),
                    row("Stereo Sound Module", onoff(a.stereo), Item::Stereo),
                    row(
                        "Hard disk",
                        file(&a.hd, "(none)"),
                        Item::Open(Page::Files(Pick::Hd)),
                    ),
                    row("  Write-protected", onoff(a.hd_readonly), Item::HdReadonly),
                    row(
                        "  Drive type",
                        a.hd_type
                            .map_or("from image size".into(), |t| t.to_string()),
                        Item::HdType,
                    ),
                    row("RAM disk", onoff(a.hd_ram), Item::HdRam),
                    row(
                        "CompactFlash card",
                        file(&a.cf, "(none)"),
                        Item::Open(Page::Files(Pick::Cf)),
                    ),
                    row("  In rear slot", a.cf_slot.to_string(), Item::CfSlot),
                    row("RS-232 module", self.cable(), Item::Open(Page::Serial)),
                    row(
                        "Printer",
                        a.printer.as_deref().map_or("off".into(), name_of),
                        Item::Printer,
                    ),
                    row("Cartridge 1", cart(0), Item::Open(Page::Cart(0))),
                    row("Cartridge 2", cart(1), Item::Open(Page::Cart(1))),
                ]
            }
            Page::Serial => {
                let mut v = vec![row("Connected to", self.cable(), Item::Cable)];
                if serial::port(a).is_some() {
                    v.push(row("TCP port", self.tcp_port.to_string(), Item::TcpPort));
                    let baud = format!("{} baud", a.rs232_baud);
                    v.push(row("Speed of the TCP end", baud, Item::Baud));
                }
                v
            }
            Page::Cart(i) => {
                let c = &a.cart[i];
                vec![
                    row(
                        "ROM",
                        file(&c.rom, "(none)"),
                        Item::Open(Page::Files(Pick::Cart(i))),
                    ),
                    row(
                        "or two EPROMs: LO (even)",
                        file(&c.lo, "(none)"),
                        Item::Open(Page::Files(Pick::CartLo(i))),
                    ),
                    row(
                        "               HI (odd)",
                        file(&c.hi, "(none)"),
                        Item::Open(Page::Files(Pick::CartHi(i))),
                    ),
                    row(
                        "Battery-backed RAM",
                        match (&c.nvram_file, c.nvram) {
                            (_, false) => "off".into(),
                            (Some(p), _) => name_of(p),
                            (None, _) => "on, not saved".into(),
                        },
                        Item::CartNvram(i),
                    ),
                ]
            }
            Page::States => {
                let mut v = Vec::new();
                for (i, s) in self.slots.iter().enumerate() {
                    let held = s.clone().unwrap_or("(empty)".into());
                    v.push(row(&format!("Save in {}", i + 1), held, Item::SaveState(i)));
                }
                for (i, s) in self.slots.iter().enumerate() {
                    if let Some(s) = s {
                        let label = format!("Load {}", i + 1);
                        v.push(row(&label, s.clone(), Item::LoadState(i)));
                    }
                }
                if self.can_undo {
                    v.push(row("Undo the last load", String::new(), Item::UndoLoad));
                }
                v
            }
            Page::Files(pick) => {
                let none = match pick {
                    Pick::Floppy(i) if a.floppy[i].is_some() => Some("(eject)"),
                    Pick::Floppy(_) | Pick::Bios => None,
                    Pick::Hd => Some("(no hard disk)"),
                    Pick::Cf => Some("(no card)"),
                    _ => Some("(none)"),
                };
                let mut v = Vec::new();
                if let Some(n) = none {
                    v.push(row(n, String::new(), Item::NoFile));
                }
                if pick == Pick::Cf {
                    let size = format!("{} MB", self.card_mb);
                    v.push(row("New blank card here", size, Item::NewCard));
                }
                if self.dir.parent().is_some() {
                    v.push(row("../", String::new(), Item::Parent));
                }
                for (i, e) in self.entries.iter().enumerate() {
                    let slash = if e.is_dir { "/" } else { "" };
                    v.push(row(
                        &format!("{}{slash}", e.name),
                        String::new(),
                        Item::Entry(i),
                    ));
                }
                v
            }
        };
        if self.waiting && self.page == Page::Main {
            v.retain(|r| !matches!(r.item, Item::Resume | Item::Reset | Item::Screenshot | Item::Record | Item::Debug
                | Item::Open(Page::States)));
            v.insert(
                0,
                row(
                    "System ROM",
                    file(&a.bios, "(none)"),
                    Item::Open(Page::Files(Pick::Bios)),
                ),
            );
            v.insert(0, row("Start the Mindset", String::new(), Item::Restart));
        }
        if matches!(self.page, Page::Machine | Page::Serial | Page::Cart(_)) && self.pending() {
            v.push(row(
                "Restart with these settings",
                String::new(),
                Item::Restart,
            ));
        }
        v
    }

    /// The running machine has a printer.
    pub fn prints(&self) -> bool {
        self.applied.iter().any(|o| o.starts_with("--printer"))
    }

    /// What the RS-232 module is connected to, in words.
    fn cable(&self) -> String {
        match self.args.rs232.as_deref() {
            None => "not fitted".into(),
            Some("none") => "nothing".into(),
            Some("loopback") => "loopback plug".into(),
            Some(_) => format!("TCP port {}", self.tcp_port),
        }
    }

    pub fn key(&mut self, k: Key) -> Action {
        let rows = self.rows();
        let last = rows.len().saturating_sub(1);
        self.sel = self.sel.min(last);
        let item = rows.get(self.sel).map(|r| r.item);
        if matches!(k, Key::Up | Key::Down | Key::PageUp | Key::PageDown) {
            self.message.clear();
            self.confirm = None;
        }
        match k {
            Key::Up => self.sel = if self.sel == 0 { last } else { self.sel - 1 },
            Key::Down => self.sel = if self.sel >= last { 0 } else { self.sel + 1 },
            Key::PageUp => self.sel = self.sel.saturating_sub(ROWS - 1),
            Key::PageDown => self.sel = (self.sel + ROWS - 1).min(last),
            Key::Back => {
                if self.page == Page::Main {
                    return self.close();
                }
                self.leave();
            }
            Key::Tab => {
                if let Page::Files(p) = self.page {
                    self.all_files = !self.all_files;
                    let dir = self.dir.clone();
                    self.list(dir, p);
                }
            }
            Key::Char(c) => {
                // Jump to the next entry starting with this letter.
                if matches!(self.page, Page::Files(_)) {
                    let n = rows.len();
                    let hit = (1..=n).map(|d| (self.sel + d) % n.max(1)).find(|&i| {
                        matches!(rows[i].item, Item::Entry(_))
                            && rows[i].label.to_lowercase().starts_with(c)
                    });
                    if let Some(i) = hit {
                        self.sel = i;
                        self.confirm = None;
                        self.message.clear();
                    }
                }
            }
            Key::Left | Key::Right => {
                if let Some(it) = item {
                    return self.change(it, if k == Key::Left { -1 } else { 1 }, false);
                }
            }
            Key::Enter => {
                if let Some(it) = item {
                    return self.enter(it);
                }
            }
        }
        Action::None
    }

    fn close(&mut self) -> Action {
        self.try_close();
        if self.open {
            Action::None
        } else {
            Action::Close
        }
    }

    fn enter(&mut self, item: Item) -> Action {
        match item {
            Item::Resume => return self.close(),
            Item::Open(p) => {
                self.back.push((self.page, self.sel));
                self.go(p, 0);
                if let Page::Files(pick) = p {
                    self.browse(pick);
                }
            }
            Item::Screenshot => return Action::Screenshot,
            Item::EjectPage => return Action::EjectPage,
            Item::Debug => return Action::Debug,
            Item::SaveState(i) => return Action::SaveState(i),
            Item::LoadState(i) => return Action::LoadState(i),
            Item::UndoLoad => return Action::UndoLoad,
            Item::Record => return Action::Record,
            Item::Reset => return Action::Reset,
            Item::Save => return Action::Save,
            Item::Quit => return Action::Quit,
            Item::Restart => return Action::Restart,
            Item::NoFile => return self.chosen(None),
            Item::NewCard => {
                let path = card::free_name(&self.dir);
                match card::create(&path, self.card_mb) {
                    Ok(()) => {
                        let made = format!("Made {}, without DOS.", name_of(&path));
                        let action = self.chosen(Some(path));
                        let more = std::mem::take(&mut self.message);
                        self.say(format!("{made} {more}"));
                        return action;
                    }
                    Err(e) => self.say(e),
                }
            }
            Item::Parent => {
                if let (Page::Files(p), Some(up)) = (self.page, self.dir.parent()) {
                    let (up, from) = (up.to_path_buf(), self.dir.clone());
                    self.list(up, p);
                    self.select_path(&from);
                }
            }
            Item::Entry(i) => {
                let (path, is_dir) = (self.entries[i].path.clone(), self.entries[i].is_dir);
                match self.page {
                    Page::Files(p) if is_dir => self.list(path, p),
                    _ => return self.chosen(Some(path)),
                }
            }
            _ => return self.change(item, 1, true),
        }
        Action::None
    }

    /// Step a setting's value (`wrap` from the last back to the first).
    pub fn change(&mut self, item: Item, dir: i32, wrap: bool) -> Action {
        self.message.clear();
        let a = &mut self.args;
        let live = match item {
            Item::KeepFloppies => {
                a.save_disks = !a.save_disks;
                if a.save_disks {
                    self.message =
                        "Raw images are written when ejected and on exit; IMD can't be.".into();
                }
                true
            }
            Item::Composite => {
                a.composite = !a.composite;
                true
            }
            Item::Scale => {
                a.scale = step(&[1, 2, 4], a.scale, dir, wrap);
                true
            }
            Item::Volume => {
                const V: [u32; 11] = [0, 10, 20, 30, 40, 50, 60, 70, 80, 90, 100];
                a.volume = step(&V, a.volume, dir, wrap);
                true
            }
            Item::Beeper => {
                const HZ: [u32; 8] = [0, 1200, 1600, 2000, 2400, 2800, 3200, 4000];
                a.beeper_hz = step(&HZ, a.beeper_hz, dir, wrap);
                true
            }
            Item::MousePort => {
                a.mouse_on_a = !a.mouse_on_a;
                true
            }
            Item::Ghosting => {
                a.no_ghosting = !a.no_ghosting;
                true
            }
            Item::Ram => {
                const KB: [Option<u32>; 4] = [None, Some(256), Some(384), Some(512)];
                a.ram_kb = step(&KB, a.ram_kb, dir, wrap);
                false
            }
            Item::Stereo => {
                a.stereo = !a.stereo;
                false
            }
            Item::HdReadonly => {
                a.hd_readonly = !a.hd_readonly;
                false
            }
            Item::HdType => {
                const T: [Option<u8>; 5] = [None, Some(0), Some(1), Some(2), Some(3)];
                a.hd_type = step(&T, a.hd_type, dir, wrap);
                false
            }
            Item::HdRam => {
                a.hd_ram = !a.hd_ram;
                if a.hd_ram {
                    self.message = "Its files are lost on restart and on exit.".into();
                }
                false
            }
            Item::NewCard => {
                self.card_mb = step(&card::SIZES, self.card_mb, dir, wrap);
                return Action::None;
            }
            Item::CfSlot => {
                let taken = a.taken_slots();
                let free: Vec<u8> = (0..6).filter(|s| !taken[*s as usize]).collect();
                a.cf_slot = step(&free, a.cf_slot, dir, wrap);
                false
            }
            Item::Printer => {
                a.printer = match a.printer {
                    Some(_) => None,
                    None => Some(settings::print_dir()),
                };
                if let Some(p) = &a.printer {
                    self.message = format!("After a restart, pages go to {}", p.display());
                }
                false
            }
            Item::Cable => {
                let tcp = format!("tcp:{}", self.tcp_port);
                let all = [None, Some("none"), Some("loopback"), Some(tcp.as_str())];
                a.rs232 = step_at(&all, a.rs232.as_deref(), dir, wrap).map(String::from);
                true
            }
            Item::TcpPort => {
                // Not the ports below 1024, which need an administrator.
                let p = i32::from(self.tcp_port) + dir;
                self.tcp_port = p.clamp(1024, 65535) as u16;
                a.rs232 = Some(format!("tcp:{}", self.tcp_port));
                true
            }
            Item::Baud => {
                // The BIOS's own divisor gives exactly 9375.
                const B: [u32; 9] = [300, 600, 1200, 2400, 4800, 9375, 9600, 19200, 38400];
                a.rs232_baud = step(&B, a.rs232_baud, dir, wrap);
                true
            }
            Item::CartNvram(i) => {
                let c = &mut a.cart[i];
                c.nvram = !c.nvram;
                if c.nvram && c.nvram_file.is_none() {
                    let kind = if c.rom.is_some() || c.lo.is_some() {
                        "-hybrid"
                    } else {
                        ""
                    };
                    c.nvram_file = Some(settings::dir().join(format!("cart{}{kind}.nvram", i + 1)));
                }
                false
            }
            _ => return Action::None,
        };
        self.make_room();
        if matches!(item, Item::Cable | Item::TcpPort) && serial::port(&self.args).is_some() {
            self.message = format!("Connect a terminal to 127.0.0.1, port {}.", self.tcp_port);
        }
        if item == Item::Cable && self.pending() {
            self.message = "The module is fitted or removed at the restart.".into();
        }
        if live {
            Action::Live
        } else {
            if self.message.is_empty() && self.pending() {
                self.message = "Takes effect when the machine restarts.".into();
            }
            Action::None
        }
    }

    fn chosen(&mut self, path: Option<PathBuf>) -> Action {
        self.message.clear();
        let Page::Files(pick) = self.page else {
            return Action::None;
        };
        let action = self.put(pick, path);
        if !matches!(action, Action::Floppy(..) | Action::Genlock(_)) {
            let moved = std::mem::take(&mut self.message);
            self.leave();
            if !moved.is_empty() {
                self.say(moved);
            } else if self.pending() && !self.waiting {
                self.say("Takes effect when the machine restarts.");
            }
            if pick == Pick::Cf && self.card_needs_cart() {
                self.say(NEEDS_XTIDE);
            }
        }
        action
    }

    /// Put a file (or nothing) in a slot.
    pub fn put(&mut self, pick: Pick, path: Option<PathBuf>) -> Action {
        let a = &mut self.args;
        match pick {
            Pick::Floppy(i) => return Action::Floppy(i, path),
            Pick::Genlock => return Action::Genlock(path),
            Pick::Bios => {
                a.bios = path;
                a.rom_dir = None;
                if self.waiting {
                    return Action::Restart;
                }
            }
            Pick::Hd => a.hd = path,
            Pick::Cf => {
                // The geometry belonged to the other card.
                if a.cf != path {
                    a.cf_chs = None;
                }
                a.cf = path;
            }
            Pick::Cart(i) => {
                let c = &mut a.cart[i];
                (c.rom, c.lo, c.hi) = (path, None, None);
            }
            Pick::CartLo(i) => {
                a.cart[i].lo = path;
                a.cart[i].rom = None;
            }
            Pick::CartHi(i) => {
                a.cart[i].hi = path;
                a.cart[i].rom = None;
            }
        }
        self.make_room();
        Action::None
    }

    /// Move the card to a slot that no other module uses, if it must.
    pub fn make_room(&mut self) {
        let a = &mut self.args;
        if a.cf.is_some() && a.taken_slots()[a.cf_slot as usize] {
            a.cf_slot = CF_SLOT;
            self.message = format!("The CompactFlash card moves to slot {CF_SLOT}.");
        }
    }

    /// A card, but no cartridge that could start from it.
    pub fn card_needs_cart(&self) -> bool {
        let a = &self.args;
        a.cf.is_some()
            && a.cart
                .iter()
                .all(|c| c.rom.is_none() && c.lo.is_none() && c.hi.is_none())
    }

    /// Open the file list where the current file is.
    fn browse(&mut self, pick: Pick) {
        let (dir, cur) = self.folder(pick);
        self.list(dir, pick);
        if let Some(p) = cur.and_then(|p| std::path::absolute(p).ok()) {
            self.select_path(&p);
        }
    }

    /// The folder to choose this file from, and the one there is now.
    pub fn folder(&self, pick: Pick) -> (PathBuf, Option<PathBuf>) {
        let a = &self.args;
        let cart = |i: usize| {
            let c = &a.cart[i];
            c.rom.clone().or(c.lo.clone()).or(c.hi.clone())
        };
        let cur = match pick {
            Pick::Floppy(i) => a.floppy[i].clone(),
            Pick::Genlock => a.genlock.as_ref().filter(|g| *g != "-").map(PathBuf::from),
            Pick::Bios => a.bios.clone().or(a.rom_dir.clone()),
            Pick::Hd => a.hd.clone(),
            Pick::Cf => a.cf.clone(),
            Pick::Cart(i) => cart(i),
            Pick::CartLo(i) => a.cart[i].lo.clone().or(cart(i)),
            Pick::CartHi(i) => a.cart[i].hi.clone().or(cart(i)),
        };
        // Comma lists (one EPROM per bank) open at the first one.
        let first = |p: PathBuf| PathBuf::from(p.to_string_lossy().split(',').next().unwrap_or(""));
        let cur = cur.map(|p| if p.exists() { p } else { first(p) });
        let fallback = [
            Some(self.dir.clone()),
            a.floppy[0].clone(),
            a.floppy[1].clone(),
            a.bios.clone(),
        ];
        let dir = std::iter::once(cur.clone())
            .chain(fallback)
            .flatten()
            .filter_map(|p| {
                let p = std::path::absolute(p).ok()?;
                if p.is_dir() {
                    Some(p)
                } else {
                    p.parent().filter(|d| d.is_dir()).map(Path::to_path_buf)
                }
            })
            .next()
            .unwrap_or_else(settings::start_dir);
        (dir, cur)
    }

    fn select_path(&mut self, p: &Path) {
        let hit = self
            .rows()
            .iter()
            .position(|r| matches!(r.item, Item::Entry(i) if self.entries[i].path.as_path() == p));
        if let Some(i) = hit {
            self.sel = i;
        }
    }

    fn list(&mut self, dir: PathBuf, pick: Pick) {
        let ext = pick.extensions();
        let rd = match std::fs::read_dir(&dir) {
            Ok(r) => r,
            Err(e) => return self.say(format!("{}: {e}", name_of(&dir))),
        };
        let mut v: Vec<Entry> =
            rd.flatten()
                .filter_map(|e| {
                    let path = e.path();
                    let name = e.file_name().to_string_lossy().into_owned();
                    let is_dir = path.is_dir();
                    let known = path.extension().is_some_and(|x| {
                        let x = x.to_string_lossy().to_lowercase();
                        ext.contains(&x.as_str())
                    });
                    (!name.starts_with('.') && (is_dir || known || self.all_files))
                        .then_some(Entry { name, path, is_dir })
                })
                .collect();
        v.sort_by_key(|e| (!e.is_dir, e.name.to_lowercase()));
        self.entries = v;
        self.dir = dir;
        self.sel = 0;
        self.top = 0;
        self.message.clear();
        self.confirm = None;
    }

    fn scroll(&mut self, rows: usize) {
        self.sel = self.sel.min(rows.saturating_sub(1));
        self.top = self
            .top
            .min(self.sel)
            .max((self.sel + 1).saturating_sub(ROWS))
            .min(rows.saturating_sub(ROWS));
    }

    fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        let (x, y) = (x as i32, y as i32 - LIST_Y as i32);
        if y < 0 || x < PANEL_X as i32 || x >= (H_VIS - PANEL_X) as i32 {
            return None;
        }
        let i = y as usize / ROW_H;
        (i < ROWS && self.top + i < self.rows().len()).then_some(self.top + i)
    }

    /// Pointer position in picture pixels; `click` on a left press.
    pub fn pointer(&mut self, x: f32, y: f32, click: bool) -> Action {
        let moved = self.mouse.is_some_and(|m| m != (x, y));
        self.mouse = Some((x, y));
        let Some(i) = self.row_at(x, y) else {
            return Action::None;
        };
        if (moved || click) && i != self.sel {
            self.sel = i;
            self.message.clear();
            self.confirm = None;
        }
        if click {
            self.key(Key::Enter)
        } else {
            Action::None
        }
    }

    pub fn draw(&mut self, px: &mut [u32]) {
        const PANEL: u32 = 0x0018_1C2C;
        const EDGE: u32 = 0x0070_80B0;
        const TEXT: u32 = 0x00E0_E4F0;
        const VALUE: u32 = 0x0090_D0FF;
        const SELECTED: u32 = 0x0034_4C90;
        const HINT: u32 = 0x0098_A0B8;
        const WARN: u32 = 0x00FF_D070;

        for p in px.iter_mut() {
            *p = (*p >> 2) & 0x003F_3F3F;
        }
        let (w, h) = (H_VIS - 2 * PANEL_X, V_VIS - 2 * PANEL_Y);
        fill(px, PANEL_X, PANEL_Y, w, h, EDGE);
        fill(px, PANEL_X + 2, PANEL_Y + 2, w - 4, h - 4, PANEL);
        let x0 = PANEL_X + 12;

        let title = match self.page {
            Page::States => "Save states".into(),
            Page::Main => "Mindset".to_string(),
            Page::Display => "Display and sound".into(),
            Page::Input => "Keyboard and mouse".into(),
            Page::Machine => "Machine".into(),
            Page::Serial => "RS-232 module".into(),
            Page::Cart(i) => format!("Cartridge {}", i + 1),
            Page::Files(_) => self.dir.to_string_lossy().into_owned(),
        };
        text(px, x0, PANEL_Y + 14, &tail(&title, COLS), WARN);
        fill(px, x0, PANEL_Y + 38, w - 24, 2, EDGE);

        let rows = self.rows();
        self.scroll(rows.len());
        for (n, (i, r)) in rows
            .iter()
            .enumerate()
            .skip(self.top)
            .take(ROWS)
            .enumerate()
        {
            let y = LIST_Y + n * ROW_H;
            if i == self.sel {
                fill(px, PANEL_X + 6, y, w - 12, ROW_H, SELECTED);
            }
            // Labels give way to values only in the file list (no values).
            let label = head(&r.label, COLS);
            text(px, x0, y + 3, &label, TEXT);
            let room = COLS.saturating_sub(label.chars().count() + 2);
            let value = tail(&r.value, room);
            let vx = x0 + (COLS - value.chars().count()) * CHAR_W;
            text(px, vx, y + 3, &value, VALUE);
        }
        let y = LIST_Y + ROWS * ROW_H + 8;
        if self.message.is_empty() {
            if rows.len() > ROWS {
                let s = format!("{} of {}", self.sel + 1, rows.len());
                text(px, x0, y, &s, HINT);
            }
        } else {
            // Long messages (paths) use the free lines above.
            let chars: Vec<char> = self.message.chars().collect();
            let free = 1 + ROWS.saturating_sub(rows.len() + 1);
            let lines: Vec<String> = chars.chunks(COLS).map(|c| c.iter().collect()).collect();
            if lines.len() <= free {
                for (i, l) in lines.iter().enumerate() {
                    text(px, x0, y - (lines.len() - 1 - i) * ROW_H, l, WARN);
                }
            } else {
                text(px, x0, y, &tail(&self.message, COLS), WARN);
            }
        }
        let hint = match self.page {
            Page::Main if self.waiting => "Arrows, Enter",
            Page::Main => "Arrows, Enter; Esc resumes. The machine is paused.",
            Page::Files(Pick::Bios) if self.waiting => {
                "Choose the system ROM (boot.rom). Enter: choose"
            }
            Page::Files(Pick::Genlock) if !self.all_files => {
                "PNG or 752x480 RGB24 video. Enter: choose  Tab: all"
            }
            Page::Files(Pick::Cf) if self.sel == 1 => "Left/Right: size  Enter: make it  Esc: back",
            Page::Files(_) if self.all_files => "Enter: choose  Tab: known types only  Esc: back",
            Page::Files(_) => "Enter: choose  Tab: show all files  Esc: back",
            Page::Display => "Left/Right: change  Esc: back. Machine is running.",
            _ => "Left/Right: change  Enter: open  Esc: back",
        };
        text(px, x0, y + 22, &head(hint, COLS), HINT);
    }
}

/// What needs a restart to change: the BIOS looks for the RS-232 module
/// at power-on, but not for what is plugged into it.
fn hardware(a: &Args) -> Vec<String> {
    let mut v = settings::machine_options(a);
    if a.rs232.is_some() {
        v.push("--rs232".into());
    }
    v
}

fn name_of(p: &Path) -> String {
    let s = p.to_string_lossy();
    let (first, more) = match s.split_once(',') {
        Some((f, _)) if !p.exists() => (f, ",..."),
        _ => (&*s, ""),
    };
    let n = Path::new(first)
        .file_name()
        .map_or(first.into(), |n| n.to_string_lossy());
    format!("{n}{more}")
}

/// As `step`, for values without an order.
fn step_at<T: Copy + PartialEq>(all: &[T], cur: T, dir: i32, wrap: bool) -> T {
    let at = all.iter().position(|v| *v == cur).unwrap_or(0);
    let order: Vec<usize> = (0..all.len()).collect();
    all[step(&order, at, dir, wrap)]
}

/// The neighbour of `cur` in `all` (the nearest end if it isn't listed).
fn step<T: Copy + PartialOrd>(all: &[T], cur: T, dir: i32, wrap: bool) -> T {
    let n = all.len() as i32;
    let at = match all.iter().position(|v| *v == cur) {
        Some(i) => i as i32 + dir,
        // Between two steps: go to the one on that side.
        None => {
            let above = all.iter().filter(|v| **v < cur).count() as i32;
            if dir > 0 {
                above
            } else {
                above - 1
            }
        }
    };
    let at = if wrap {
        at.rem_euclid(n)
    } else {
        at.clamp(0, n - 1)
    };
    all[at as usize]
}

/// The start of `s`, at most `n` characters.
fn head(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.into();
    }
    let mut t: String = s.chars().take(n.saturating_sub(3)).collect();
    t.push_str("...");
    t
}

/// The end of `s` (for paths), at most `n` characters.
fn tail(s: &str, n: usize) -> String {
    let len = s.chars().count();
    if len <= n {
        return s.into();
    }
    let keep = n.saturating_sub(3);
    format!("...{}", s.chars().skip(len - keep).collect::<String>())
}

fn fill(px: &mut [u32], x: usize, y: usize, w: usize, h: usize, c: u32) {
    for y in y..(y + h).min(V_VIS) {
        px[y * H_VIS + x..y * H_VIS + (x + w).min(H_VIS)].fill(c);
    }
}

/// A character's five columns, bit 0 at the top.
pub fn glyph(ch: char) -> &'static [u8; 5] {
    &FONT[(ch as usize)
        .checked_sub(0x20)
        .filter(|i| *i < FONT.len())
        .unwrap_or('?' as usize - 0x20)]
}

/// Draw `s` with the 5x7 font at double size (12 pixels per character).
fn text(px: &mut [u32], x: usize, y: usize, s: &str, c: u32) {
    for (n, ch) in s.chars().enumerate() {
        for (col, bits) in glyph(ch).iter().enumerate() {
            for row in (0..8).filter(|r| bits >> r & 1 != 0) {
                let gx = x + n * CHAR_W + col * 2;
                if gx + 2 <= H_VIS {
                    fill(px, gx, y + row * 2, 2, 2, c);
                }
            }
        }
    }
}

/// 5x7 font for 0x20-0x7E: five columns each, bit 0 at the top (bit 7 is
/// the descender row).
#[rustfmt::skip]
static FONT: [[u8; 5]; 95] = [
    [0x00,0x00,0x00,0x00,0x00], [0x00,0x00,0x5F,0x00,0x00], [0x00,0x07,0x00,0x07,0x00], [0x14,0x7F,0x14,0x7F,0x14],
    [0x24,0x2A,0x7F,0x2A,0x12], [0x23,0x13,0x08,0x64,0x62], [0x36,0x49,0x56,0x20,0x50], [0x00,0x04,0x03,0x00,0x00],
    [0x00,0x1C,0x22,0x41,0x00], [0x00,0x41,0x22,0x1C,0x00], [0x2A,0x1C,0x7F,0x1C,0x2A], [0x08,0x08,0x3E,0x08,0x08],
    [0x00,0x80,0x70,0x30,0x00], [0x08,0x08,0x08,0x08,0x08], [0x00,0x00,0x60,0x60,0x00], [0x20,0x10,0x08,0x04,0x02],
    [0x3E,0x51,0x49,0x45,0x3E], [0x00,0x42,0x7F,0x40,0x00], [0x72,0x49,0x49,0x49,0x46], [0x21,0x41,0x49,0x4D,0x33],
    [0x18,0x14,0x12,0x7F,0x10], [0x27,0x45,0x45,0x45,0x39], [0x3C,0x4A,0x49,0x49,0x31], [0x41,0x21,0x11,0x09,0x07],
    [0x36,0x49,0x49,0x49,0x36], [0x46,0x49,0x49,0x29,0x1E], [0x00,0x00,0x36,0x36,0x00], [0x00,0x80,0x76,0x36,0x00],
    [0x00,0x08,0x14,0x22,0x41], [0x14,0x14,0x14,0x14,0x14], [0x00,0x41,0x22,0x14,0x08], [0x02,0x01,0x59,0x09,0x06],
    [0x3E,0x41,0x5D,0x59,0x4E], [0x7C,0x12,0x11,0x12,0x7C], [0x7F,0x49,0x49,0x49,0x36], [0x3E,0x41,0x41,0x41,0x22],
    [0x7F,0x41,0x41,0x41,0x3E], [0x7F,0x49,0x49,0x49,0x41], [0x7F,0x09,0x09,0x09,0x01], [0x3E,0x41,0x41,0x51,0x73],
    [0x7F,0x08,0x08,0x08,0x7F], [0x00,0x41,0x7F,0x41,0x00], [0x20,0x40,0x41,0x3F,0x01], [0x7F,0x08,0x14,0x22,0x41],
    [0x7F,0x40,0x40,0x40,0x40], [0x7F,0x02,0x1C,0x02,0x7F], [0x7F,0x04,0x08,0x10,0x7F], [0x3E,0x41,0x41,0x41,0x3E],
    [0x7F,0x09,0x09,0x09,0x06], [0x3E,0x41,0x51,0x21,0x5E], [0x7F,0x09,0x19,0x29,0x46], [0x26,0x49,0x49,0x49,0x32],
    [0x01,0x01,0x7F,0x01,0x01], [0x3F,0x40,0x40,0x40,0x3F], [0x1F,0x20,0x40,0x20,0x1F], [0x3F,0x40,0x38,0x40,0x3F],
    [0x63,0x14,0x08,0x14,0x63], [0x03,0x04,0x78,0x04,0x03], [0x61,0x51,0x49,0x45,0x43], [0x00,0x7F,0x41,0x41,0x00],
    [0x02,0x04,0x08,0x10,0x20], [0x00,0x41,0x41,0x7F,0x00], [0x04,0x02,0x01,0x02,0x04], [0x40,0x40,0x40,0x40,0x40],
    [0x00,0x01,0x02,0x04,0x00], [0x20,0x54,0x54,0x54,0x78], [0x7F,0x48,0x44,0x44,0x38], [0x38,0x44,0x44,0x44,0x28],
    [0x38,0x44,0x44,0x48,0x7F], [0x38,0x54,0x54,0x54,0x18], [0x00,0x08,0x7E,0x09,0x02], [0x18,0xA4,0xA4,0xA4,0x7C],
    [0x7F,0x08,0x04,0x04,0x78], [0x00,0x44,0x7D,0x40,0x00], [0x40,0x80,0x84,0x7D,0x00], [0x7F,0x10,0x28,0x44,0x00],
    [0x00,0x41,0x7F,0x40,0x00], [0x7C,0x04,0x78,0x04,0x78], [0x7C,0x08,0x04,0x04,0x78], [0x38,0x44,0x44,0x44,0x38],
    [0xFC,0x24,0x24,0x24,0x18], [0x18,0x24,0x24,0x24,0xFC], [0x7C,0x08,0x04,0x04,0x08], [0x48,0x54,0x54,0x54,0x24],
    [0x04,0x04,0x3F,0x44,0x24], [0x3C,0x40,0x40,0x20,0x7C], [0x1C,0x20,0x40,0x20,0x1C], [0x3C,0x40,0x30,0x40,0x3C],
    [0x44,0x28,0x10,0x28,0x44], [0x1C,0xA0,0xA0,0xA0,0x7C], [0x44,0x64,0x54,0x4C,0x44], [0x00,0x08,0x36,0x41,0x00],
    [0x00,0x00,0x7F,0x00,0x00], [0x00,0x41,0x36,0x08,0x00], [0x02,0x01,0x02,0x04,0x02],
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_args;

    fn menu(opts: &[&str]) -> Menu {
        let mut v = vec!["--bios".to_string(), "/roms/boot.rom".into()];
        v.extend(opts.iter().map(|s| s.to_string()));
        let mut m = Menu::new(&parse_args(v).unwrap(), true);
        m.show();
        m
    }

    /// Select the row whose label starts with `label`, with the arrow keys.
    fn go(m: &mut Menu, label: &str) {
        for _ in 0..m.rows().len() {
            if m.rows()[m.sel].label.trim_start().starts_with(label) {
                return;
            }
            m.key(Key::Down);
        }
        panic!("no row {label}");
    }

    fn value(m: &Menu, label: &str) -> String {
        let rows = m.rows();
        let r = rows.iter().find(|r| r.label.trim_start() == label);
        r.unwrap_or_else(|| panic!("no row {label}")).value.clone()
    }

    #[test]
    fn values_step_and_pages_nest() {
        let mut m = menu(&[]);
        assert!(m.pauses());
        go(&mut m, "Display");
        assert!(matches!(m.key(Key::Enter), Action::None));
        assert!(!m.pauses(), "volume must be audible while set");
        go(&mut m, "Volume");
        assert!(matches!(m.key(Key::Right), Action::Live));
        assert_eq!(value(&m, "Volume"), "100%"); // stops at the end
        m.key(Key::Left);
        assert_eq!(value(&m, "Volume"), "90%");
        m.key(Key::Enter);
        m.key(Key::Enter);
        assert_eq!(value(&m, "Volume"), "off"); // Enter goes round
        m.key(Key::Back);
        assert_eq!(m.page, Page::Main);
        assert!(m.rows()[m.sel].label.starts_with("Display"));
        assert!(matches!(m.key(Key::Back), Action::Close));
        assert!(!m.open);
        // A value between two steps goes to the neighbour on that side.
        assert_eq!(step(&[0, 10, 20], 15, 1, false), 20);
        assert_eq!(step(&[0, 10, 20], 15, -1, false), 10);
    }

    #[test]
    fn machine_settings_wait_for_a_restart() {
        let mut m = menu(&["--ram", "384"]);
        go(&mut m, "Machine");
        m.key(Key::Enter);
        assert_eq!(value(&m, "Memory"), "384 KB");
        assert!(!m.rows().iter().any(|r| r.item == Item::Restart));
        go(&mut m, "Stereo");
        assert!(matches!(m.key(Key::Enter), Action::None));
        go(&mut m, "Restart");
        assert!(matches!(m.key(Key::Enter), Action::Restart));
        m.restarted();
        assert!(!m.rows().iter().any(|r| r.item == Item::Restart));
    }

    #[test]
    fn card_keeps_out_of_other_modules_slots() {
        let mut m = menu(&["--stereo", "--cf-chs", "612,4,17", "--cf", "/a.img"]);
        m.go(Page::Machine, 0);
        assert_eq!(value(&m, "CompactFlash card"), "a.img");
        go(&mut m, "In rear slot");
        // Slot 0 has the stereo module.
        let slots: Vec<u8> = (0..6)
            .map(|_| {
                m.key(Key::Enter);
                m.args.cf_slot
            })
            .collect();
        assert_eq!(slots, [5, 1, 2, 3, 4, 5]);
        assert!(m.pending());
        m.args.cf_slot = 3;
        go(&mut m, "Printer");
        m.key(Key::Enter);
        assert_eq!(m.args.cf_slot, CF_SLOT);
        assert!(m.message.contains("slot 4"));
        m.args.cf_slot = 2;
        m.put(Pick::Hd, Some("/c.hdv".into()));
        assert_eq!(m.args.cf_slot, CF_SLOT);
        // The same card keeps its geometry, another one has its own.
        m.put(Pick::Cf, Some("/a.img".into()));
        assert_eq!(m.args.cf_chs, Some((612, 4, 17)));
        m.go(Page::Files(Pick::Cf), 0);
        m.chosen(Some("/b.img".into()));
        assert!(m.args.cf_chs.is_none());
        assert_eq!(m.message, NEEDS_XTIDE);
        m.put(Pick::Cart(0), Some("/xub.bin".into()));
        assert!(!m.card_needs_cart());
        m.put(Pick::Cf, None);
        assert!(!settings::machine_options(&m.args).iter().any(|o| o.starts_with("--cf")));
    }

    #[test]
    fn blank_card_goes_into_the_slot() {
        let dir = std::env::temp_dir().join(format!("mindset-newcard-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut m = menu(&["--cf-chs", "612,4,17", "--cf", "/a.img"]);
        m.go(Page::Machine, 0);
        go(&mut m, "CompactFlash");
        m.key(Key::Enter);
        m.list(dir.clone(), Pick::Cf);
        go(&mut m, "New blank card");
        m.key(Key::Right);
        assert_eq!(value(&m, "New blank card here"), "16 MB"); // the largest
        for _ in 0..9 {
            m.key(Key::Left);
        }
        assert_eq!(value(&m, "New blank card here"), "1 MB");
        assert!(matches!(m.key(Key::Enter), Action::None));
        let made = dir.join("mindset-card.img");
        assert_eq!(m.args.cf.as_ref(), Some(&made));
        assert!(made.exists() && m.args.cf_chs.is_none() && m.pending());
        assert_eq!(m.page, Page::Machine);
        assert!(m.message.starts_with("Made mindset-card.img") && m.message.contains(NEEDS_XTIDE));
        // A folder that isn't there: the card in the slot stays.
        std::fs::remove_dir_all(&dir).unwrap();
        m.go(Page::Files(Pick::Cf), 1);
        m.key(Key::Enter);
        assert!(m.page == Page::Files(Pick::Cf) && !m.message.is_empty());
        assert_eq!(m.args.cf, Some(made));
    }

    #[test]
    fn rs232_cable_is_live_and_the_module_is_not() {
        let mut m = menu(&[]);
        m.go(Page::Serial, 0);
        assert_eq!(value(&m, "Connected to"), "not fitted");
        m.key(Key::Right);
        assert_eq!(m.args.rs232.as_deref(), Some("none"));
        assert!(m.rows().iter().any(|r| r.item == Item::Restart));
        m.key(Key::Left);
        assert!(!m.pending());
        m.key(Key::Right);
        m.restarted();
        // Fitted: the rest needs no restart.
        m.key(Key::Right);
        assert!(matches!(m.key(Key::Right), Action::Live));
        assert_eq!(m.args.rs232.as_deref(), Some("tcp:2323"));
        go(&mut m, "TCP port");
        assert!(matches!(m.key(Key::Right), Action::Live));
        assert_eq!(m.args.rs232.as_deref(), Some("tcp:2324"));
        go(&mut m, "Speed");
        m.key(Key::Left);
        assert_eq!(m.args.rs232_baud, 9375);
        assert!(!m.pending());
        // The port is remembered while another cable is in.
        go(&mut m, "Connected");
        m.key(Key::Left);
        assert_eq!(m.rows().len(), 1);
        m.key(Key::Right);
        assert_eq!(value(&m, "TCP port"), "2324");
        m.key(Key::Enter);
        assert!(m.args.rs232.is_none() && m.pending());
    }

    #[test]
    fn file_list_filters_and_chooses() {
        let dir = std::env::temp_dir().join(format!("mindset-menu-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        for f in ["a.imd", "Zork.IMG", "notes.txt", ".hidden.img"] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        let a = dir.join("a.imd");
        let mut m = menu(&["--floppy-a", a.to_str().unwrap()]);
        go(&mut m, "Floppy B");
        m.key(Key::Enter);
        let names = |m: &Menu| -> Vec<String> { m.rows().into_iter().map(|r| r.label).collect() };
        // B: is empty, so there is nothing to eject; opens beside A's image.
        assert_eq!(names(&m), ["../", "sub/", "a.imd", "Zork.IMG"]);
        m.key(Key::Tab);
        assert!(names(&m).contains(&"notes.txt".to_string()));
        m.key(Key::Tab);
        m.key(Key::Char('z'));
        match m.key(Key::Enter) {
            Action::Floppy(1, Some(p)) => assert_eq!(p, dir.join("Zork.IMG")),
            _ => panic!("no image chosen"),
        }
        // A: has one, selected in the list, and can be ejected.
        m.leave();
        go(&mut m, "Floppy A");
        m.key(Key::Enter);
        assert_eq!(m.rows()[m.sel].label, "a.imd");
        go(&mut m, "(eject)");
        assert!(matches!(m.key(Key::Enter), Action::Floppy(0, None)));
        // The same choice twice drops unsaved changes; moving asks again.
        assert!(!m.confirmed(0) && m.confirmed(0));
        assert!(!m.confirmed(0));
        m.key(Key::Down);
        assert!(!m.confirmed(0));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn clicks_hit_the_row_under_the_pointer() {
        let mut m = menu(&[]);
        let y = (LIST_Y + 4 * ROW_H + 5) as f32;
        // A pointer that just happens to be there selects nothing.
        m.pointer(100.0, y, false);
        assert_eq!(m.sel, 0);
        assert!(matches!(m.pointer(101.0, y, false), Action::None));
        assert_eq!(m.sel, 4);
        m.pointer(101.0, y, true);
        assert_eq!(m.page, Page::Display);
        // Outside the list: nothing.
        assert!(matches!(m.pointer(5.0, y, true), Action::None));
        assert_eq!(m.page, Page::Display);
    }

    #[test]
    fn first_start_asks_for_the_rom() {
        let a = parse_args(vec!["--stereo".into()]).unwrap();
        let mut m = Menu::new(&crate::blank(&a), true);
        m.problem(a, false, "Choose");
        assert_eq!(m.page, Page::Files(Pick::Bios));
        assert!(m.pauses());
        m.key(Key::Back);
        assert_eq!(m.rows()[0].item, Item::Restart);
        // There is nothing to go back to.
        assert!(matches!(m.key(Key::Back), Action::None));
        m.try_close();
        assert!(m.open);
        go(&mut m, "System ROM");
        m.key(Key::Enter);
        assert!(matches!(m.chosen(Some("/b.rom".into())), Action::Restart));
        m.restarted();
        m.try_close();
        assert!(!m.open && !m.pauses() && m.args.stereo);
    }

    /// Every page draws inside the picture; `MENU_PNG=<dir>` saves them.
    #[test]
    fn pages_draw() {
        let mut m = menu(&[
            "--floppy-a",
            "/disks/a very long folder name/a very long floppy image name with spaces.imd",
            "--cart1-lo",
            "/c/Mindset-HardDisk-Cart-LO-U3-27C64-A900.bin",
            "--hd-ram",
            "--cf",
            "/cards/mindset.img",
            "--rs232",
            "tcp:2323",
        ]);
        let pages = [
            Page::Main,
            Page::States,
            Page::Display,
            Page::Input,
            Page::Machine,
            Page::Serial,
            Page::Cart(0),
            Page::Files(Pick::Bios),
            Page::Files(Pick::Cf),
        ];
        for (n, p) in pages.into_iter().enumerate() {
            m.go(p, 1);
            if p == Page::Files(Pick::Bios) {
                m.all_files = true;
                m.list(
                    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src"),
                    Pick::Bios,
                );
            }
            if p == Page::Files(Pick::Cf) {
                m.list(PathBuf::from(env!("CARGO_MANIFEST_DIR")), Pick::Cf);
                m.sel = 1;
            }
            if p == Page::Machine {
                m.key(Key::Right);
            }
            let mut px = vec![0x00FF_FFFF; H_VIS * V_VIS];
            m.draw(&mut px);
            // Outside the panel the picture is only dimmed.
            assert!(px[..PANEL_Y * H_VIS].iter().all(|p| *p == 0x003F_3F3F));
            assert!(px.contains(&0x00E0_E4F0));
            if let Some(d) = std::env::var_os("MENU_PNG") {
                crate::save_png(&PathBuf::from(d).join(format!("page{n}.png")), &px).unwrap();
            }
        }
    }
}

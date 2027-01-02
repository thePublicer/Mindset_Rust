//! Real-time window (minifb): video, keyboard, frame pacing.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use mindset::fdc::Disk;
use mindset::keyboard::{keys as K, Key};
use mindset::timing::{TU_FRAME, TU_PER_SEC};
use mindset::vdp::{H_VIS, V_VIS};
use mindset::Machine;
use minifb::{Key as HK, KeyRepeat, MouseButton, MouseMode, Scale, Window, WindowOptions};

use crate::debug::{Act, DebugWindow, Page as DebugPage};
use crate::menu::{Action, Key as MenuKey, Menu, Pick};
use crate::menubar::{self, Bar, Cable, Cmd};
use crate::printer::Printer;
use crate::serial::TcpBridge;
use crate::states::{self, Saved};
use crate::video::{self, Video};
use crate::videoin::VideoIn;
use crate::Args;

fn map_key(k: HK) -> Option<Key> {
    Some(match k {
        HK::Key1 => K::N1,
        HK::Key2 => K::N2,
        HK::Key3 => K::N3,
        HK::Key4 => K::N4,
        HK::Key5 => K::N5,
        HK::Key6 => K::N6,
        HK::Key7 => K::N7,
        HK::Key8 => K::N8,
        HK::Key9 => K::N9,
        HK::Key0 => K::N0,
        HK::A => K::A,
        HK::B => K::B,
        HK::C => K::C,
        HK::D => K::D,
        HK::E => K::E,
        HK::F => K::F,
        HK::G => K::G,
        HK::H => K::H,
        HK::I => K::I,
        HK::J => K::J,
        HK::K => K::K,
        HK::L => K::L,
        HK::M => K::M,
        HK::N => K::N,
        HK::O => K::O,
        HK::P => K::P,
        HK::Q => K::Q,
        HK::R => K::R,
        HK::S => K::S,
        HK::T => K::T,
        HK::U => K::U,
        HK::V => K::V,
        HK::W => K::W,
        HK::X => K::X,
        HK::Y => K::Y,
        HK::Z => K::Z,
        HK::F1 => K::F1,
        HK::F2 => K::F2,
        HK::F3 => K::F3,
        HK::F4 => K::F4,
        HK::F5 => K::F5,
        HK::F6 => K::F6,
        HK::F7 => K::F7,
        HK::F8 => K::F8,
        HK::F9 => K::F9,
        HK::F10 => K::F10,
        HK::F11 => K::SYS_CONFIG,
        HK::F12 => K::RESET,
        HK::Escape => K::ESC,
        HK::Minus => K::MINUS,
        HK::Equal => K::EQUALS,
        HK::Backquote => K::GRAVE,
        HK::Backslash => K::BACKSLASH,
        HK::Insert => K::INSERT,
        HK::PageUp => K::PGUP,
        HK::PageDown => K::PGDN,
        HK::Tab => K::TAB,
        HK::LeftBracket => K::LBRACKET,
        HK::RightBracket => K::RBRACKET,
        HK::Backspace => K::BACKSPACE,
        HK::Delete => K::DELETE,
        HK::CapsLock => K::CAPS,
        HK::LeftCtrl | HK::RightCtrl => K::CTRL,
        HK::Semicolon => K::SEMICOLON,
        HK::Apostrophe => K::QUOTE,
        HK::Enter | HK::NumPadEnter => K::RETURN,
        HK::Home => K::HOME,
        HK::End => K::END,
        HK::Up => K::UP,
        HK::Down => K::DOWN,
        HK::Left => K::LEFT,
        HK::Right => K::RIGHT,
        HK::LeftAlt | HK::RightAlt => K::ALT,
        HK::LeftShift => K::LSHIFT,
        HK::RightShift => K::RSHIFT,
        HK::Comma => K::COMMA,
        HK::Period => K::PERIOD,
        HK::Slash => K::SLASH,
        HK::ScrollLock => K::SCROLL_LOCK,
        HK::Space => K::SPACE,
        HK::Pause => K::PAUSE,
        HK::LeftSuper => K::START,
        HK::RightSuper => K::BREAK,
        _ => return None,
    })
}

/// Screen pixels per mouse count. The Mindset mouse sends raw counts; PC Paintbrush
/// moves its cursor 2 pixels of this 752-pixel-wide picture per count, so this
/// keeps the guest cursor under the host pointer there.
const PX_PER_COUNT: f64 = 2.0;

/// Frames a lone -1 waits for more movement. The keyboard firmware still gets
/// every -1 through when they are further apart than this.
const HOLD_FRAMES: u32 = 4;

/// Keeps slow movement left and up from getting lost.
///
/// The keyboard firmware takes a scan for an idle joystick or an empty socket,
/// and drops it, when the two nibbles of every counter are equal and nothing
/// changed since the last scan (kbd_v3.0 at 247h-258h). A mouse that moves by -1
/// (FFh) scan after scan looks just like that. So send -1s in pairs: FEh is safe.
#[derive(Default)]
struct Pairs {
    held: (i32, i32),
    age: u32,
}

impl Pairs {
    /// One frame's counts in, the counts to give to the mouse out.
    fn step(&mut self, dx: i32, dy: i32) -> (i32, i32) {
        let sum = (self.held.0 + dx, self.held.1 + dy);
        if matches!(sum, (-1, 0) | (0, -1) | (-1, -1)) && self.age < HOLD_FRAMES {
            self.held = sum;
            self.age += 1;
            return (0, 0);
        }
        *self = Pairs::default();
        sum
    }
}

/// Host pointer -> Mindset mouse.
///
/// With pointer capture (macOS, Windows, X11): a click on the window captures the
/// pointer (that click is not passed on); the host cursor is hidden and put back
/// on the spot clicked every frame, so motion never runs out at a screen edge.
/// Ctrl+Shift+G or switching to another app releases it.
///
/// Without (no X display, other platforms): motion over the window becomes counts, the host
/// cursor is hidden there, and buttons are released when the pointer leaves.
struct HostMouse {
    capture: bool,
    captured: bool,
    /// Global position the pointer is warped back to while captured.
    anchor: (f64, f64),
    /// Swallow the left button until it is released (the capture click).
    swallow: bool,
    last: Option<(f64, f64)>,
    acc: (f64, f64),
    pairs: Pairs,
    /// Host units (points or pixels) per picture pixel: the window scale.
    scale: f64,
    cursor_shown: bool,
}

impl HostMouse {
    fn new(scale: f64) -> Self {
        HostMouse {
            capture: crate::pointer::supported(),
            captured: false,
            anchor: (0.0, 0.0),
            swallow: false,
            last: None,
            acc: (0.0, 0.0),
            pairs: Pairs::default(),
            scale,
            cursor_shown: true,
        }
    }

    fn title(&self) -> &'static str {
        match (self.capture, self.captured) {
            (false, _) => TITLE_HOVER,
            (_, false) => TITLE,
            (_, true) => TITLE_CAPTURED,
        }
    }

    fn show_cursor(&mut self, win: &mut Window, show: bool) {
        if show != self.cursor_shown {
            win.set_cursor_visibility(show);
            self.cursor_shown = show;
        }
    }

    /// Send host units of motion (picture pixels times `scale`). Call it every
    /// frame, also without motion.
    fn feed(&mut self, m: &mut Machine, dx: f64, dy: f64) {
        self.acc.0 += dx / (PX_PER_COUNT * self.scale);
        self.acc.1 += dy / (PX_PER_COUNT * self.scale);
        let (cx, cy) = (self.acc.0.trunc(), self.acc.1.trunc());
        self.acc.0 -= cx;
        self.acc.1 -= cy;
        let (dx, dy) = self.pairs.step(
            cx.clamp(-127.0, 127.0) as i32,
            cy.clamp(-127.0, 127.0) as i32,
        );
        m.board.mouse_motion(dx, dy);
    }

    fn release(&mut self, win: &mut Window, m: &mut Machine) {
        self.captured = false;
        self.last = None;
        self.acc = (0.0, 0.0);
        self.pairs = Pairs::default();
        m.board.keys.mouse_left = false;
        m.board.keys.mouse_right = false;
        self.show_cursor(win, true);
        win.set_title(TITLE);
    }

    fn grab(&mut self, win: &mut Window) -> bool {
        let Some(p) = crate::pointer::cursor() else {
            return false;
        };
        self.captured = true;
        self.anchor = p;
        self.acc = (0.0, 0.0);
        self.pairs = Pairs::default();
        self.show_cursor(win, false);
        win.set_title(TITLE_CAPTURED);
        true
    }

    fn poll(&mut self, win: &mut Window, m: &mut Machine, release_keys: bool) {
        if !self.capture {
            return self.poll_hover(win, m);
        }
        let left = win.get_mouse_down(MouseButton::Left);
        if self.captured {
            if release_keys || !crate::pointer::focused(win) {
                return self.release(win, m);
            }
            if let Some((x, y)) = crate::pointer::cursor() {
                let (dx, dy) = (x - self.anchor.0, y - self.anchor.1);
                if dx != 0.0 || dy != 0.0 {
                    crate::pointer::warp(self.anchor.0, self.anchor.1);
                    // The warp lands to the nearest device pixel: measure
                    // from where it really went, or the error adds up.
                    if let Some(p) = crate::pointer::cursor() {
                        self.anchor = p;
                    }
                }
                self.feed(m, dx, dy);
            }
            if !left {
                self.swallow = false;
            }
            m.board.keys.mouse_left = left && !self.swallow;
            m.board.keys.mouse_right = win.get_mouse_down(MouseButton::Right);
        } else if left
            && win.get_mouse_pos(MouseMode::Discard).is_some()
            && crate::pointer::focused(win)
            && self.grab(win)
        {
            self.swallow = true;
        }
    }

    fn poll_hover(&mut self, win: &mut Window, m: &mut Machine) {
        let Some((x, y)) = win.get_mouse_pos(MouseMode::Discard) else {
            self.last = None;
            self.acc = (0.0, 0.0);
            self.pairs = Pairs::default();
            m.board.keys.mouse_left = false;
            m.board.keys.mouse_right = false;
            return;
        };
        self.show_cursor(win, false);
        let (x, y) = (x as f64 * self.scale, y as f64 * self.scale);
        if let Some((lx, ly)) = self.last {
            self.feed(m, x - lx, y - ly);
        }
        self.last = Some((x, y));
        m.board.keys.mouse_left = win.get_mouse_down(MouseButton::Left);
        m.board.keys.mouse_right = win.get_mouse_down(MouseButton::Right);
    }
}

/// Keep macOS from throttling the emulator while its window is in the
/// background or hidden: App Nap and timer coalescing slow its timers, and a
/// background app's thread can be scheduled at lower priority, which showed
/// up as emulated frames taking 16-28 ms instead of ~2 and as sound dropouts.
#[cfg(target_os = "macos")]
fn keep_responsive() {
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    // NSActivityUserInitiated | NSActivityLatencyCritical
    const OPTIONS: u64 = 0x00FF_FFFF | 0xFF_0000_0000;
    let (Some(pi_cls), Some(str_cls)) =
        (AnyClass::get(c"NSProcessInfo"), AnyClass::get(c"NSString"))
    else {
        return;
    };
    // SAFETY: Foundation class methods with their documented signatures; the
    // returned activity token is retained for the life of the process.
    unsafe {
        let pi: *mut AnyObject = msg_send![pi_cls, processInfo];
        let reason: *mut AnyObject =
            msg_send![str_cls, stringWithUTF8String: c"Real-time emulation".as_ptr()];
        if pi.is_null() || reason.is_null() {
            return;
        }
        let token: *mut AnyObject =
            msg_send![pi, beginActivityWithOptions: OPTIONS, reason: reason];
        if let Some(t) = Retained::retain(token) {
            std::mem::forget(t);
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn keep_responsive() {}

/// Run the calling thread ahead of ordinary ones. A frame takes ~3 ms of its
/// 16.7, but at normal priority other programs held the emulation thread up
/// for 30-140 ms now and then, in the middle of a frame or by waking it late.
/// macOS: a real-time thread, as for audio (one that uses more than it asks
/// for goes back to normal priority, so it can't lock up the system).
#[cfg(target_os = "macos")]
fn raise_priority() {
    #[repr(C)]
    struct Timebase {
        numer: u32,
        denom: u32,
    }
    /// `thread_time_constraint_policy`, in Mach time units.
    #[repr(C)]
    struct TimeConstraint {
        period: u32,
        computation: u32,
        constraint: u32,
        preemptible: i32,
    }
    const THREAD_TIME_CONSTRAINT_POLICY: u32 = 2;
    extern "C" {
        fn mach_timebase_info(info: *mut Timebase) -> i32;
        fn pthread_self() -> *mut std::ffi::c_void;
        fn pthread_mach_thread_np(thread: *mut std::ffi::c_void) -> u32;
        fn thread_policy_set(
            thread: u32,
            flavor: u32,
            policy: *const TimeConstraint,
            count: u32,
        ) -> i32;
    }
    // SAFETY: libSystem calls with their documented signatures, on the
    // calling thread; `count` is the policy's size in 32-bit words.
    let err = unsafe {
        let mut tb = Timebase { numer: 0, denom: 0 };
        if mach_timebase_info(&mut tb) != 0 || tb.numer == 0 {
            return;
        }
        let ms = |ms: u64| (ms * 1_000_000 * tb.denom as u64 / tb.numer as u64) as u32;
        let policy = TimeConstraint {
            period: ms(16),
            computation: ms(6),
            constraint: ms(12),
            preemptible: 1,
        };
        thread_policy_set(
            pthread_mach_thread_np(pthread_self()),
            THREAD_TIME_CONSTRAINT_POLICY,
            &policy,
            4,
        )
    };
    if err != 0 {
        eprintln!("emulation thread stays at normal priority (error {err})");
    }
}

#[cfg(windows)]
fn raise_priority() {
    const THREAD_PRIORITY_HIGHEST: i32 = 2;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThread() -> *mut std::ffi::c_void;
        fn SetThreadPriority(thread: *mut std::ffi::c_void, priority: i32) -> i32;
    }
    // SAFETY: kernel32 calls with their documented signatures, on the
    // calling thread.
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
    }
}

/// Linux needs a privilege for this.
#[cfg(not(any(target_os = "macos", windows)))]
fn raise_priority() {}

const TITLE: &str = "Mindset — right-click or Ctrl+Shift+M: menu, click: capture mouse";
const TITLE_HOVER: &str = "Mindset — Ctrl+Shift+M: menu";
const TITLE_CAPTURED: &str =
    "Mindset — mouse captured: Ctrl+Shift+G releases it, Ctrl+Shift+M: menu";

/// Open the window at `scale` (1, 2 or 4) and return it with its pixels
/// per picture pixel.
fn open_window(scale: usize) -> Result<(Window, f64), String> {
    let (scale, factor) = match scale {
        0 | 1 => (Scale::X1, 1.0),
        2 => (Scale::X2, 2.0),
        _ => (Scale::X4, 4.0),
    };
    let win = Window::new(
        if crate::pointer::supported() {
            TITLE
        } else {
            TITLE_HOVER
        },
        H_VIS,
        V_VIS,
        WindowOptions {
            scale,
            ..WindowOptions::default()
        },
    )
    .map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    ignore_early_keys(&win);
    Ok((win, factor))
}

/// minifb installs its key handler after a window's first update, but passes
/// modifier keys to it without a check: letting go of Command (as in Cmd+2)
/// before then calls a null pointer. Give the new window a handler until
/// minifb sets its own.
#[cfg(target_os = "macos")]
pub fn ignore_early_keys(win: &Window) {
    use std::ffi::c_void;
    extern "C" fn key(_data: *mut c_void, _key: i32, _state: i32) {}
    extern "C" fn char(_data: *mut c_void, _char: u32) {}
    // In minifb's MacMiniFB.m.
    extern "C" {
        fn mfb_set_key_callback(
            window: *mut c_void,
            data: *mut c_void,
            key: extern "C" fn(*mut c_void, i32, i32),
            char: extern "C" fn(*mut c_void, u32),
        );
    }
    // SAFETY: a live window; the handlers don't use their data pointer.
    unsafe { mfb_set_key_callback(win.get_window_handle(), std::ptr::null_mut(), key, char) }
}

/// A host key as menu input.
pub fn menu_key(k: HK) -> Option<MenuKey> {
    Some(match k {
        HK::Up => MenuKey::Up,
        HK::Down => MenuKey::Down,
        HK::Left => MenuKey::Left,
        HK::Right => MenuKey::Right,
        HK::Enter | HK::NumPadEnter => MenuKey::Enter,
        HK::Escape | HK::Backspace => MenuKey::Back,
        HK::PageUp => MenuKey::PageUp,
        HK::PageDown => MenuKey::PageDown,
        HK::Tab => MenuKey::Tab,
        k => {
            let (a, d) = (HK::A as u8, HK::Key0 as u8);
            let n = k as u8;
            let c = if (a..=HK::Z as u8).contains(&n) {
                b'a' + n - a
            } else if (d..=HK::Key9 as u8).contains(&n) {
                b'0' + n - d
            } else {
                return None;
            };
            MenuKey::Char(c as char)
        }
    })
}

/// What a file dialog asks for.
/// How to make a new card start, for the menu bar's message.
const ADD_DOS: &str = "\
Add it from your own MS-DOS floppy. Put the floppy in drive A, restart the \
Mindset, and press A while the cartridge looks for drives. Then type these \
lines:

A:
SYS C:
COPY COMMAND.COM C:

From then on the Mindset starts from the card.";

fn prompt(p: Pick) -> &'static str {
    match p {
        Pick::Floppy(0) => "Choose a floppy image for drive A",
        Pick::Floppy(_) => "Choose a floppy image for drive B",
        Pick::Genlock => "Choose a picture or 752x480 RGB24 video for genlock",
        Pick::Bios => "Choose the Mindset's system ROM",
        Pick::Hd => "Choose a hard disk image",
        Pick::Cf => "Choose a CompactFlash card image",
        Pick::Cart(_) => "Choose a cartridge ROM",
        Pick::CartLo(_) => "Choose the cartridge's even (LO) EPROM",
        Pick::CartHi(_) => "Choose the cartridge's odd (HI) EPROM",
    }
}

/// Carry out a menu bar command on the edited options; file dialogs and
/// messages are the caller's.
fn command(menu: &mut Menu, cmd: Cmd) -> Action {
    let a = &mut menu.args;
    match cmd {
        Cmd::Clear(p) => return menu.put(p, None),
        Cmd::Toggle(i) => return menu.change(i, 1, true),
        Cmd::Scale(n) => a.scale = n,
        Cmd::Volume(v) => a.volume = v,
        Cmd::Beeper(hz) => a.beeper_hz = hz,
        Cmd::Baud(b) => a.rs232_baud = b,
        Cmd::Ram(kb) => {
            a.ram_kb = kb;
            return Action::None;
        }
        Cmd::HdType(t) => {
            a.hd_type = t;
            return Action::None;
        }
        Cmd::CfSlot(s) => {
            a.cf_slot = s;
            return Action::None;
        }
        Cmd::Cable(c) => {
            let tcp = menu.tcp_port();
            menu.args.rs232 = match c {
                Cable::NotFitted => None,
                Cable::Nothing => Some("none".into()),
                Cable::Loopback => Some("loopback".into()),
                Cable::Tcp => Some(format!("tcp:{tcp}")),
            };
            menu.make_room();
        }
        Cmd::Reset => return Action::Reset,
        Cmd::Restart => return Action::Restart,
        Cmd::Screenshot => return Action::Screenshot,
        Cmd::EjectPage => return Action::EjectPage,
        Cmd::SaveState(i) => return Action::SaveState(i),
        Cmd::LoadState(i) => return Action::LoadState(i),
        Cmd::UndoLoad => return Action::UndoLoad,
        Cmd::Record => return Action::Record,
        Cmd::Save => return Action::Save,
        Cmd::Quit => return Action::Quit,
        Cmd::Pick(_)
        | Cmd::NewCard(_)
        | Cmd::Pause
        | Cmd::Settings
        | Cmd::Keys
        | Cmd::Debug(_)
        | Cmd::Dump => return Action::None,
    }
    Action::Live
}

/// Put another image (or nothing) in a floppy drive, writing the old one
/// back first if asked to.
fn change_floppy(
    m: &mut Machine,
    args: &mut Args,
    menu: &mut Menu,
    drive: usize,
    path: Option<PathBuf>,
) -> Result<(), String> {
    // Load first: a bad image must not cost the disk that is in now.
    let mut new = match &path {
        Some(p) => {
            let len = std::fs::metadata(p).map_err(|e| e.to_string())?.len();
            let d = crate::load_floppy(drive, p)?;
            // Raw images have no header: go by the size.
            if !d.imd && (!(160 * 1024..=1440 * 1024).contains(&len) || len % 512 != 0) {
                return Err("Not a floppy image (160 KB to 1.44 MB, or .imd).".into());
            }
            Some(d)
        }
        None => None,
    };
    if let (Some(old), Some(p)) = (&mut m.board.fdc.drives[drive], &args.floppy[drive]) {
        if old.dirty {
            if args.save_disks && !old.imd {
                crate::save_floppy(p, old)?;
                // The new image may be the one just written.
                if let Some(p) = &path {
                    new = Some(Disk::load(p).map_err(|e| e.to_string())?);
                }
            } else if !menu.confirmed(drive) {
                return Err("Changes on this disk aren't saved. Again to drop them.".into());
            }
        }
    }
    m.board.fdc.drives[drive] = new;
    args.floppy[drive] = path.clone();
    menu.args.floppy[drive] = path;
    Ok(())
}

/// Change what is plugged into the RS-232 module, if one is fitted and stays.
fn change_cable(
    m: &mut Machine,
    args: &mut Args,
    menu: &mut Menu,
    bridge: &mut Option<TcpBridge>,
) -> Result<(), String> {
    let new = &menu.args;
    let same = new.rs232 == args.rs232 && new.rs232_baud == args.rs232_baud;
    if same || new.rs232.is_none() || !m.board.rs232.enabled {
        return Ok(());
    }
    if let Err(e) = TcpBridge::update(bridge, new) {
        menu.keep_cable(args);
        return Err(e);
    }
    args.rs232 = new.rs232.clone();
    args.rs232_baud = new.rs232_baud;
    crate::serial::plug(&mut m.board.rs232, args)
}

/// Swap in a machine built from the menu's settings. Floppies stay in their
/// drives; on an error the old machine keeps running.
fn restart(
    m: &mut Machine,
    args: &mut Args,
    menu: &mut Menu,
    bridge: &mut Option<TcpBridge>,
) -> Result<(), String> {
    // The new machine reads the same hard disk and NVRAM files.
    crate::save_machine(args, m)?;
    let mut new = crate::build(&menu.args)?;
    TcpBridge::update(bridge, &menu.args)?;
    new.board.audio.set_rate(m.board.audio.rate());
    new.board.fdc.drives = std::mem::take(&mut m.board.fdc.drives);
    if menu.args.nvram.is_none() {
        let nv = m.board.sys_nvram_snapshot();
        new.board.sys_nvram = if nv.iter().any(|b| *b != 0) {
            Some(nv)
        } else {
            m.board.sys_nvram // before the BIOS set it up
        };
    }
    for (i, c) in menu.args.cart.iter().enumerate() {
        let old = &m.board.carts[i];
        let cart = &mut new.board.carts[i];
        if c.nvram_file.is_none() && cart.rom_loaded == old.rom_loaded {
            if let (true, Some(nv)) = (cart.nvram_en, old.nvram()) {
                cart.load_nvram(nv);
            }
        }
    }
    *m = new;
    // The drives hold what they held, whatever was asked for at startup.
    menu.args.floppy = args.floppy.clone();
    menu.args.genlock = args.genlock.clone();
    *args = menu.args.clone();
    menu.restarted();
    Ok(())
}

/// Load the state in a slot, or with `None` undo that.
fn load_state(
    m: &mut Machine,
    args: &mut Args,
    menu: &mut Menu,
    undo: &mut Option<Saved>,
    slot: Option<usize>,
) -> Result<String, String> {
    let said = match slot {
        Some(i) => {
            let s = Saved::read(&states::slot(i))?;
            *undo = Some(s.load(m, args)?);
            format!("Loaded state {}", i + 1)
        }
        None => {
            let s = undo.as_ref().ok_or("There is no load to undo.")?;
            s.undo(m, args)?;
            *undo = None;
            "Back to before the load".into()
        }
    };
    menu.can_undo = undo.is_some();
    menu.args.floppy = args.floppy.clone();
    menu.forget_confirm();
    // Keys and buttons are as the host has them, not as they were then.
    let k = &mut m.board.keys;
    k.release_all();
    k.mouse_left = false;
    k.mouse_right = false;
    k.joystick = 0;
    Ok(said)
}

/// Start a video, or finish the one that runs.
fn record(m: &mut Machine, video: &Mutex<Option<Video>>) -> Result<String, String> {
    let running = video.lock().unwrap().take();
    if let Some(v) = running {
        return v.finish().map(|p| {
            eprintln!("saved {}", p.display());
            format!("Saved {}", p.display())
        });
    }
    // Without sound output nothing has asked for samples yet.
    if m.board.audio.rate() == 0 {
        m.board.audio.set_rate(48_000);
    }
    let v = Video::start(&video::new_path(), m.board.audio.rate())?;
    let said = format!("Recording {}", v.path.display());
    *video.lock().unwrap() = Some(v);
    Ok(said)
}

/// Save the machine's memory and state in a new folder (see `picture_dir`).
fn dump(m: &Machine) -> Result<String, String> {
    let name = chrono::Local::now()
        .format("mindset-debug-%Y%m%d-%H%M%S")
        .to_string();
    let dir = crate::settings::picture_dir().join(name);
    crate::dump(&dir, m)?;
    Ok(format!("Saved {}", dir.display()))
}

/// Save the picture as a new PNG (see `picture_dir`).
fn screenshot(frame: &[u32]) -> Result<String, String> {
    let name = chrono::Local::now()
        .format("mindset-%Y%m%d-%H%M%S.png")
        .to_string();
    let path = crate::settings::picture_dir().join(name);
    crate::save_png(&path, frame).map_err(|e| format!("{}: {e}", path.display()))?;
    eprintln!("saved {}", path.display());
    Ok(format!("Saved {}", path.display()))
}

#[allow(clippy::too_many_arguments)]
pub fn run(
    m: &mut Machine,
    args: &mut Args,
    wanted: Args,
    problem: Option<String>,
    bridge: &mut Option<TcpBridge>,
    printer: &mut Option<Printer>,
    video_in: Option<VideoIn>,
    #[cfg(feature = "audio")] sound: Option<&crate::sound::SoundOut>,
    wav: &mut Option<crate::wav::WavWriter>,
    video: Option<Video>,
) -> Result<(), String> {
    let (mut win, factor) = open_window(args.scale)?;
    let (frames, mouse_grab) = (args.frames, args.mouse_grab);
    let mut mouse = HostMouse::new(factor);
    keep_responsive();
    crate::pointer::catch_quit();
    #[cfg(not(feature = "gamepad"))]
    let _ = args.pad_log;

    #[cfg(feature = "gamepad")]
    let mut pads = match crate::gamepad::Gamepads::open() {
        Ok(p) => Some(p),
        Err(e) => {
            eprintln!("gamepad support disabled: {e}");
            None
        }
    };

    // The machine runs on its own thread, paced by the sound card (or a
    // steady clock), and this thread only handles input and the picture.
    // AppKit can stall the main thread for tens of ms (the gamepad poll runs
    // the main run loop), which on one thread slowed the machine and starved
    // the sound.
    let shared = Mutex::new(m);
    let frame_no = AtomicU64::new(0);
    let stop = AtomicBool::new(false);
    let done = AtomicBool::new(false);
    #[cfg(feature = "audio")]
    let sink = sound.map(|s| s.sink());
    #[cfg(not(feature = "audio"))]
    let sink: Option<()> = None;
    #[cfg(feature = "audio")]
    if let Some(s) = sound {
        s.set_volume(args.volume);
    }
    let mut menu = Menu::new(args, sink.is_some());
    if let Some(why) = problem {
        let running = args.bios.is_some() || args.rom_dir.is_some();
        menu.problem(wanted, running, &why);
    } else if args.menu {
        menu.show();
    }
    let paused = AtomicBool::new(menu.pauses());
    // A genlock source chosen in the menu, on its way to the machine's thread.
    let new_video: Mutex<Option<Option<VideoIn>>> = Mutex::new(None);
    let video = Mutex::new(video);
    let mut shown = vec![0u32; H_VIS * V_VIS];
    let mut overlay = shown.clone();
    std::thread::scope(|sc| -> Result<(), String> {
        let emu = sc.spawn(|| {
            raise_priority();
            let r = emulate(
                &shared, &frame_no, &stop, &paused, frames, sink, video_in, &new_video, wav, &video,
            );
            done.store(true, Ordering::Release);
            r
        });
        // Keys the Mindset sees as held, and keys it must not see until
        // they are released (they were pressed for the menu).
        let mut held: Vec<HK> = Vec::new();
        let mut blocked: Vec<HK> = Vec::new();
        let mut menu_chord = false;
        let mut presses = crate::pointer::Presses::new();
        // The click that closed the menu must not capture the mouse: it can
        // be counted a moment before minifb shows the button as down.
        let mut mouse_from: Option<Instant> = None;
        let mut quit = false;
        let mut script = args.menu_keys.clone().into_bytes().into_iter();
        let mut script_at = Instant::now();
        let mut last_shown = 0;
        let mut first = true;
        let mut bar = Bar::new();
        let mut screen = crate::screen::Screen::default();
        // The menu bar's Pause.
        let mut pause = false;
        // Something for the bar's user to answer, once the machine is free.
        let mut retry: Option<Action> = None;
        let mut asked_restart = false;
        let mut notice: Option<Instant> = None;
        let mut debug: Option<DebugWindow> = None;
        let mut open_debug = args.debug.then_some(DebugPage::Memory);
        let mut debug_chord = false;
        // Ctrl+Shift+S, L or V is down; what the last loaded state replaced.
        let mut quick_chord = false;
        let mut undo: Option<Saved> = None;
        while !quit
            && !crate::pointer::quit_requested()
            && win.is_open()
            && !done.load(Ordering::Acquire)
        {
            // The menu bar. Its dialogs block this thread, so the machine
            // waits and lets go of all keys: minifb misses their release.
            let mut actions = Vec::new();
            actions.extend(retry.take());
            let chosen = bar.poll(&mut win);
            if let Some(cmd) = chosen {
                mouse.release(&mut win, &mut shared.lock().unwrap());
                match cmd {
                    Cmd::Pick(p) => {
                        paused.store(true, Ordering::Release);
                        let dir = menu.folder(p).0;
                        let file = menubar::open_file(&mut win, prompt(p), &dir, p.extensions());
                        actions.extend(file.map(|f| menu.put(p, Some(f))));
                    }
                    Cmd::NewCard(mb) => {
                        paused.store(true, Ordering::Release);
                        let what = format!("Save the blank {mb} MB CompactFlash card as");
                        let name = crate::card::free_name(&menu.folder(Pick::Cf).0);
                        if let Some(f) = menubar::save_file(&mut win, &what, &name) {
                            match crate::card::create(&f, mb) {
                                Ok(()) => {
                                    actions.push(menu.put(Pick::Cf, Some(f)));
                                    menubar::alert(&mut win, "The card has no DOS yet", ADD_DOS);
                                }
                                Err(e) => menubar::alert(&mut win, "That didn't work", &e),
                            }
                        }
                    }
                    Cmd::Keys => {
                        paused.store(true, Ordering::Release);
                        menubar::alert(&mut win, "Keys in the window", menubar::KEYS);
                    }
                    Cmd::Pause => {
                        pause = !pause;
                        if let Some(d) = &mut debug {
                            d.stale();
                        }
                    }
                    Cmd::Debug(p) => open_debug = Some(p),
                    Cmd::Dump => {
                        let r = dump(&shared.lock().unwrap());
                        win.set_title(&r.unwrap_or_else(|e| e));
                        notice = Some(Instant::now() + Duration::from_secs(4));
                    }
                    Cmd::Settings if !menu.open => {
                        menu.show();
                    }
                    cmd => actions.push(command(&mut menu, cmd)),
                }
                blocked = win.get_keys();
            }
            // A video that stopped by itself (a full disk) says why here.
            let failed = {
                let mut v = video.lock().unwrap();
                v.take_if(|v| v.failed())
            };
            menu.recording = video.lock().unwrap().is_some();
            let mut native = chosen.is_some() || !actions.is_empty();
            let mut refused: Option<(String, Option<Action>)> = None;
            if let Some(Err(e)) = failed.map(Video::finish) {
                eprintln!("video: {e}");
                refused = Some((e, None));
            }
            if bar.closed() || native {
                presses = crate::pointer::Presses::new();
            }
            let all_held = win.get_keys();
            #[cfg(feature = "gamepad")]
            let pad = pads.as_mut().map(|p| p.poll());
            let ctrl_shift = |k: &[HK]| {
                k.iter().any(|k| matches!(k, HK::LeftCtrl | HK::RightCtrl))
                    && k.iter()
                        .any(|k| matches!(k, HK::LeftShift | HK::RightShift))
            };
            let chord = ctrl_shift(&all_held) && all_held.contains(&HK::M);
            let left = win.get_mouse_down(MouseButton::Left);
            let right = win.get_mouse_down(MouseButton::Right);
            let mut pressed = presses.poll(&mut win, [left, right]);
            // Only counted for both windows together.
            if debug.is_some() && !crate::pointer::over(&mut win) {
                pressed = [false; 2];
            }
            let [left_press, right_press] = pressed;
            // The debug window opens when its keys are up again: it would get
            // their release, and the Mindset would see them held.
            let down = |k: &[HK]| all_held.iter().any(|h| k.contains(h));
            if ctrl_shift(&all_held) && all_held.contains(&HK::D) {
                debug_chord = true;
            } else if debug_chord
                && !down(&[
                    HK::D,
                    HK::LeftCtrl,
                    HK::RightCtrl,
                    HK::LeftShift,
                    HK::RightShift,
                ])
            {
                debug_chord = false;
                if !menu.waiting() {
                    open_debug = Some(DebugPage::Memory);
                }
            }
            // For these the Mindset gets Ctrl and Shift, but not the letter.
            let quick = [HK::S, HK::L, HK::V]
                .into_iter()
                .find(|k| ctrl_shift(&all_held) && all_held.contains(k));
            if let Some(k) = quick.filter(|_| !quick_chord && !menu.waiting() && !menu.open) {
                actions.push(match k {
                    HK::S => Action::SaveState(0),
                    HK::L => Action::LoadState(0),
                    _ => Action::Record,
                });
                blocked.push(k);
                native = true;
            }
            quick_chord = quick.is_some();
            let elsewhere = debug.as_mut().is_some_and(|d| d.has_keys());
            // Right-click opens the menu too, unless the Mindset has the mouse.
            let right_click = right_press
                && !menu.open
                && mouse.capture
                && !mouse.captured
                && win.get_mouse_pos(MouseMode::Discard).is_some();
            // `--menu-keys` play alone: a pointer that crosses the window would
            // select another row under them.
            let playing = script.len() > 0;
            let mut scripted = None;
            if Instant::now() >= script_at {
                scripted = script.next();
                let ms = if scripted == Some(b'.') { 1000 } else { 100 };
                script_at = Instant::now() + Duration::from_millis(ms);
            }
            let toggle = !playing && (chord && !menu_chord || right_click) || scripted == Some(b'm');
            menu_chord = chord;
            let was_open = menu.open;
            if toggle {
                if menu.open {
                    menu.try_close();
                } else {
                    menu.show();
                }
            } else if menu.open {
                for k in win.get_keys_pressed(KeyRepeat::Yes) {
                    if let Some(k) = menu_key(k).filter(|_| menu.open && !chord && !playing) {
                        actions.push(menu.key(k));
                    }
                }
                let k = match scripted {
                    Some(b'u') => Some(MenuKey::Up),
                    Some(b'd') => Some(MenuKey::Down),
                    Some(b'l') => Some(MenuKey::Left),
                    Some(b'r') => Some(MenuKey::Right),
                    Some(b'e') => Some(MenuKey::Enter),
                    Some(b'b') => Some(MenuKey::Back),
                    Some(b't') => Some(MenuKey::Tab),
                    _ => None,
                };
                if let Some(k) = k.filter(|_| menu.open) {
                    actions.push(menu.key(k));
                }
                if let Some((x, y)) = win.get_mouse_pos(MouseMode::Discard) {
                    if menu.open && !playing {
                        actions.push(menu.pointer(x, y, left_press));
                    }
                }
                if let Some((_, dy)) = win.get_scroll_wheel() {
                    if dy != 0.0 && menu.open && !playing {
                        let k = if dy > 0.0 { MenuKey::Up } else { MenuKey::Down };
                        actions.push(menu.key(k));
                    }
                }
            }
            let mut new_scale = None;
            {
                let mut g = shared.lock().unwrap();
                let m: &mut Machine = &mut g;
                for a in actions {
                    let mut again = None;
                    let r = match a {
                        Action::None | Action::Close => Ok(()),
                        Action::Floppy(i, p) => {
                            let r = change_floppy(m, args, &mut menu, i, p.clone());
                            if r.is_ok() {
                                menu.leave();
                            } else if menu.unconfirmed() == Some(i) {
                                again = Some(Action::Floppy(i, p));
                            }
                            r
                        }
                        Action::Genlock(p) => {
                            let spec = p.map(|p| p.to_string_lossy().into_owned());
                            let v = spec.as_deref().map(VideoIn::open).transpose();
                            v.map(|v| {
                                *new_video.lock().unwrap() = Some(v);
                                args.genlock = spec.clone();
                                menu.args.genlock = spec;
                                menu.leave();
                                if args.genlock.is_some() {
                                    menu.say("Shown when a program turns genlock on.");
                                }
                            })
                        }
                        Action::Live => {
                            let e = &menu.args;
                            if e.scale != args.scale {
                                new_scale = Some(e.scale);
                            }
                            args.scale = e.scale;
                            args.volume = e.volume;
                            args.composite = e.composite;
                            args.beeper_hz = e.beeper_hz;
                            args.mouse_on_a = e.mouse_on_a;
                            args.no_ghosting = e.no_ghosting;
                            args.save_disks = e.save_disks;
                            m.board.vdp.composite = e.composite;
                            m.board.audio.beeper_hz = e.beeper_hz;
                            m.board.keys.mouse_on_a = e.mouse_on_a;
                            m.board.keys.ghosting = !e.no_ghosting;
                            #[cfg(feature = "audio")]
                            if let Some(s) = sound {
                                s.set_volume(e.volume);
                            }
                            change_cable(m, args, &mut menu, bridge)
                        }
                        Action::Restart => {
                            let first = args.bios.is_none() && args.rom_dir.is_none();
                            // What was sent before belongs to the old machine.
                            if let Some(p) = printer.as_mut() {
                                p.pump(m);
                            }
                            let r = restart(m, args, &mut menu, bridge)
                                .and_then(|()| Printer::change(printer, &args.printer, m));
                            if r.is_ok() {
                                // The first ROM: start with it from now on.
                                if first && args.saved_start && !args.settings.exists() {
                                    if let Err(e) = crate::settings::save(&args.settings, args) {
                                        eprintln!("{}: {e}", args.settings.display());
                                    }
                                }
                                held.clear();
                                menu.open = false;
                                pause = false;
                            }
                            r
                        }
                        Action::Reset => {
                            m.reset();
                            menu.open = false;
                            pause = false;
                            Ok(())
                        }
                        Action::Screenshot => screenshot(&shown).map(|s| {
                            if native {
                                win.set_title(&s);
                                notice = Some(Instant::now() + Duration::from_secs(4));
                            }
                            menu.say(s);
                        }),
                        Action::Debug => {
                            menu.open = false;
                            open_debug = Some(DebugPage::Memory);
                            Ok(())
                        }
                        Action::SaveState(i) => {
                            states::take(m, args).write(&states::slot(i)).map(|()| {
                                menu.slots = states::slots();
                                let s = format!("Saved state {}", i + 1);
                                if native {
                                    win.set_title(&s);
                                    notice = Some(Instant::now() + Duration::from_secs(4));
                                }
                                menu.say(s);
                            })
                        }
                        Action::LoadState(_) | Action::UndoLoad => {
                            let slot = match a {
                                Action::LoadState(i) => Some(i),
                                _ => None,
                            };
                            load_state(m, args, &mut menu, &mut undo, slot).map(|s| {
                                menu.open = false;
                                held.clear();
                                blocked = all_held.clone();
                                shown.copy_from_slice(m.frame());
                                if let Some(d) = &mut debug {
                                    d.stale();
                                }
                                win.set_title(&s);
                                notice = Some(Instant::now() + Duration::from_secs(4));
                            })
                        }
                        Action::Record => record(m, &video).map(|s| {
                            menu.recording = !menu.recording;
                            menu.open = false;
                            win.set_title(&s);
                            notice = Some(Instant::now() + Duration::from_secs(4));
                        }),
                        Action::EjectPage => {
                            if let Some(p) = printer.as_mut() {
                                p.eject();
                                menu.say("The page is out.");
                            }
                            Ok(())
                        }
                        Action::Save => crate::settings::save(&args.settings, &menu.args)
                            .map(|()| {
                                eprintln!("saved {}", args.settings.display());
                                menu.say("Saved. Start mindset without options to use them.");
                                if native {
                                    win.set_title("Settings saved for the next start");
                                    notice = Some(Instant::now() + Duration::from_secs(4));
                                }
                            })
                            .map_err(|e| format!("{}: {e}", args.settings.display())),
                        Action::Quit => {
                            quit = true;
                            Ok(())
                        }
                    };
                    if let Err(e) = r {
                        eprintln!("menu: {e}");
                        if native {
                            refused = Some((e.clone(), again));
                        }
                        menu.say(e);
                    }
                }
                if menu.open && !was_open {
                    mouse.release(&mut win, m);
                }
                if was_open && !menu.open {
                    blocked = all_held.clone();
                    mouse_from = Some(Instant::now() + Duration::from_millis(150));
                }
                paused.store(menu.pauses() || pause, Ordering::Release);
                if elsewhere {
                    // Releases go to the debug window.
                    blocked = all_held.clone();
                }
                blocked.retain(|k| all_held.contains(k));
                let now_held: Vec<HK> = if menu.open {
                    Vec::new()
                } else {
                    all_held
                        .iter()
                        .copied()
                        .filter(|k| !blocked.contains(k))
                        .collect()
                };
                let release = ctrl_shift(&now_held) && now_held.contains(&HK::G);
                for k in &held {
                    if !now_held.contains(k) {
                        if let Some(mk) = map_key(*k) {
                            m.board.keys.set(mk, false);
                        }
                    }
                }
                for k in &now_held {
                    if let Some(mk) = map_key(*k) {
                        m.board.keys.set(mk, true);
                    }
                }
                // Ctrl+Shift+R: hard reset (the keyboard's own Reset key is
                // F12; Alt+Reset is the BIOS's soft reset).
                if ctrl_shift(&now_held) && now_held.contains(&HK::R) && !held.contains(&HK::R) {
                    m.reset();
                }
                if mouse_grab && first {
                    mouse.grab(&mut win);
                }
                if mouse_from.is_some_and(|t| !left && Instant::now() >= t) {
                    mouse_from = None;
                }
                if !menu.open && mouse_from.is_none() {
                    mouse.poll(&mut win, m, release);
                }
                #[cfg(feature = "gamepad")]
                if let Some(j) = pad {
                    let j = if menu.open { 0 } else { j };
                    if args.pad_log && j != m.board.keys.joystick {
                        let n = frame_no.load(Ordering::Relaxed);
                        eprintln!("frame {n}: joystick {j:06b} (B2 B1 R L D U)");
                    }
                    m.board.keys.joystick = j;
                }
                if let Some(b) = bridge.as_mut() {
                    b.pump(&mut m.board.rs232);
                }
                if let Some(s) = printer.as_mut().and_then(|p| p.pump(m)) {
                    win.set_title(&s);
                    notice = Some(Instant::now() + Duration::from_secs(4));
                }
                let n = frame_no.load(Ordering::Acquire);
                if n != last_shown {
                    shown.copy_from_slice(m.frame());
                    last_shown = n;
                }
                held = now_held;
            }
            first = false;
            if let Some((why, again)) = refused {
                paused.store(true, Ordering::Release);
                match again {
                    Some(a) => {
                        let body = "Changes on this disk aren't saved to its image file.";
                        if menubar::ask(&mut win, "Drop the changes?", body, "Drop Them", "Cancel")
                        {
                            retry = Some(a);
                        } else {
                            menu.forget_confirm();
                        }
                    }
                    None => menubar::alert(&mut win, "That didn't work", &why),
                }
                blocked = win.get_keys();
            } else if native && menu.pending() && !menu.waiting() && !menu.open && !asked_restart {
                // Ask once for a batch of changes; the Machine menu has the
                // restart for later.
                asked_restart = true;
                paused.store(true, Ordering::Release);
                let mut body = String::new();
                if menu.card_needs_cart() {
                    body = format!(
                        "{} Choose it under Machine > Cartridge 1.\n\n",
                        crate::menu::NEEDS_XTIDE
                    );
                }
                body += "This change takes effect when the Mindset restarts. Anything \
                    not saved in the running program is lost. Later, use Machine > \
                    Restart to Apply Changes.";
                if menubar::ask(
                    &mut win,
                    "Restart the Mindset now?",
                    &body,
                    "Restart",
                    "Later",
                ) {
                    retry = Some(Action::Restart);
                }
                blocked = win.get_keys();
            }
            if !menu.pending() {
                asked_restart = false;
            }
            if notice.is_some_and(|t| Instant::now() >= t) {
                notice = None;
                win.set_title(mouse.title());
            }
            if let Some(s) = new_scale {
                let (x, y) = win.get_position();
                let (w, factor) = open_window(s)?;
                win = w;
                win.set_position(x, y);
                mouse.scale = factor;
                mouse.cursor_shown = true;
            }
            let picture = if menu.open {
                overlay.copy_from_slice(&shown);
                menu.draw(&mut overlay);
                &overlay
            } else {
                &shown
            };
            screen.show(&mut win, picture, H_VIS, V_VIS)?;
            bar.sync(&mut win, &menu, pause);
            if let Some(page) = open_debug.take() {
                mouse.release(&mut win, &mut shared.lock().unwrap());
                match &mut debug {
                    Some(d) => {
                        d.debug.show(page);
                        d.stale();
                    }
                    None => match DebugWindow::open(page, &win) {
                        Ok(d) => debug = Some(d),
                        Err(e) => eprintln!("debug window: {e}"),
                    },
                }
            }
            if debug.as_ref().is_some_and(|d| !d.is_open()) {
                debug = None;
                // It may have been the only way to go on (Linux has no bar).
                pause = false;
                shared.lock().unwrap().board.gcp.recent = None;
            }
            if let Some(d) = &mut debug {
                let stands = pause || menu.pauses();
                for a in d.update(&shared, frame_no.load(Ordering::Acquire), stands)? {
                    if a == Act::Pause {
                        pause = !pause;
                        continue;
                    }
                    let mut g = shared.lock().unwrap();
                    match a {
                        Act::Dump => {
                            let r = dump(&g);
                            d.debug.say(r.unwrap_or_else(|e| e));
                        }
                        // The first press only stops the machine.
                        _ if menu.pauses() => {}
                        _ if !pause => {
                            pause = true;
                            paused.store(true, Ordering::Release);
                        }
                        _ => {
                            if a == Act::Frame {
                                g.run_frame();
                            } else {
                                g.step();
                            }
                            shown.copy_from_slice(g.frame());
                        }
                    }
                }
            }
            // minifb limits updates to one per 4 ms; a little more keeps
            // this thread from spinning between emulated frames.
            std::thread::sleep(Duration::from_millis(2));
        }
        stop.store(true, Ordering::Release);
        emu.join().unwrap()
    })?;
    if let Some(v) = video.into_inner().unwrap() {
        // The disks are still to be written, so this must not stop the exit.
        match v.finish() {
            Ok(p) => eprintln!("saved {}", p.display()),
            Err(e) => eprintln!("video: {e}"),
        }
    }
    Ok(())
}

#[cfg(feature = "audio")]
type Sink = Option<crate::sound::SoundSink>;
#[cfg(not(feature = "audio"))]
type Sink = Option<()>;

/// The emulation thread: run frames until `stop` or the frame limit, except
/// while `paused`.
#[allow(clippy::too_many_arguments)]
fn emulate(
    shared: &Mutex<&mut Machine>,
    frame_no: &AtomicU64,
    stop: &AtomicBool,
    paused: &AtomicBool,
    frames: Option<u64>,
    sink: Sink,
    mut video_in: Option<VideoIn>,
    new_video: &Mutex<Option<Option<VideoIn>>>,
    wav: &mut Option<crate::wav::WavWriter>,
    video: &Mutex<Option<Video>>,
) -> Result<(), String> {
    #[cfg(not(feature = "audio"))]
    let _ = &sink;
    let frame_time = Duration::from_nanos(TU_FRAME * 1_000_000_000 / TU_PER_SEC);
    let mut next = Instant::now();
    #[cfg(feature = "audio")]
    let mut audio_level: Option<f64> = None;
    let mut n = 0u64;
    while !stop.load(Ordering::Acquire) && frames.is_none_or(|f| n < f) {
        if paused.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(5));
            next = Instant::now();
            #[cfg(feature = "audio")]
            {
                audio_level = None;
            }
            continue;
        }
        let filming = video.lock().unwrap().is_some();
        let (samples, picture) = {
            let changed = new_video.lock().unwrap().take();
            if let Some(v) = changed {
                video_in = v;
                if video_in.is_none() {
                    shared.lock().unwrap().board.vdp.ext_video = None;
                }
            }
            // A stream (stdin) may block: read it before taking the lock.
            if let Some(v) = video_in.as_mut() {
                v.next();
            }
            let mut m = shared.lock().unwrap();
            if let Some(v) = video_in.as_ref() {
                v.store(&mut m);
            }
            m.run_frame();
            let samples = m.board.audio.take_samples();
            (samples, filming.then(|| m.frame().to_vec()))
        };
        n += 1;
        frame_no.store(n, Ordering::Release);
        if let Some(w) = wav {
            w.write(&samples).map_err(|e| format!("wav: {e}"))?;
        }
        if let (Some(p), Some(v)) = (picture, video.lock().unwrap().as_ref()) {
            v.add(p, &samples);
        }

        // Frames go out on a steady clock. With sound, the queue depth only
        // trims that clock (the sound card's crystal and the host's drift
        // apart): waiting for the queue itself would release frames in the
        // bursts the card drains it in (~10 ms), which judders the picture.
        #[cfg_attr(not(feature = "audio"), allow(unused_mut))]
        let mut period = frame_time;
        #[cfg(feature = "audio")]
        if let Some(snd) = &sink {
            snd.push(&samples);
            let target = snd.rate as f64 / 20.0; // ~3 frames queued
            let q = snd.queued() as f64;
            let l = audio_level.map_or(q, |l| l + (q - l) / 32.0);
            audio_level = Some(l);
            if q < target * 0.75 {
                // Starting up, or after a stall (the host descheduling this
                // thread for a few frames): refill at once rather than at the
                // trim's 1%, which left the queue low for seconds.
                next = Instant::now();
                continue;
            }
            // Up to 1% slower with too much queued, faster with too little.
            let err = ((l - target) / target).clamp(-1.0, 1.0);
            period = frame_time.mul_f64(1.0 + 0.01 * err);
        }

        next += period;
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else if now - next > frame_time * 4 {
            next = now; // fell behind: don't try to catch up
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// A folder with a blank boot ROM (the machine is never run).
    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mindset-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("boot.rom"), vec![0u8; 38 * 1024]).unwrap();
        d
    }

    fn setup(d: &Path, opts: &[&str]) -> (Args, Machine, Menu) {
        let mut v = vec!["--bios".into(), d.join("boot.rom").display().to_string()];
        v.extend(opts.iter().map(|s| s.to_string()));
        let args = crate::parse_args(v).unwrap();
        let m = crate::build(&args).unwrap();
        let menu = Menu::new(&args, false);
        (args, m, menu)
    }

    #[test]
    fn slow_mouse_steps_go_in_pairs() {
        // -1 every `gap` frames: nothing is lost, and up to a gap of
        // HOLD_FRAMES the firmware never sees a lone -1.
        for gap in 1..=8 {
            let mut p = Pairs::default();
            let out: Vec<_> = (0..gap * 20 + HOLD_FRAMES)
                .map(|f| (f % gap == 0 && f < gap * 20) as i32)
                .map(|n| p.step(-n, 0).0)
                .collect();
            assert_eq!(out.iter().sum::<i32>(), -20, "gap {gap}");
            assert_eq!(out.contains(&-1), gap > HOLD_FRAMES, "gap {gap}");
        }
        // Other movement is not delayed, and takes a held step along.
        let mut p = Pairs::default();
        assert_eq!(p.step(1, 0), (1, 0));
        assert_eq!(p.step(-1, 1), (-1, 1));
        assert_eq!(p.step(-1, 0), (0, 0));
        assert_eq!(p.step(-127, 5), (-128, 5));
    }

    #[test]
    fn menu_bar_commands() {
        let dir = folder("bar");
        let (mut args, mut m, mut menu) = setup(&dir, &[]);
        // Live settings, and ones that wait for a restart.
        assert!(matches!(command(&mut menu, Cmd::Volume(25)), Action::Live));
        assert!(menu.args.volume == 25 && !menu.pending());
        command(&mut menu, Cmd::Ram(Some(384)));
        assert!(menu.pending());
        command(&mut menu, Cmd::Ram(None));
        assert!(!menu.pending());
        // RS-232: fitting the module needs the restart, its cable doesn't.
        command(&mut menu, Cmd::Cable(Cable::Nothing));
        assert!(menu.pending());
        restart(&mut m, &mut args, &mut menu, &mut None).unwrap();
        command(&mut menu, Cmd::Cable(Cable::Loopback));
        assert!(!menu.pending() && menu.args.rs232.as_deref() == Some("loopback"));
        // Ejecting a changed floppy is refused once, then done.
        let fl = dir.join("a.img");
        std::fs::write(&fl, vec![1u8; 368_640]).unwrap();
        let a = menu.put(Pick::Floppy(0), Some(fl));
        let Action::Floppy(0, p) = a else { panic!() };
        change_floppy(&mut m, &mut args, &mut menu, 0, p).unwrap();
        write_to(&mut m, 0);
        let a = command(&mut menu, Cmd::Clear(Pick::Floppy(0)));
        assert!(matches!(a, Action::Floppy(0, None)));
        assert!(change_floppy(&mut m, &mut args, &mut menu, 0, None).is_err());
        assert_eq!(menu.unconfirmed(), Some(0));
        change_floppy(&mut m, &mut args, &mut menu, 0, None).unwrap();
        assert!(menu.current(Pick::Floppy(0)).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn write_to(m: &mut Machine, drive: usize) {
        let d = m.board.fdc.drives[drive].as_mut().unwrap();
        d.data[0] = 0xAA;
        d.dirty = true;
    }

    #[test]
    fn floppy_changes_are_saved_or_asked_about() {
        let dir = folder("floppy");
        let (a, b) = (dir.join("a.img"), dir.join("b.img"));
        std::fs::write(&a, vec![1u8; 368_640]).unwrap();
        std::fs::write(&b, vec![2u8; 368_640]).unwrap();
        std::fs::write(dir.join("no.img"), b"not a disk").unwrap();
        let first = |p: &PathBuf| std::fs::read(p).unwrap()[0];
        let (mut args, mut m, mut menu) = setup(&dir, &[]);

        change_floppy(&mut m, &mut args, &mut menu, 0, Some(a.clone())).unwrap();
        write_to(&mut m, 0);
        // A bad image leaves the disk in the drive.
        let bad = Some(dir.join("no.img"));
        assert!(change_floppy(&mut m, &mut args, &mut menu, 0, bad).is_err());
        assert_eq!(args.floppy[0].as_ref(), Some(&a));
        // Not saving: asked once, then dropped.
        assert!(change_floppy(&mut m, &mut args, &mut menu, 0, None).is_err());
        assert!(m.board.fdc.drives[0].is_some());
        change_floppy(&mut m, &mut args, &mut menu, 0, None).unwrap();
        assert!(m.board.fdc.drives[0].is_none() && args.floppy[0].is_none());
        assert_eq!(first(&a), 1);

        // Saving: written when swapped, also for the same image again.
        args.save_disks = true;
        change_floppy(&mut m, &mut args, &mut menu, 1, Some(a.clone())).unwrap();
        write_to(&mut m, 1);
        change_floppy(&mut m, &mut args, &mut menu, 1, Some(a.clone())).unwrap();
        assert_eq!(first(&a), 0xAA);
        assert_eq!(m.board.fdc.drives[1].as_ref().unwrap().data[0], 0xAA);
        change_floppy(&mut m, &mut args, &mut menu, 1, Some(b)).unwrap();
        assert_eq!(m.board.fdc.drives[1].as_ref().unwrap().data[0], 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rs232_changes_open_and_close_the_port() {
        use std::net::{TcpListener, TcpStream};
        let dir = folder("serial");
        let free = || {
            let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            l.local_addr().unwrap().port()
        };
        let (mut args, mut m, mut menu) = setup(&dir, &[]);
        let mut bridge = None;
        // No module yet: nothing happens before the restart.
        menu.args.rs232 = Some("none".into());
        change_cable(&mut m, &mut args, &mut menu, &mut bridge).unwrap();
        assert!(args.rs232.is_none() && !m.board.rs232.enabled);
        restart(&mut m, &mut args, &mut menu, &mut bridge).unwrap();
        assert!(m.board.rs232.enabled && bridge.is_none());

        let port = free();
        menu.args.rs232 = Some(format!("tcp:{port}"));
        change_cable(&mut m, &mut args, &mut menu, &mut bridge).unwrap();
        let _client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let t = Instant::now();
        while !m.board.rs232.connected && t.elapsed() < Duration::from_secs(5) {
            bridge.as_mut().unwrap().pump(&mut m.board.rs232);
        }
        assert!(m.board.rs232.connected);

        // A port in use: the cable stays as it was.
        let taken = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let t = taken.local_addr().unwrap().port();
        menu.args.rs232 = Some(format!("tcp:{t}"));
        assert!(change_cable(&mut m, &mut args, &mut menu, &mut bridge).is_err());
        assert_eq!(menu.args.rs232, Some(format!("tcp:{port}")));
        assert!(m.board.rs232.connected);

        // The client stays over a restart, and goes with the module.
        restart(&mut m, &mut args, &mut menu, &mut bridge).unwrap();
        bridge.as_mut().unwrap().pump(&mut m.board.rs232);
        assert!(m.board.rs232.connected);
        menu.args.rs232 = None;
        restart(&mut m, &mut args, &mut menu, &mut bridge).unwrap();
        assert!(bridge.is_none() && !m.board.rs232.enabled);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn printer_keeps_its_paper_over_a_restart() {
        let dir = folder("printer");
        let (mut args, mut m, mut menu) = setup(&dir, &[]);
        let mut printer = None;
        let again = |args: &mut Args, m: &mut Machine, menu: &mut Menu, p: &mut _| {
            restart(m, args, menu, &mut None).and_then(|()| Printer::change(p, &args.printer, m))
        };
        let send = |m: &mut Machine, p: &mut Option<Printer>, s: &[u8]| {
            let bytes = s.iter().map(|b| mindset::printer::Sent::Byte(*b));
            m.board.printer.out.extend(bytes);
            p.as_mut().unwrap().pump(m);
        };
        let pages = dir.join("pages");
        menu.args.printer = Some(pages.clone());
        assert!(!menu.prints());
        again(&mut args, &mut m, &mut menu, &mut printer).unwrap();
        assert!(m.board.printer.enabled && menu.prints());
        // Graphics: these tests have no letters in their ROM.
        send(&mut m, &mut printer, b"\x1bK\x01\x00\xff\r\n");
        again(&mut args, &mut m, &mut menu, &mut printer).unwrap();
        send(&mut m, &mut printer, b"\x1bK\x01\x00\xff\r\n");
        // Taking it off writes the one page.
        menu.args.printer = None;
        again(&mut args, &mut m, &mut menu, &mut printer).unwrap();
        assert!(printer.is_none() && !m.board.printer.enabled && !menu.prints());
        assert_eq!(std::fs::read_dir(&pages).unwrap().count(), 1);
        // A folder that can't be made: no printer, but a machine.
        std::fs::write(dir.join("file"), "x").unwrap();
        menu.args.printer = Some(dir.join("file"));
        assert!(again(&mut args, &mut m, &mut menu, &mut printer).is_err());
        assert!(printer.is_none() && !m.board.printer.enabled);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn restart_keeps_disks_and_survives_errors() {
        let dir = folder("restart");
        let (hd, fl) = (dir.join("c.hdv"), dir.join("a.img"));
        std::fs::write(&hd, vec![0u8; 306 * 4 * 17 * 512]).unwrap();
        std::fs::write(&fl, vec![1u8; 368_640]).unwrap();
        let hd_opt = hd.display().to_string();
        let (mut args, mut m, mut menu) = setup(&dir, &["--hd", &hd_opt, "--cart2-nvram"]);
        change_floppy(&mut m, &mut args, &mut menu, 0, Some(fl)).unwrap();
        write_to(&mut m, 0);
        let c = m.board.sasi.disks[0].as_mut().unwrap();
        c.data[7] = 0x55;
        c.dirty = true;
        m.board.carts[1].load_nvram(&[9, 8, 7]);
        m.board.audio.set_rate(44_100);

        // Half a cartridge: refused, and the old machine is still there.
        menu.args.cart[0].lo = Some(dir.join("boot.rom"));
        menu.args.stereo = true;
        assert!(restart(&mut m, &mut args, &mut menu, &mut None).is_err());
        assert!(m.board.fdc.drives[0].is_some() && !m.board.stereo_en && !args.stereo);
        // Nothing written to the hard disk is lost either way.
        assert_eq!(std::fs::read(&hd).unwrap()[7], 0x55);

        menu.args.cart[0].lo = None;
        menu.args.ram_kb = Some(384);
        restart(&mut m, &mut args, &mut menu, &mut None).unwrap();
        assert!(m.board.stereo_en && args.stereo);
        assert_eq!(m.board.ram_top, 384 * 1024);
        assert_eq!(m.board.audio.rate(), 44_100);
        // The floppy stays in with its unsaved changes; the disk and the
        // unsaved NVRAM carry over.
        let f = m.board.fdc.drives[0].as_ref().unwrap();
        assert!(f.dirty && f.data[0] == 0xAA);
        assert_eq!(m.board.sasi.disks[0].as_ref().unwrap().data[7], 0x55);
        assert_eq!(m.board.carts[1].nvram().unwrap()[..3], [9, 8, 7]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

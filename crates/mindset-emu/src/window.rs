//! Real-time window (minifb): video, keyboard, frame pacing.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use mindset::keyboard::{keys as K, Key};
use mindset::timing::{TU_FRAME, TU_PER_SEC};
use mindset::vdp::{H_VIS, V_VIS};
use mindset::Machine;
use minifb::{Key as HK, MouseButton, MouseMode, Scale, Window, WindowOptions};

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
            scale,
            cursor_shown: true,
        }
    }

    fn show_cursor(&mut self, win: &mut Window, show: bool) {
        if show != self.cursor_shown {
            win.set_cursor_visibility(show);
            self.cursor_shown = show;
        }
    }

    /// Send `d` host units of motion (picture pixels times `scale`).
    fn feed(&mut self, m: &mut Machine, dx: f64, dy: f64) {
        self.acc.0 += dx / (PX_PER_COUNT * self.scale);
        self.acc.1 += dy / (PX_PER_COUNT * self.scale);
        let (cx, cy) = (self.acc.0.trunc(), self.acc.1.trunc());
        self.acc.0 -= cx;
        self.acc.1 -= cy;
        m.board.keys.mouse_move(
            cx.clamp(-127.0, 127.0) as i32,
            cy.clamp(-127.0, 127.0) as i32,
        );
    }

    fn release(&mut self, win: &mut Window, m: &mut Machine) {
        self.captured = false;
        self.last = None;
        self.acc = (0.0, 0.0);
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
                    self.feed(m, dx, dy);
                }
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

const TITLE: &str =
    "Mindset — Alt+F12: reset, Alt+F11: System Configuration, Ctrl+Shift+R: hard reset, click: capture mouse";
const TITLE_CAPTURED: &str = "Mindset — mouse captured: Ctrl+Shift+G releases";

#[allow(clippy::too_many_arguments)]
pub fn run(
    m: &mut Machine,
    scale: usize,
    frames: Option<u64>,
    pad_log: bool,
    mouse_grab: bool,
    mut bridge: Option<&mut crate::serial::TcpBridge>,
    video_in: Option<&mut crate::videoin::VideoIn>,
    #[cfg(feature = "audio")] sound: Option<&crate::sound::SoundOut>,
    wav: &mut Option<crate::wav::WavWriter>,
) -> Result<(), String> {
    let (scale, factor) = match scale {
        0 | 1 => (Scale::X1, 1.0),
        2 => (Scale::X2, 2.0),
        _ => (Scale::X4, 4.0),
    };
    let mut win = Window::new(
        if crate::pointer::supported() {
            TITLE
        } else {
            "Mindset — Alt+F12: reset, Alt+F11: System Configuration, Ctrl+Shift+R: hard reset"
        },
        H_VIS,
        V_VIS,
        WindowOptions {
            scale,
            ..WindowOptions::default()
        },
    )
    .map_err(|e| e.to_string())?;
    let mut mouse = HostMouse::new(factor);
    keep_responsive();
    #[cfg(not(feature = "gamepad"))]
    let _ = pad_log;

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
    // AppKit can stall the main thread for tens of ms (minifb's Metal view
    // blocks for each drawable while the window is hidden or covered; the
    // gamepad poll runs the main run loop), which on one thread slowed the
    // machine and starved the sound.
    let shared = Mutex::new(m);
    let frame_no = AtomicU64::new(0);
    let stop = AtomicBool::new(false);
    let done = AtomicBool::new(false);
    #[cfg(feature = "audio")]
    let sink = sound.map(|s| s.sink());
    #[cfg(not(feature = "audio"))]
    let sink: Option<()> = None;
    let mut shown = vec![0u32; H_VIS * V_VIS];
    std::thread::scope(|sc| -> Result<(), String> {
        let emu = sc.spawn(|| {
            let r = emulate(&shared, &frame_no, &stop, frames, sink, video_in, wav);
            done.store(true, Ordering::Release);
            r
        });
        let mut held: Vec<HK> = Vec::new();
        let mut last_shown = 0;
        let mut first = true;
        while win.is_open() && !done.load(Ordering::Acquire) {
            let now_held = win.get_keys();
            #[cfg(feature = "gamepad")]
            let pad = pads.as_mut().map(|p| p.poll());
            let ctrl_shift = |k: &[HK]| {
                k.iter().any(|k| matches!(k, HK::LeftCtrl | HK::RightCtrl))
                    && k.iter()
                        .any(|k| matches!(k, HK::LeftShift | HK::RightShift))
            };
            let release = ctrl_shift(&now_held) && now_held.contains(&HK::G);
            {
                let mut g = shared.lock().unwrap();
                let m: &mut Machine = &mut g;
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
                mouse.poll(&mut win, m, release);
                #[cfg(feature = "gamepad")]
                if let Some(j) = pad {
                    if pad_log && j != m.board.keys.joystick {
                        let n = frame_no.load(Ordering::Relaxed);
                        eprintln!("frame {n}: joystick {j:06b} (B2 B1 R L D U)");
                    }
                    m.board.keys.joystick = j;
                }
                if let Some(b) = &mut bridge {
                    b.pump(&mut m.board.rs232);
                }
                let n = frame_no.load(Ordering::Acquire);
                if n != last_shown {
                    shown.copy_from_slice(m.frame());
                    last_shown = n;
                }
            }
            held = now_held;
            first = false;
            win.update_with_buffer(&shown, H_VIS, V_VIS)
                .map_err(|e| e.to_string())?;
            // minifb limits updates to one per 4 ms; a little more keeps
            // this thread from spinning between emulated frames.
            std::thread::sleep(Duration::from_millis(2));
        }
        stop.store(true, Ordering::Release);
        emu.join().unwrap()
    })?;
    Ok(())
}

#[cfg(feature = "audio")]
type Sink = Option<crate::sound::SoundSink>;
#[cfg(not(feature = "audio"))]
type Sink = Option<()>;

/// The emulation thread: run frames until `stop` or the frame limit.
fn emulate(
    shared: &Mutex<&mut Machine>,
    frame_no: &AtomicU64,
    stop: &AtomicBool,
    frames: Option<u64>,
    sink: Sink,
    mut video_in: Option<&mut crate::videoin::VideoIn>,
    wav: &mut Option<crate::wav::WavWriter>,
) -> Result<(), String> {
    #[cfg(not(feature = "audio"))]
    let _ = &sink;
    let frame_time = Duration::from_nanos(TU_FRAME * 1_000_000_000 / TU_PER_SEC);
    let mut next = Instant::now();
    #[cfg(feature = "audio")]
    let mut audio_level: Option<f64> = None;
    let mut n = 0u64;
    while !stop.load(Ordering::Acquire) && frames.is_none_or(|f| n < f) {
        let samples = {
            // A stream (stdin) may block: read it before taking the lock.
            if let Some(v) = video_in.as_deref_mut() {
                v.next();
            }
            let mut m = shared.lock().unwrap();
            if let Some(v) = video_in.as_deref() {
                v.store(&mut m);
            }
            m.run_frame();
            m.board.audio.take_samples()
        };
        n += 1;
        frame_no.store(n, Ordering::Release);
        if let Some(w) = wav {
            w.write(&samples).map_err(|e| format!("wav: {e}"))?;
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

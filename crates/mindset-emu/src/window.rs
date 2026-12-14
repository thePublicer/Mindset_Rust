//! Real-time window (minifb): video, keyboard, frame pacing.

use std::time::{Duration, Instant};

use mindset::keyboard::{keys as K, Key};
use mindset::timing::{TU_FRAME, TU_PER_SEC};
use mindset::vdp::{H_VIS, V_VIS};
use mindset::Machine;
use minifb::{Key as HK, KeyRepeat, MouseButton, MouseMode, Scale, Window, WindowOptions};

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
const PX_PER_COUNT: f32 = 2.0;

/// Host pointer -> Mindset mouse. There is no pointer capture: motion over the
/// window becomes counts, and the host cursor is hidden there so only the
/// guest's cursor shows. Buttons are released when the pointer leaves.
#[derive(Default)]
struct HostMouse {
    last: Option<(f32, f32)>,
    acc: (f32, f32),
}

impl HostMouse {
    fn poll(&mut self, win: &Window, m: &mut Machine) {
        let keys = &mut m.board.keys;
        // Not gated on `win.is_active()`: minifb 0.27 inverts it on macOS
        // (`mfb_is_active(..) == 0`), so it reads false while focused.
        let Some((x, y)) = win.get_mouse_pos(MouseMode::Discard) else {
            self.last = None;
            self.acc = (0.0, 0.0);
            keys.mouse_left = false;
            keys.mouse_right = false;
            return;
        };
        if let Some((lx, ly)) = self.last {
            self.acc.0 += (x - lx) / PX_PER_COUNT;
            self.acc.1 += (y - ly) / PX_PER_COUNT;
            let (dx, dy) = (self.acc.0.trunc(), self.acc.1.trunc());
            self.acc.0 -= dx;
            self.acc.1 -= dy;
            keys.mouse_move(
                dx.clamp(-127.0, 127.0) as i32,
                dy.clamp(-127.0, 127.0) as i32,
            );
        }
        self.last = Some((x, y));
        keys.mouse_left = win.get_mouse_down(MouseButton::Left);
        keys.mouse_right = win.get_mouse_down(MouseButton::Right);
    }
}

pub fn run(
    m: &mut Machine,
    scale: usize,
    frames: Option<u64>,
    pad_log: bool,
    mut bridge: Option<&mut crate::serial::TcpBridge>,
    #[cfg(feature = "audio")] sound: Option<&crate::sound::SoundOut>,
    wav: &mut Option<crate::wav::WavWriter>,
) -> Result<(), String> {
    let scale = match scale {
        0 | 1 => Scale::X1,
        2 => Scale::X2,
        _ => Scale::X4,
    };
    let mut win = Window::new(
        "Mindset — F12: reset, F11: System Configuration",
        H_VIS,
        V_VIS,
        WindowOptions {
            scale,
            ..WindowOptions::default()
        },
    )
    .map_err(|e| e.to_string())?;
    win.set_cursor_visibility(false);
    let mut mouse = HostMouse::default();

    #[cfg(feature = "gamepad")]
    let mut pads = match crate::gamepad::Gamepads::open() {
        Ok(p) => Some(p),
        Err(e) => {
            eprintln!("gamepad support disabled: {e}");
            None
        }
    };

    let frame_time = Duration::from_nanos(TU_FRAME * 1_000_000_000 / TU_PER_SEC);
    let mut next = Instant::now();
    let mut held: Vec<HK> = Vec::new();
    let mut n = 0u64;
    while win.is_open() && frames.is_none_or(|f| n < f) {
        if win.is_key_pressed(HK::F12, KeyRepeat::No) {
            m.reset();
        }
        let now_held = win.get_keys();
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
        held = now_held;
        mouse.poll(&win, m);
        #[cfg(feature = "gamepad")]
        if let Some(p) = &mut pads {
            let j = p.poll();
            if pad_log && j != m.board.keys.joystick {
                eprintln!("frame {n}: joystick {j:06b} (B2 B1 R L D U)");
            }
            m.board.keys.joystick = j;
        }
        if let Some(b) = &mut bridge {
            b.pump(&mut m.board.rs232);
        }

        m.run_frame();
        n += 1;
        let samples = m.board.audio.take_samples();
        if let Some(w) = wav {
            w.write(&samples).map_err(|e| format!("wav: {e}"))?;
        }
        win.update_with_buffer(m.frame(), H_VIS, V_VIS)
            .map_err(|e| e.to_string())?;

        // With sound, pace on the device clock: keep ~3 frames queued.
        #[cfg(feature = "audio")]
        if let Some(snd) = sound {
            snd.push(&samples);
            let target = snd.rate as usize / 20;
            while snd.queued() > target {
                std::thread::sleep(Duration::from_millis(1));
            }
            continue;
        }

        next += frame_time;
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else if now - next > frame_time * 4 {
            next = now; // fell behind: don't try to catch up
        }
    }
    Ok(())
}

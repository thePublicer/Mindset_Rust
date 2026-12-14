//! Host gamepad -> Mindset joystick, mapped like the MiSTer simulator: D-pad or left stick for directions, South/West (A/X) for
//! button 1, East/North (B/Y) for button 2.
//!
//! macOS reads pads through Apple's GameController framework, other
//! platforms through gilrs (D-pad read both as buttons and as the
//! `DPadX`/`DPadY` hat axes). All connected pads are merged.

use mindset::keyboard::joy;

/// Stick deflection that counts as a direction (8000/32768, as in the
/// MiSTer simulator).
const DEADZONE: f32 = 0.245;

/// One pad's raw state, as needed for the mapping.
#[derive(Default, Clone, Copy)]
pub struct PadState {
    pub dpad: [bool; 4], // up, down, left, right buttons
    pub hat_x: f32,      // DPadX axis, right positive
    pub hat_y: f32,      // DPadY axis, up positive
    pub stick_x: f32,    // left stick, right positive
    pub stick_y: f32,    // left stick, up positive
    pub b1: bool,        // South or West
    pub b2: bool,        // East or North
}

impl PadState {
    /// Mindset joystick bits (`mindset::keyboard::joy`).
    pub fn bits(&self) -> u8 {
        let x = if self.hat_x.abs() > self.stick_x.abs() {
            self.hat_x
        } else {
            self.stick_x
        };
        let y = if self.hat_y.abs() > self.stick_y.abs() {
            self.hat_y
        } else {
            self.stick_y
        };
        let mut j = 0;
        if self.dpad[0] || y > DEADZONE {
            j |= joy::UP;
        }
        if self.dpad[1] || y < -DEADZONE {
            j |= joy::DOWN;
        }
        if self.dpad[2] || x < -DEADZONE {
            j |= joy::LEFT;
        }
        if self.dpad[3] || x > DEADZONE {
            j |= joy::RIGHT;
        }
        if self.b1 {
            j |= joy::B1;
        }
        if self.b2 {
            j |= joy::B2;
        }
        j
    }
}

pub use backend::Gamepads;

/// macOS: Apple's GameController framework. IOKit (which gilrs uses)
/// mis-decodes the Switch Pro Controller once it is in full-report mode:
/// its running timer byte shows up as buttons 2-8, i.e. phantom presses
/// of West/East (Mindset fire buttons) many times a second.
#[cfg(target_os = "macos")]
mod backend {
    use super::PadState;
    use objc2_foundation::{NSDate, NSRunLoop};
    use objc2_game_controller::{GCController, GCDevice};

    pub struct Gamepads {
        names: Vec<String>,
    }

    impl Gamepads {
        pub fn open() -> Result<Self, String> {
            let mut g = Gamepads { names: Vec::new() };
            g.poll();
            Ok(g)
        }

        /// Current joystick bits, OR-ed over every connected pad.
        pub fn poll(&mut self) -> u8 {
            // SAFETY: plain Objective-C getters on the main thread.
            unsafe {
                // Let the framework deliver connection/input updates.
                NSRunLoop::currentRunLoop()
                    .runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.0));
                let mut names = Vec::new();
                let mut bits = 0;
                for c in GCController::controllers().iter() {
                    let name = c
                        .vendorName()
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| c.productCategory().to_string());
                    names.push(name);
                    let Some(g) = c.extendedGamepad() else {
                        continue;
                    };
                    let (dpad, stick) = (g.dpad(), g.leftThumbstick());
                    let s = PadState {
                        dpad: [
                            dpad.up().isPressed(),
                            dpad.down().isPressed(),
                            dpad.left().isPressed(),
                            dpad.right().isPressed(),
                        ],
                        stick_x: stick.xAxis().value(),
                        stick_y: stick.yAxis().value(),
                        b1: g.buttonA().isPressed() || g.buttonX().isPressed(),
                        b2: g.buttonB().isPressed() || g.buttonY().isPressed(),
                        ..Default::default()
                    };
                    bits |= s.bits();
                }
                if names != self.names {
                    for n in names.iter().filter(|n| !self.names.contains(n)) {
                        eprintln!("gamepad connected: {n}");
                    }
                    for n in self.names.iter().filter(|n| !names.contains(n)) {
                        eprintln!("gamepad disconnected: {n}");
                    }
                    self.names = names;
                }
                bits
            }
        }
    }
}

/// Other platforms: gilrs.
#[cfg(not(target_os = "macos"))]
mod backend {
    use super::PadState;
    use gilrs::{Axis, Button, Gamepad, Gilrs};

    pub struct Gamepads {
        gilrs: Gilrs,
    }

    fn read(pad: &Gamepad) -> PadState {
        PadState {
            dpad: [
                pad.is_pressed(Button::DPadUp),
                pad.is_pressed(Button::DPadDown),
                pad.is_pressed(Button::DPadLeft),
                pad.is_pressed(Button::DPadRight),
            ],
            hat_x: pad.value(Axis::DPadX),
            hat_y: pad.value(Axis::DPadY),
            stick_x: pad.value(Axis::LeftStickX),
            stick_y: pad.value(Axis::LeftStickY),
            b1: pad.is_pressed(Button::South) || pad.is_pressed(Button::West),
            b2: pad.is_pressed(Button::East) || pad.is_pressed(Button::North),
        }
    }

    impl Gamepads {
        pub fn open() -> Result<Self, String> {
            let gilrs = Gilrs::new().map_err(|e| e.to_string())?;
            for (_, pad) in gilrs.gamepads() {
                eprintln!("gamepad: {}", pad.name());
            }
            Ok(Gamepads { gilrs })
        }

        /// Current joystick bits, OR-ed over every connected pad.
        pub fn poll(&mut self) -> u8 {
            while let Some(ev) = self.gilrs.next_event() {
                match ev.event {
                    gilrs::EventType::Connected => {
                        eprintln!("gamepad connected: {}", self.gilrs.gamepad(ev.id).name())
                    }
                    gilrs::EventType::Disconnected => eprintln!("gamepad disconnected"),
                    _ => {}
                }
            }
            self.gilrs
                .gamepads()
                .fold(0, |j, (_, pad)| j | read(&pad).bits())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hat_switch_dpad_counts() {
        let s = PadState {
            hat_x: -1.0,
            hat_y: 1.0,
            ..Default::default()
        };
        assert_eq!(s.bits(), joy::LEFT | joy::UP);
    }

    #[test]
    fn stick_deadzone_and_buttons() {
        let s = PadState {
            stick_x: 0.2,
            stick_y: -0.9,
            b2: true,
            ..Default::default()
        };
        assert_eq!(s.bits(), joy::DOWN | joy::B2);
        let s = PadState {
            dpad: [false, false, false, true],
            b1: true,
            ..Default::default()
        };
        assert_eq!(s.bits(), joy::RIGHT | joy::B1);
        assert_eq!(PadState::default().bits(), 0);
    }
}

//! Host gamepad -> Mindset joystick (gilrs), mapped like the MiSTer
//! simulator: D-pad or left stick for directions, South/West (A/X) for
//! button 1, East/North (B/Y) for button 2. The first connected pad wins.

use gilrs::{Axis, Button, Gilrs};
use mindset::keyboard::joy;

/// Stick deflection that counts as a direction (8000/32768, as in the
/// MiSTer simulator).
const DEADZONE: f32 = 0.245;

pub struct Gamepads {
    gilrs: Gilrs,
}

impl Gamepads {
    pub fn open() -> Result<Self, String> {
        let gilrs = Gilrs::new().map_err(|e| e.to_string())?;
        for (_, pad) in gilrs.gamepads() {
            eprintln!("gamepad: {}", pad.name());
        }
        Ok(Gamepads { gilrs })
    }

    /// Current joystick bits (`mindset::keyboard::joy`).
    pub fn poll(&mut self) -> u8 {
        while let Some(ev) = self.gilrs.next_event() {
            if let gilrs::EventType::Connected = ev.event {
                eprintln!("gamepad connected: {}", self.gilrs.gamepad(ev.id).name());
            }
        }
        let Some((_, pad)) = self.gilrs.gamepads().next() else {
            return 0;
        };
        let x = pad.value(Axis::LeftStickX);
        let y = pad.value(Axis::LeftStickY); // up is positive
        let mut j = 0;
        if pad.is_pressed(Button::DPadUp) || y > DEADZONE {
            j |= joy::UP;
        }
        if pad.is_pressed(Button::DPadDown) || y < -DEADZONE {
            j |= joy::DOWN;
        }
        if pad.is_pressed(Button::DPadLeft) || x < -DEADZONE {
            j |= joy::LEFT;
        }
        if pad.is_pressed(Button::DPadRight) || x > DEADZONE {
            j |= joy::RIGHT;
        }
        if pad.is_pressed(Button::South) || pad.is_pressed(Button::West) {
            j |= joy::B1;
        }
        if pad.is_pressed(Button::East) || pad.is_pressed(Button::North) {
            j |= joy::B2;
        }
        j
    }
}

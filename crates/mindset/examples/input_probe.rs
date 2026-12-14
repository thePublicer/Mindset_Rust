//! A/B input experiments: `input_probe <boot.rom> <floppy> <press_key_frame> <from> <to> <mode> <out.ppm>`
//! mode: none | joyL | joyR | mouseL | mouseR | keyL | keyR
use mindset::keyboard::{joy, keys as K};
use mindset::vdp::{H_VIS, V_VIS};
use mindset::{Config, Machine, RomSet};
use std::path::Path;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let roms = RomSet::from_boot_rom(Path::new(&a[1])).unwrap();
    let mut m = Machine::new(&roms, &Config::default());
    m.board.fdc.drives[0] = Some(mindset::fdc::Disk::load(Path::new(&a[2])).unwrap());
    let n = |i: usize| a[i].parse::<u64>().unwrap();
    let (key, from, to) = (n(3), n(4), n(5));
    let mode = a[6].as_str();
    for f in 0..to {
        if f == key {
            m.board.keys.set(K::SPACE, true);
        }
        if f == key + 5 {
            m.board.keys.set(K::SPACE, false);
        }
        if f >= from {
            match mode {
                "joyL" => m.board.keys.joystick = joy::LEFT,
                "joyR" => m.board.keys.joystick = joy::RIGHT,
                "joyU" => m.board.keys.joystick = joy::UP,
                "joyD" => m.board.keys.joystick = joy::DOWN,
                "mouseL" => m.board.keys.mouse_move(-3, 0),
                "mouseR" => m.board.keys.mouse_move(3, 0),
                "keyL" => m.board.keys.set(K::LEFT, true),
                "keyR" => m.board.keys.set(K::RIGHT, true),
                _ => {}
            }
        }
        m.run_frame();
    }
    let mut d = format!("P6 {H_VIS} {V_VIS} 255\n").into_bytes();
    for p in m.frame() {
        d.extend([(p >> 16) as u8, (p >> 8) as u8, *p as u8]);
    }
    std::fs::write(&a[7], d).unwrap();
}

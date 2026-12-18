//! Compare a recording of the emulator (`--wav`) with one of a real Mindset
//! playing the same music:
//!
//! `sound_compare <real.wav> <emulator.wav> [ab.wav]`
//!
//! The real clip is found inside the emulator's (which may be longer), then
//! pitch, notes, tempo, loudness and tone are compared. `ab.wav` is for
//! listening: real on the left, emulator on the right.
#[path = "../tests/compare/mod.rs"]
mod compare;

use compare::{compare, write_ab, Clip};
use std::path::Path;

fn run() -> Result<(), String> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (Some(real), Some(emu)) = (a.first(), a.get(1)) else {
        return Err("usage: sound_compare <real.wav> <emulator.wav> [ab.wav]".into());
    };
    let (real, emu) = (Clip::load(Path::new(real))?, Clip::load(Path::new(emu))?);
    let r = compare(&real, &emu)?;
    print!("{r}");
    if let Some(p) = a.get(2) {
        write_ab(Path::new(p), &real, &emu, &r).map_err(|e| format!("{p}: {e}"))?;
        println!("  listening test  {p} (left = real, right = emulator)");
    }
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

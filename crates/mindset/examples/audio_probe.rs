//! Sound debugging.
//!
//! `audio_probe <boot.rom> [secs]` prints Sound MCU / DAC state each second.
//! `audio_probe <boot.rom> <secs> <dos.imd>` boots DOS, types `echo ^G` Return
//! at the prompt (a BEL -> BIOS PC-speaker beep) and reports the tone.
use mindset::keyboard::keys as K;
use mindset::{Config, Machine, RomSet};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let roms = RomSet::from_boot_rom(std::path::Path::new(&a[1])).unwrap();
    let secs: u64 = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(10);
    let mut m = Machine::new(&roms, &Config::default());
    m.board.audio.set_rate(48_000);
    if let Some(img) = a.get(3) {
        m.board.fdc.drives[0] = Some(mindset::fdc::Disk::load(std::path::Path::new(img)).unwrap());
    }
    for s in 0..secs {
        for _ in 0..60 {
            m.run_frame();
        }
        let b = &mut m.board;
        let samples = b.audio.take_samples();
        let peak = samples
            .iter()
            .map(|x| (x[0] as i32).abs())
            .max()
            .unwrap_or(0);
        println!(
            "{s:3}s snd pc={:03X} writes={} wave={:02X} vol={:02X} peak={peak}",
            b.snd.pc, b.audio.dac_writes, b.audio.ob.wave, b.audio.ob.vol
        );
    }
    if a.get(3).is_none() {
        return;
    }
    let press = |m: &mut Machine, keys: &[mindset::keyboard::Key]| {
        for k in keys {
            m.board.keys.set(*k, true);
        }
        for _ in 0..6 {
            m.run_frame();
        }
        m.board.keys.release_all();
        for _ in 0..6 {
            m.run_frame();
        }
    };
    m.board.audio.take_samples();
    for k in [K::E, K::C, K::H, K::O, K::SPACE] {
        press(&mut m, &[k]);
    }
    press(&mut m, &[K::CTRL, K::G]);
    press(&mut m, &[K::RETURN]);
    let mut all = Vec::new();
    for _ in 0..90 {
        m.run_frame();
        all.extend(m.board.audio.take_samples());
    }
    if let Ok(out) = std::env::var("RAW") {
        let d: Vec<u8> = all.iter().flat_map(|x| x[0].to_le_bytes()).collect();
        std::fs::write(out, d).unwrap();
    }
    if let Ok(out) = std::env::var("PPM") {
        use mindset::vdp::{H_VIS, V_VIS};
        let mut d = format!("P6 {H_VIS} {V_VIS} 255\n").into_bytes();
        for p in m.frame() {
            d.extend([(p >> 16) as u8, (p >> 8) as u8, *p as u8]);
        }
        std::fs::write(out, d).unwrap();
    }
    let s: Vec<i32> = all.iter().map(|x| x[0] as i32).collect();
    let peak = s.iter().map(|v| v.abs()).max().unwrap_or(0);
    let loud: Vec<usize> = (0..s.len()).filter(|&i| s[i].abs() > peak / 4).collect();
    println!("after echo ^G: peak={peak}");
    if peak > 1000 {
        let (a, b) = (loud[0], *loud.last().unwrap());
        let xs: Vec<usize> = (a + 1..b).filter(|&i| s[i - 1] < 0 && s[i] >= 0).collect();
        let f = (xs.len() - 1) as f64 * 48_000.0 / (xs[xs.len() - 1] - xs[0]) as f64;
        println!("beep: {:.0} ms, ~{f:.0} Hz", (b - a) as f64 / 48.0);
    }
}

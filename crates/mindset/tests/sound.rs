//! Sound subsystem tests, ported from Mindset_MiSTer `sim/tests/test_sound.py`
//! (same firmware snippets and the same pass bands).

use std::path::PathBuf;

use i186::bus::{Bus, LO};
use mindset::audio::FILTER_RATE;
use mindset::timing::TU_SNDMCU;
use mindset::{Board, RomSet};

/// Advance the board by `ticks` 12 MHz clocks.
fn run(b: &mut Board, ticks: u64) {
    b.now += ticks * TU_SNDMCU;
    let t = b.now;
    b.sync(t);
}

/// Advance `ticks` and return the left/right outputs at the filter rate.
fn capture(b: &mut Board, ticks: u64) -> Vec<[i16; 2]> {
    b.audio.take_samples();
    run(b, ticks);
    b.audio.take_samples()
}

fn board_with(code: &[u8], stereo: bool) -> Board {
    let mut b = Board::new();
    b.stereo_en = stereo;
    b.snd.load_rom(code);
    b.stereo.load_rom(code);
    b.reset();
    b.audio.set_rate(FILTER_RATE);
    b
}

/// Host write + wait for the echo, like `write_ob`/`write_st`.
fn write_echo(b: &mut Board, base: u16, a0: u16, v: u8) {
    b.io_write(base + a0 * 2, LO, v as u16);
    for _ in 0..300 {
        run(b, 1);
        if b.io_read(base + 2, LO) & 1 != 0 {
            assert_eq!(b.io_read(base, LO) as u8, v);
            return;
        }
    }
    panic!("no echo from sound MCU at {base:04X}");
}

#[test]
fn mono_stereo_dacs_and_crosstalk() {
    // JNIBF self; IN A,DBB; JF1 vol; OUTL P1,A; JMP ack; vol: OUTL P2,A; ack: OUT DBB,A; JMP 0
    let code = [
        0xD6, 0x00, 0x22, 0x76, 0x08, 0x39, 0x04, 0x09, 0x3A, 0x02, 0x04, 0x00,
    ];
    let mut b = board_with(&code, true);
    run(&mut b, 30);
    assert!(
        !b.module_id_mode(),
        "System MCU idle: Slot 0 should be active"
    );

    write_echo(&mut b, 0x82A0, 0, 0xC0);
    write_echo(&mut b, 0x82A0, 1, 0x80);
    let s = *capture(&mut b, 6400).last().unwrap();
    assert!((7400..=8220).contains(&s[0]), "left {}", s[0]);
    assert_eq!(s[1], 0, "right crosstalk");

    write_echo(&mut b, 0x8080, 0, 0x40);
    write_echo(&mut b, 0x8080, 1, 0xFF);
    let s = *capture(&mut b, 6400).last().unwrap();
    assert!((7000..=7900).contains(&s[0]), "left {}", s[0]);
    assert!((-16400..=-14800).contains(&s[1]), "right {}", s[1]);

    // Without the module, right mirrors left.
    b.stereo_en = false;
    let s = *capture(&mut b, 64).last().unwrap();
    assert_eq!(s[0], s[1]);
}

#[test]
fn tdm_carrier_rejection() {
    // 9.52 kHz square between +24480 and -16320 (see test_sound.py).
    let code = [
        0x23, 0xFF, 0x3A, 0x23, 0xE0, 0x39, 0xB8, 0x12, 0xE8, 0x08, 0x23, 0x40, 0x39, 0xB8, 0x11,
        0xE8, 0x0F, 0x04, 0x03,
    ];
    let mut b = board_with(&code, false);
    run(&mut b, 16000);
    let s: Vec<i32> = capture(&mut b, 2520).iter().map(|x| x[0] as i32).collect();
    let avg = s.iter().sum::<i32>() as f64 / s.len() as f64;
    let pp = s.iter().max().unwrap() - s.iter().min().unwrap();
    assert!((3300.0..=4000.0).contains(&avg), "mixed average {avg}");
    assert!(pp < 400, "carrier ripple p-p {pp}");
}

#[test]
fn passband_2khz_and_dc_blocker() {
    let code_2k = [
        0x23, 0xFF, 0x3A, 0x23, 0xC0, 0x39, 0xB8, 0x61, 0xE8, 0x08, 0x23, 0x40, 0x39, 0xB8, 0x60,
        0xE8, 0x0F, 0x04, 0x03,
    ];
    let mut b = board_with(&code_2k, false);
    run(&mut b, 12800);
    let s: Vec<i32> = capture(&mut b, 6000).iter().map(|x| x[0] as i32).collect();
    let rms = (s.iter().map(|&v| (v * v) as f64).sum::<f64>() / s.len() as f64).sqrt();
    assert!(*s.iter().max().unwrap() > 14000 && *s.iter().min().unwrap() < -14000);
    assert!(rms > 11000.0, "2 kHz rms {rms}");

    let code_dc = [0x23, 0x00, 0x39, 0x23, 0xDD, 0x3A, 0x04, 0x06];
    let mut b = board_with(&code_dc, false);
    let first = capture(&mut b, 6400).last().unwrap()[0];
    assert!(first < -24000, "initial step {first}");
    let settled = capture(&mut b, 240_000).last().unwrap()[0];
    assert!((settled as i32).abs() < 6000, "DC blocker left {settled}");
}

fn boot_rom() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("MINDSET_BOOT_ROM") {
        return Some(p.into());
    }
    let p =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../Mindset_MiSTer/secret/boot.rom");
    p.is_file().then_some(p)
}

/// The real Sound MCU firmware, programmed as the BIOS PC-speaker emulation
/// does: a 1000 Hz beep comes out at ~985 Hz with the 12 MHz crystal.
#[test]
fn real_firmware_pc_speaker_pitch() {
    let Some(mut b) = real_firmware() else {
        return;
    };
    let inc = 0x7701DC / 1193u32;
    poke(&mut b, 0x00, inc as u8);
    poke(&mut b, 0x01, (inc >> 8) as u8);
    poke(&mut b, 0x1C, 0xFF);
    poke(&mut b, 0x50, 0x01);
    run(&mut b, 240_000);

    let s: Vec<i32> = capture(&mut b, 720_000)
        .iter()
        .map(|x| x[0] as i32)
        .collect();
    let (freq, peak) = pitch(&s);
    eprintln!("real firmware PC-speaker tone: {freq:.1} Hz (peak {peak})");
    assert!((965.0..=1005.0).contains(&freq), "{freq:.1} Hz");
}

/// The real Sound MCU firmware after 20,000 ticks, and its host protocol:
/// a write to the command port (0x82A2) sets the firmware's RAM pointer,
/// a data write (0x82A0) stores through it.
fn real_firmware() -> Option<Board> {
    let Some(path) = boot_rom() else {
        eprintln!("skipped: set MINDSET_BOOT_ROM to run");
        return None;
    };
    let roms = RomSet::from_boot_rom(&path).unwrap();
    let mut b = board_with(&roms.snd_mcu, false);
    run(&mut b, 20_000);
    Some(b)
}

fn host_write(b: &mut Board, a0: u16, v: u8) {
    host_write_at(b, 0x82A0, a0, v);
}

/// `host_write` to the CSP at `base` (0x82A0 on board, 0x8080 Slot 0).
fn host_write_at(b: &mut Board, base: u16, a0: u16, v: u8) {
    for _ in 0..100_000 {
        if b.io_read(base + 2, LO) & 2 == 0 {
            break;
        }
        run(b, 1);
    }
    b.io_write(base + a0 * 2, LO, v as u16);
    run(b, 1);
}

fn poke(b: &mut Board, addr: u8, v: u8) {
    host_write(b, 1, addr);
    host_write(b, 0, v);
}

fn poke_at(b: &mut Board, base: u16, addr: u8, v: u8) {
    host_write_at(b, base, 1, addr);
    host_write_at(b, base, 0, v);
}

/// Fundamental (rising crossings of +/-30% of the peak) and peak of `s`.
fn pitch(s: &[i32]) -> (f64, i32) {
    let peak = s.iter().map(|v| v.abs()).max().unwrap();
    let (hi, lo) = (peak * 3 / 10, -peak * 3 / 10);
    let (mut state, mut xs) = (0, Vec::new());
    for (i, &v) in s.iter().enumerate() {
        if v > hi && state != 1 {
            if state == -1 {
                xs.push(i);
            }
            state = 1;
        } else if v < lo {
            state = -1;
        }
    }
    assert!(xs.len() >= 10, "no tone (peak {peak})");
    let period = (xs[xs.len() - 1] - xs[0]) as f64 / (xs.len() - 1) as f64;
    (FILTER_RATE as f64 / period, peak)
}

/// Amplitude of the `hz` component of `s` (whole periods, filter rate).
fn fundamental(s: &[i32], hz: f64) -> f64 {
    let per = FILTER_RATE as f64 / hz;
    let n = ((s.len() as f64 / per).floor() * per) as usize;
    let (mut re, mut im) = (0.0, 0.0);
    for (i, &v) in s[..n].iter().enumerate() {
        let ph = std::f64::consts::TAU * hz * i as f64 / FILTER_RATE as f64;
        re += v as f64 * ph.cos();
        im += v as f64 * ph.sin();
    }
    2.0 * (re * re + im * im).sqrt() / n as f64
}

/// Mode 3 ("max voice", SET SOUND MODE BL=4 = firmware RAM 0x50 bit 2):
/// six ramp voices, a 16-bit phase accumulator each stepped once per
/// 80-cycle (10 kHz) loop, so pitch = count / 6.5536 as the developer's
/// guide (table 5-2) says. The six phase bytes take turns on the one DAC
/// for 8, 14, 12, 12, 12 and 22 of the 80 cycles, so voice 6 is louder
/// than voice 1: the integrating DAC has to see that.
#[test]
fn real_firmware_mode3_six_voices() {
    let Some(mut b) = real_firmware() else {
        return;
    };
    // Frequency count lo/hi addresses: voices 1-2 in register bank 0,
    // voices 3-6 at 0x20 + 4n (phase bytes in between).
    const FREQ: [(u8, u8); 6] = [
        (0x00, 0x01),
        (0x02, 0x03),
        (0x20, 0x22),
        (0x24, 0x26),
        (0x28, 0x2A),
        (0x2C, 0x2E),
    ];
    poke(&mut b, 0x1C, 0xFF); // the one volume register
    poke(&mut b, 0x50, 0x04);
    let mut amps = Vec::new();
    for (v, &(lo, hi)) in FREQ.iter().enumerate() {
        for &(l, h) in &FREQ {
            poke(&mut b, l, 0);
            poke(&mut b, h, 0);
        }
        let hz = 300.0 + 100.0 * v as f64;
        let count = (hz * 6.5536).round() as u16;
        poke(&mut b, lo, count as u8);
        poke(&mut b, hi, (count >> 8) as u8);
        run(&mut b, 240_000);
        let s: Vec<i32> = capture(&mut b, 720_000)
            .iter()
            .map(|x| x[0] as i32)
            .collect();
        let (f, _) = pitch(&s);
        let amp = fundamental(&s, hz);
        eprintln!(
            "mode 3 voice {}: {f:.1} Hz (count {count}), fundamental {amp:.0}",
            v + 1
        );
        assert!((f - hz).abs() < hz * 0.01, "voice {} at {f:.1} Hz", v + 1);
        assert_eq!(b.audio.ob.vol, 0xFF);
        amps.push(amp);
    }
    // Loudness follows each voice's share of the loop: 8, 14, 12, 12, 12
    // and 22 cycles.
    for (v, share) in [8.0, 14.0, 12.0, 12.0, 12.0, 22.0].iter().enumerate() {
        let r = amps[v] / amps[0] * 8.0 / share;
        assert!(
            (0.85..1.15).contains(&r),
            "voice {} level {r:.2} of its share",
            v + 1
        );
    }
}

/// Mode 4 ("see-through", BL=8 = RAM 0x50 bit 3): the firmware sets the
/// volume to 0x80 (the guide's "one-half the maximum volume") and copies
/// the last byte the CPU wrote to the command port (the guide's "CSP input
/// register": the CSP address + 2) to the DAC, every 6 cycles (7.5 us),
/// ~22 us after the write.
#[test]
fn real_firmware_mode4_see_through() {
    let Some(mut b) = real_firmware() else {
        return;
    };
    poke(&mut b, 0x50, 0x08);
    run(&mut b, 1000);
    assert_eq!(b.audio.ob.vol, 0x80);
    for v in [0x00u8, 0x40, 0xC0, 0xFF] {
        b.io_write(0x82A2, LO, v as u16);
        // Interrupt entry, the 8-cycle IBF handler and up to one 6-cycle
        // loop: ~18 cycles, the guide's "approximately 22 microseconds".
        run(&mut b, 300);
        assert_eq!(b.audio.ob.wave, v, "DAC did not follow {v:02X}");
    }
    // A 1 kHz square wave written straight to the port, as a program
    // playing samples would, comes out at 1 kHz.
    b.audio.take_samples();
    for i in 0..400 {
        b.io_write(0x82A2, LO, if i % 2 == 0 { 0xE0 } else { 0x20 });
        run(&mut b, 6000);
    }
    let s: Vec<i32> = b.audio.take_samples().iter().map(|x| x[0] as i32).collect();
    let (f, peak) = pitch(&s[s.len() / 4..]);
    eprintln!("mode 4 square: {f:.1} Hz, peak {peak}");
    assert!((f - 1000.0).abs() < 5.0, "{f:.1} Hz");
    // Writing the mode byte leaves see-through mode (each mode's loop
    // clears the byte on entry and polls it): here into mode 1's loop.
    poke(&mut b, 0x50, 0x01);
    run(&mut b, 20_000);
    assert!((0x17C..0x27C).contains(&b.snd.pc), "pc {:03X}", b.snd.pc);
}

/// The Stereo Sound Module (Slot 0, 0x8080) is a second CSP running the same
/// firmware (the module's ROM dump is 253006-001 too) on the right channel.
/// Here the on-board CSP plays a mode 3 voice on the left while the module,
/// in see-through mode, takes a square wave written straight to its input
/// register (module address + 2, as the guide says): no crosstalk either
/// way.
#[test]
fn real_firmware_stereo_module() {
    let Some(mut b) = real_firmware() else {
        return;
    };
    let roms = RomSet::from_boot_rom(&boot_rom().unwrap()).unwrap();
    b.stereo_en = true;
    b.stereo.load_rom(&roms.snd_mcu);
    b.reset();
    b.audio.set_rate(FILTER_RATE);
    run(&mut b, 20_000);

    poke(&mut b, 0x1C, 0xFF);
    let count = (500.0f64 * 6.5536).round() as u16;
    poke(&mut b, 0x2C, count as u8); // voice 6
    poke(&mut b, 0x2E, (count >> 8) as u8);
    poke(&mut b, 0x50, 0x04);
    poke_at(&mut b, 0x8080, 0x50, 0x08);
    run(&mut b, 20_000);
    assert_eq!(b.audio.st.vol, 0x80);

    b.audio.take_samples();
    for i in 0..400 {
        b.io_write(0x8082, LO, if i % 2 == 0 { 0xE0 } else { 0x20 });
        run(&mut b, 4800); // 1.25 kHz (not a harmonic of 500 Hz)
    }
    let out = b.audio.take_samples();
    let l: Vec<i32> = out[out.len() / 4..].iter().map(|x| x[0] as i32).collect();
    let r: Vec<i32> = out[out.len() / 4..].iter().map(|x| x[1] as i32).collect();
    let (fl, _) = pitch(&l);
    let (fr, _) = pitch(&r);
    eprintln!("stereo module: left {fl:.1} Hz, right {fr:.1} Hz");
    assert!((fl - 500.0).abs() < 5.0, "left {fl:.1} Hz");
    assert!((fr - 1250.0).abs() < 8.0, "right {fr:.1} Hz");
    // Each channel carries only its own CSP.
    assert!(fundamental(&l, 1250.0) < 50.0, "right leaks into left");
    assert!(fundamental(&r, 500.0) < 50.0, "left leaks into right");
    assert!(fundamental(&l, 500.0) > 1000.0 && fundamental(&r, 1250.0) > 1000.0);
}

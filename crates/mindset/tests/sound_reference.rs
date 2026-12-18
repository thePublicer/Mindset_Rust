//! Is the sound close to the real machine's? Runs Vyper's title music and
//! compares it with two recordings of a Mindset playing it: pitch, notes,
//! tempo, loudness and tone (ACCURACY.md "Vyper audio comparison").
//!
//! `cargo test --release -p mindset --test sound_reference -- --nocapture`
//! prints the measurements. `SOUND_AB=<dir>` also writes a WAV per recording
//! for listening: real on the left, emulator on the right.
//!
//! The recordings, the game and the ROM are not in the repo. They are found
//! beside it, or through `MINDSET_SOUND_REF` (one WAV of the title music),
//! `MINDSET_VYPER` and `MINDSET_BOOT_ROM`; without them this is skipped.

mod compare;

use std::path::PathBuf;

use compare::{compare, write_ab, Clip, BANDS};
use mindset::{Config, Machine, RomSet};

fn find(var: &str, beside_repo: &str) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(var) {
        return Some(p.into());
    }
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .join(beside_repo);
    p.is_file().then_some(p)
}

#[test]
fn vyper_title_music_matches_recordings() {
    let refs: Vec<PathBuf> = if std::env::var_os("MINDSET_SOUND_REF").is_some() {
        find("MINDSET_SOUND_REF", "").into_iter().collect()
    } else {
        ["vyper-good-1.wav", "vyper-good-2.wav"]
            .iter()
            .filter_map(|f| find("MINDSET_SOUND_REF", f))
            .collect()
    };
    let rom = find("MINDSET_BOOT_ROM", "Mindset_MiSTer/secret/boot.rom");
    let vyper = find(
        "MINDSET_VYPER",
        "mindset-c/mindset_examples/Mindset_software/vyper.imd",
    );
    let (Some(rom), Some(vyper), false) = (rom, vyper, refs.is_empty()) else {
        eprintln!("skipped: needs the boot ROM, vyper.imd and a recording (see the file's top)");
        return;
    };

    // The music starts ~19.5 s after power-on and loops every 14.8 s.
    let mut m = Machine::new(&RomSet::from_boot_rom(&rom).unwrap(), &Config::default());
    m.board.fdc.drives[0] = Some(mindset::fdc::Disk::load(&vyper).unwrap());
    m.board.audio.set_rate(48_000);
    for _ in 0..2600 {
        m.run_frame();
    }
    let emu = Clip {
        rate: 48_000.0,
        s: m.board
            .audio
            .take_samples()
            .iter()
            .map(|x| x[0] as f32)
            .collect(),
    };

    let mut wrong = Vec::new();
    for path in refs {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let real = Clip::load(&path).unwrap();
        let r = compare(&real, &emu).unwrap();
        eprintln!("{name} ({:.1} s):\n{r}", real.secs());
        if let Some(dir) = std::env::var_os("SOUND_AB") {
            let out = PathBuf::from(dir).join(format!("ab-{name}"));
            write_ab(&out, &real, &emu, &r).unwrap();
            eprintln!("  wrote {}\n", out.display());
        }
        let mut check = |ok: bool, what: &str| {
            if !ok {
                wrong.push(format!("{name}: {what}"));
            }
        };
        check(r.similarity > 0.8, "not the same music");
        check(r.cents.abs() < 8.0, "out of tune");
        check((r.tempo - 1.0).abs() < 0.005, "wrong tempo");
        check(r.jitter_ms < 30.0, "uneven timing");
        check(r.notes.0 > 0.9, "notes missing");
        check(r.notes.1 > 0.9, "notes that the real machine doesn't play");
        check(r.level_db < 1.5, "loudness changes differ");
        // Above 1 kHz the recordings are duller than the emulator, which may
        // be the capture or the real output stage, so it is only printed.
        for ((lo, hi), db) in BANDS.iter().zip(r.tone_db).take(3) {
            check(db.abs() < 3.0, &format!("{lo}-{hi} Hz is {db:+.1} dB off"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A made-up tune (two voices, a new chord every 0.25 s), with everything a
/// wrong emulator could change: tempo, tuning and one wrong voice.
fn tune(tempo: f64, cents: f64, wrong_voice: bool) -> Clip {
    const STEPS: [i32; 16] = [0, 7, 3, 10, 5, 12, 2, 8, 14, 1, 9, 4, 11, 6, 15, 3];
    let rate = 24_000.0;
    let mut ph = [0.0f64; 2];
    let s = (0..(8.0 * rate) as usize)
        .map(|n| {
            let i = (n as f64 / rate * tempo / 0.25) as usize;
            let step = STEPS[(i * 5 + i / 16) % 16] as f64;
            let semis = [step, step + if wrong_voice { 5.0 } else { 7.0 }];
            let mut v = 0.0;
            for (ph, semi) in ph.iter_mut().zip(semis) {
                *ph += 220.0 * 2f64.powf((semi + cents / 100.0) / 12.0) / rate;
                v += 4000.0 * (2.0 * ph.fract() - 1.0);
            }
            v as f32
        })
        .collect();
    Clip { rate, s }
}

#[test]
fn comparison_measures_known_differences() {
    let real = tune(1.0, 0.0, false);
    let r = compare(&real, &tune(1.0, 0.0, false)).unwrap();
    assert!(r.similarity > 0.999 && r.notes.0 > 0.99 && r.notes.1 > 0.99);
    assert!((r.tempo - 1.0).abs() < 1e-4 && r.cents.abs() < 0.1 && r.jitter_ms < 1.0);

    for tempo in [0.98, 1.01] {
        let r = compare(&real, &tune(tempo, 0.0, false)).unwrap();
        assert!((r.tempo - tempo).abs() < 0.002, "{tempo}: {r}");
        assert!(r.cents.abs() < 1.0, "{tempo}: {r}");
    }
    for cents in [-20.0, 10.0] {
        let r = compare(&real, &tune(1.0, cents, false)).unwrap();
        assert!((r.cents - cents).abs() < 1.5, "{cents}: {r}");
        assert!((r.tempo - 1.0).abs() < 0.002, "{cents}: {r}");
    }
    let r = compare(&real, &tune(1.0, 0.0, true)).unwrap();
    assert!(r.notes.0 < 0.9 && r.notes.1 < 0.9, "wrong voice: {r}");
}

//! Keyboard matrix scan timing of the real keyboard MCU firmware (i8749 at
//! 6 MHz). The matrix itself is combinational, as in the RTL and MAME, so the
//! scan timing comes entirely from the firmware; these numbers pin it.
//! Needs the boot ROM (`MINDSET_BOOT_ROM`, or `../Mindset_MiSTer/secret/boot.rom`).

use std::path::PathBuf;

use mindset::keyboard::{keys, Key, Typer};
use mindset::timing::TU_PER_SEC;
use mindset::{Config, Machine, RomSet};

fn boot_rom() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("MINDSET_BOOT_ROM") {
        return Some(p.into());
    }
    let p =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../Mindset_MiSTer/secret/boot.rom");
    p.is_file().then_some(p)
}

fn ms(tu: u64) -> f64 {
    tu as f64 * 1e3 / TU_PER_SEC as f64
}

/// What happened on the keyboard MCU's ports, in TU from the start.
#[derive(Default)]
struct Trace {
    /// Starts of a matrix pass (row 0 selected).
    scans: Vec<u64>,
    /// Ends of a matrix pass (everything deselected after select line 11).
    scan_ends: Vec<u64>,
    /// Edges of the serial line (P2.6) into the System MCU.
    tx: Vec<u64>,
}

/// Run `dur` TU, pressing A at `press` and releasing it at `release`.
fn trace(m: &mut Machine, dur: u64, press: u64, release: u64) -> Trace {
    let t0 = m.now();
    let mut tr = Trace::default();
    let (mut p1, mut p2) = (m.board.kbd.p1, m.board.kbd.p2);
    let (mut down, mut up) = (false, false);
    while m.now() - t0 < dur {
        let t = m.now() - t0;
        if !down && t >= press {
            m.board.keys.set(keys::A, true);
            down = true;
        }
        if !up && t >= release {
            m.board.keys.set(keys::A, false);
            up = true;
        }
        m.step();
        let t = m.now() - t0;
        let (q1, q2) = (m.board.kbd.p1, m.board.kbd.p2);
        // Select lines 0-7 are P1, 8-11 are P2.0-3 (low-active); the
        // firmware walks all twelve (rows 0-10 and select line 11).
        if q1 == 0xFE && q2 & 0xF == 0xF && p1 != 0xFE {
            tr.scans.push(t);
        }
        if q1 == 0xFF && q2 & 0xF == 0xF && p1 == 0xFF && p2 & 0xF == 0x7 {
            tr.scan_ends.push(t);
        }
        if (q2 ^ p2) & 0x40 != 0 {
            tr.tx.push(t);
        }
        (p1, p2) = (q1, q2);
    }
    tr
}

fn booted() -> Option<Machine> {
    let Some(path) = boot_rom() else {
        eprintln!("skipped: set MINDSET_BOOT_ROM to run");
        return None;
    };
    let roms = RomSet::from_boot_rom(&path).unwrap();
    let mut m = Machine::new(&roms, &Config::default());
    for _ in 0..300 {
        m.run_frame();
    }
    Some(m)
}

#[test]
fn matrix_scan_period_and_length() {
    let Some(mut m) = booted() else { return };
    let tr = trace(&mut m, TU_PER_SEC / 5, u64::MAX, u64::MAX);
    assert!(tr.scans.len() >= 15, "{} scans", tr.scans.len());
    // A full pass of the eleven rows every 12.1 ms, ~45 us per row.
    for w in tr.scans.windows(2) {
        let p = ms(w[1] - w[0]);
        assert!((12.0..12.2).contains(&p), "scan period {p:.3} ms");
    }
    assert!(tr.scan_ends.len() >= 15, "{} scan ends", tr.scan_ends.len());
    for s in &tr.scans {
        let Some(e) = tr.scan_ends.iter().find(|&e| e > s) else {
            continue;
        };
        let len = ms(e - s);
        assert!((0.5..0.6).contains(&len), "scan length {len:.3} ms");
    }
    // Nothing pressed: nothing sent.
    assert!(tr.tx.is_empty(), "idle keyboard sent {:?}", tr.tx);
}

#[test]
fn key_is_sent_after_one_scan() {
    let Some(mut m) = booted() else { return };
    let s = TU_PER_SEC;
    let (press, release) = (s / 20, s / 8);
    let tr = trace(&mut m, s / 5, press, release);
    // No debounce beyond the scan interval: the first pass that sees the
    // change is followed ~2 ms later (two rows re-read, then the code) by
    // the start of the serial transfer.
    for (what, at) in [("press", press), ("release", release)] {
        let scan = *tr.scans.iter().find(|&&t| t > at).unwrap();
        let first_tx = *tr.tx.iter().find(|&&t| t > at).unwrap();
        assert!(first_tx > scan, "{what}: sent before the scan saw it");
        let lag = ms(first_tx - scan);
        assert!(
            (1.8..2.3).contains(&lag),
            "{what}: sent {lag:.3} ms after the scan"
        );
        let total = ms(first_tx - at);
        assert!(total < 12.1 + 2.3, "{what}: {total:.3} ms to send");
    }
}

/// Key events the keyboard MCU sends while `seq` (ms, key, down) plays out
/// over one second: bursts of serial edges more than 3 ms apart.
fn events(m: &mut Machine, seq: &[(u64, Key, bool)]) -> Vec<f64> {
    let t0 = m.now();
    let mut p2 = m.board.kbd.p2;
    let mut i = 0;
    let mut bursts = Vec::new();
    let mut last = f64::MIN;
    while m.now() - t0 < TU_PER_SEC {
        while i < seq.len() && ms(m.now() - t0) >= seq[i].0 as f64 {
            m.board.keys.set(seq[i].1, seq[i].2);
            i += 1;
        }
        m.step();
        let q2 = m.board.kbd.p2;
        if (q2 ^ p2) & 0x40 != 0 {
            let t = ms(m.now() - t0);
            if t - last > 3.0 {
                bursts.push(t);
            }
            last = t;
        }
        p2 = q2;
    }
    bursts
}

/// The firmware ignores a key that completes a rectangle with two held
/// keys (it cannot tell the real key from the ghost), which is why the
/// matrix is modelled without diodes.
#[test]
fn firmware_ignores_ghosting_key() {
    use keys::{A, N, S, W};
    let hold = |third| {
        [
            (50, A, true),
            (150, S, true),
            (250, third, true),
            (450, third, false),
            (550, S, false),
            (650, A, false),
        ]
    };
    let Some(mut m) = booted() else { return };
    // W makes a rectangle with A and S (ghosting E): only A and S are sent.
    let ev = events(&mut m, &hold(W));
    assert_eq!(ev.len(), 4, "A, S, W held: {ev:?}");
    assert!(ev.iter().all(|&t| !(250.0..550.0).contains(&t)), "{ev:?}");
    // N makes none: all six presses and releases are sent.
    let ev = events(&mut m, &hold(N));
    assert_eq!(ev.len(), 6, "A, S, N held: {ev:?}");
    // With a diode per key, W is sent too.
    m.board.keys.ghosting = false;
    let ev = events(&mut m, &hold(W));
    assert_eq!(ev.len(), 6, "A, S, W held, diodes: {ev:?}");
}

/// Type 40 keys while the mouse moves in every frame. Counts how often the
/// firmware filled its queue, which empties it.
fn overruns(m: &mut Machine, wait_for_room: bool) -> u32 {
    let mut typer = Typer::default();
    typer.push(&"the quick brown fox ".repeat(2));
    let (mut lost, mut old) = (0, 0);
    for _ in 0..40 * 9 {
        typer.frame(&mut m.board.keys);
        if wait_for_room {
            m.board.mouse_motion(6, 3);
        } else {
            m.board.keys.mouse_move(6, 3);
        }
        let end = m.now() + TU_PER_SEC / 60;
        while m.now() < end {
            m.step();
            if let Some(n) = m.board.keyboard_backlog() {
                // It sends one byte at a time, so only a full queue drops from here to 0.
                lost += (n == 0 && old > 5) as u32;
                old = n;
            }
        }
    }
    lost
}

#[test]
fn moving_mouse_does_not_lose_keys() {
    let Some(mut m) = booted() else { return };
    assert!(
        overruns(&mut m, false) > 0,
        "the firmware itself loses keys"
    );
    let Some(mut m) = booted() else { return };
    assert_eq!(overruns(&mut m, true), 0);
}

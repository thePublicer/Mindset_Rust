//! Golden frames: known programs must still draw exactly the same pictures
//! after exactly as many instructions, and a machine that goes on from a save
//! state must stay equal to the one that was saved, to the last byte.
//!
//! A test that fails prints the lines for the `FRAMES` tables below and saves
//! its pictures (PPM) in `target/golden`. If the change is meant, look at them
//! and copy the lines; otherwise something broke.
//!
//! The ROMs and disks are not in the repo. They are found beside it, or in the
//! folders `MINDSET_ROMS` (boot.rom, mindset2.rom, the hard disk cartridge) and
//! `MINDSET_DISKS`; a test whose files are missing is skipped.

use std::path::{Path, PathBuf};

use mindset::fdc::Disk;
use mindset::keyboard::Typer;
use mindset::sasi::HardDisk;
use mindset::vdp::{H_VIS, V_VIS};
use mindset::{Config, Machine, RomSet, Rtc};

/// Frame, instructions so far, checksum of the picture.
type Golden = (u64, u64, u64);

fn beside_repo(p: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").join(p)
}

fn find(name: &str) -> Option<PathBuf> {
    let var = |v: &str| std::env::var_os(v).map(PathBuf::from);
    let mut dirs = vec![
        var("MINDSET_ROMS").unwrap_or_else(|| beside_repo("Mindset_MiSTer/secret")),
        var("MINDSET_DISKS")
            .unwrap_or_else(|| beside_repo("mindset-c/mindset_examples/Mindset_software")),
    ];
    dirs.extend(std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Downloads/Mindset_Rust")));
    dirs.iter().map(|d| d.join(name)).find(|p| p.is_file())
}

/// A file's contents, or `None` (and a note) without it.
fn read(name: &str) -> Option<Vec<u8>> {
    let p = find(name);
    if p.is_none() {
        eprintln!("skipped: no {name} (see the top of tests/golden.rs)");
    }
    std::fs::read(p?).ok()
}

/// A disk image, if it is the one the values were made with.
fn disk(name: &str, checksum: u64) -> Option<Vec<u8>> {
    let d = read(name)?;
    let h = state::hash(&d);
    if h != checksum {
        eprintln!("skipped: another {name} (0x{h:016X})");
        return None;
    }
    Some(d)
}

/// A machine with a fixed clock.
fn machine(rom: &str) -> Option<Machine> {
    let roms = RomSet::from_boot_bytes(&read(rom)?).unwrap();
    let mut m = Machine::new(&roms, &Config::default());
    m.board.audio.set_rate(48_000);
    m.board.rtc = Some(Rtc {
        sec: 0,
        min: 0,
        hour: 0,
        dow: 3,
        day: 1,
        month: 1,
        year: 85,
    });
    Some(m)
}

fn with_floppy(rom: &str, image: &str, checksum: u64) -> Option<Machine> {
    let mut m = machine(rom)?;
    m.board.fdc.drives[0] = Some(Disk::from_imd(&disk(image, checksum)?).unwrap());
    Some(m)
}

fn with_hard_disk(rom: &str, cart: bool) -> Option<Machine> {
    let mut m = machine(rom)?;
    if cart {
        let lo = read("Mindset-HardDisk-Cart-LO-U3-27C64-A900.bin")?;
        let hi = read("Mindset-HardDisk-Cart-HI-U1-27C64-0375.bin")?;
        let rom = mindset::cart::interleave(&lo, &hi);
        m.board.carts[0].load_rom(&rom).unwrap();
    }
    let mut hd = HardDisk::new(disk("test_c_boot.hdv", 0x6D8867CBC35AAD9F)?, true);
    hd.drive_type = (!cart).then_some(0);
    m.board.sasi.disks[0] = Some(hd);
    Some(m)
}

fn picture_hash(m: &Machine) -> u64 {
    let bytes: Vec<u8> = m.frame().iter().flat_map(|p| p.to_le_bytes()).collect();
    state::hash(&bytes)
}

fn save_picture(name: &str, m: &Machine) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/golden");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    let mut out = format!("P6 {H_VIS} {V_VIS} 255\n").into_bytes();
    out.extend(m.frame().iter().flat_map(|p| p.to_be_bytes()[1..].to_vec()));
    std::fs::write(&path, out).unwrap();
    path
}

/// Run frames `from..to`, typing `keys` at their frames. Returns the sound.
fn run(
    m: &mut Machine,
    keys: &[(u64, &str)],
    from: u64,
    to: u64,
    mut at: impl FnMut(u64, &mut Machine),
) -> Vec<[i16; 2]> {
    let mut typer = Typer::default();
    let mut sound = Vec::new();
    for f in from..to {
        for (_, t) in keys.iter().filter(|(n, _)| *n == f) {
            assert!(typer.push(t).is_empty(), "no key for {t:?}");
        }
        typer.frame(&mut m.board.keys);
        m.run_frame();
        sound.extend(m.board.audio.take_samples());
        at(f + 1, m);
    }
    sound
}

/// Check the frames in `golden`; then load the state of frame `save_at` into
/// a new machine and go on from there.
fn check(
    name: &str,
    build: impl Fn() -> Option<Machine>,
    keys: &[(u64, &str)],
    save_at: u64,
    golden: &[Golden],
) {
    let Some(mut m) = build() else { return };
    let end = golden.last().unwrap().0;
    let mut got = Vec::new();
    let mut look = |f: u64, m: &mut Machine| {
        if golden.iter().any(|g| g.0 == f) {
            got.push((f, m.cpu.cpu.instructions, picture_hash(m)));
            if got.last() != golden.get(got.len() - 1) {
                let p = save_picture(&format!("{name}-{f}.ppm"), m);
                eprintln!("{name}: frame {f} changed: {}", p.display());
            }
        }
    };
    run(&mut m, keys, 0, save_at, &mut look);
    let saved = m.save_state();
    let sound = run(&mut m, keys, save_at, end, &mut look);

    let mut again = build().unwrap();
    again.load_state(saved.clone()).unwrap();
    assert!(again.save_state() == saved, "{name}: loading changed it");
    let sound_again = run(&mut again, keys, save_at, end, |_, _| {});
    assert!(sound == sound_again, "{name}: other sound after loading");
    assert!(
        m.save_state() == again.save_state(),
        "{name}: another machine after loading"
    );

    if got != golden {
        for (f, n, h) in &got {
            eprintln!("    ({f}, {n}, 0x{h:016X}),");
        }
        panic!("{name}: the pictures or instruction counts changed (lines above)");
    }
}

#[test]
fn dos() {
    const FRAMES: &[Golden] = &[
        (300, 2_854_567, 0x1FAEFE653B30B525),
        (1000, 7_634_299, 0x22E2A6D3F9660B25),
        (1800, 13_804_866, 0x5DA82A7247092B25),
        (2100, 16_214_686, 0x5DBECB44A5C97D25),
    ];
    let keys = [(1850, "a:\ndir\n")];
    check(
        "dos",
        || with_floppy("boot.rom", "dos.imd", 0x41926486E1205E4D),
        &keys,
        // In the middle of a disk access.
        1000,
        FRAMES,
    );
}

#[test]
fn hard_disk() {
    const FRAMES: &[Golden] = &[
        (1200, 11_821_137, 0xF416693D891C2525),
        (2400, 22_461_440, 0x713A454FF5A37525),
    ];
    let build = || with_hard_disk("boot.rom", true);
    check("hard-disk", build, &[], 1500, FRAMES);
}

#[test]
fn hard_disk_mindset2() {
    const FRAMES: &[Golden] = &[
        (1200, 12_184_251, 0x7C8914117E65E025),
        (2400, 23_018_275, 0x713A454FF5A37525),
    ];
    let build = || with_hard_disk("mindset2.rom", false);
    check("hard-disk-2", build, &[], 1500, FRAMES);
}

#[test]
fn chess() {
    const FRAMES: &[Golden] = &[
        (3000, 22_986_354, 0x9F6CCA24C96F8515),
        (5000, 40_996_888, 0x39627A09A1983585),
    ];
    let build = || with_floppy("boot.rom", "CHESS.IMD", 0x6AF5B49E0C4FE76D);
    check("chess", build, &[], 2500, FRAMES);
}

#[test]
fn vyper() {
    const FRAMES: &[Golden] = &[
        (1800, 14_843_506, 0xD8E4086EEFF4B76D),
        (5600, 41_839_311, 0xB7FAB9C72A3F3AB5),
        (6000, 45_295_750, 0x3CBF41E2699EDF55),
        (6150, 46_597_395, 0xAAED697237ADDD9D),
    ];
    let build = || with_floppy("boot.rom", "vyper.imd", 0x7C122DDA342AFF21);
    // A key starts the game; the state is from the middle of the flight,
    // while the blitter and the music play.
    check("vyper", build, &[(1850, " ")], 5700, FRAMES);
}

#[test]
fn a_state_needs_the_same_machine() {
    // No ROMs needed: this machine never runs.
    let roms = || RomSet {
        bios: vec![0; 0x8000],
        sys_mcu: vec![0; 0x800],
        snd_mcu: vec![0; 0x800],
        kbd_mcu: vec![0; 0x800],
    };
    let small = Config::default();
    let big = Config {
        ram_kb: Some(384),
        ..Config::default()
    };
    let mut m = Machine::new(&roms(), &small);
    m.board.ram[5] = 0x55;
    let good = m.save_state();

    let mut other = Machine::new(&roms(), &big);
    let e = other.load_state(good.clone()).unwrap_err();
    assert!(e.contains("amount of memory"), "{e}");
    let mut rom = roms();
    rom.bios[0] = 1;
    let e = Machine::new(&rom, &small).load_state(good.clone());
    assert!(e.unwrap_err().contains("system ROM"));

    // A damaged state leaves the machine alone.
    m.board.ram[5] = 0x66;
    let before = m.save_state();
    for n in [0, 3, 50, good.len() / 2, good.len() - 1] {
        assert!(m.load_state(good[..n].to_vec()).is_err());
        assert!(m.save_state() == before);
    }
    m.load_state(good).unwrap();
    assert_eq!(m.board.ram[5], 0x55);
}

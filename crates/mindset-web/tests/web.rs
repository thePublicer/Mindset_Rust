//! The browser interface, run as an ordinary program.
//!
//! The boot test needs `MINDSET_BOOT_ROM` or `../Mindset_MiSTer/secret/boot.rom`.

use mindset_web::*;

#[test]
fn files_go_in_and_out() {
    let mut w = Web::new();
    w.give(&[0; 100]);
    assert!(!power_on(&mut w, 48000, false, 0));
    w.give(&vec![7; 368_640]);
    insert_disk(&mut w, 1);
    assert!(!disk_changed(&w, 1) && !disk_changed(&w, 0));
    read_disk(&mut w, 1);
    assert_eq!(w.output(), vec![7; 368_640]);
    read_disk(&mut w, 0);
    assert_eq!(out_len(&w), 0);
    w.give(&[1; 0x20001]);
    assert!(!insert_cartridge(&mut w, 0));
    w.give(&[1; 0x8000]);
    assert!(insert_cartridge(&mut w, 0));
    key(&mut w, 200, 200, true); // must not panic
    type_char(&mut w, 0xD800);
}

#[test]
fn boots_and_keeps_disks() {
    let path = std::env::var("MINDSET_BOOT_ROM").unwrap_or_else(|_| {
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../Mindset_MiSTer/secret/boot.rom"
        )
        .into()
    });
    let Ok(rom) = std::fs::read(path) else {
        eprintln!("skipped: set MINDSET_BOOT_ROM to run");
        return;
    };
    let mut w = Web::new();
    w.give(&vec![7; 368_640]);
    insert_disk(&mut w, 0);
    w.give(&rom);
    assert!(power_on(&mut w, 48000, true, 384));
    let mut samples = 0;
    for _ in 0..60 {
        run_frame(&mut w);
        samples += sound_len(&w);
    }
    assert!((48_000..48_100).contains(&samples), "{samples}");
    assert!(w.instructions() > 100_000);
    read_disk(&mut w, 0);
    assert_eq!(out_len(&w), 368_640);
    record(&mut w, true);
    run_frame(&mut w);
    read_midi(&mut w);
    assert!(w.output().starts_with(b"MThd") && record_len(&w) == 0);
    record(&mut w, false);
    read_midi(&mut w);
    assert_eq!(out_len(&w), 0);
    get_nvram(&mut w);
    assert_eq!(out_len(&w), 32);
}

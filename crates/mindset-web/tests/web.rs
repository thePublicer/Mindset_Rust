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

/// A card stays in over a restart, and comes out as it went in.
#[test]
fn cards_go_in_and_out() {
    let mut w = Web::new();
    w.give(&[1; 700]);
    assert!(!insert_card(&mut w) && card_len(&w) == 0);
    w.give(&[]);
    assert!(!insert_card(&mut w) && read_card(&mut w).is_null());
    assert!(!new_card(&mut w, 32) && new_card(&mut w, 1));
    assert_eq!(card_len(&w), 1_032_192);
    w.give(&[9; 1024]);
    assert!(insert_card(&mut w) && !card_changed(&w));
    w.give(&vec![0; 0x9800]);
    assert!(power_on(&mut w, 48000, true, 0));
    assert_eq!(card_len(&w), 1024);
    eject_card(&mut w);
    assert_eq!(card_len(&w), 0);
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

/// `watch` finds a loop, the way into it, and a program that got lost.
#[test]
fn watches_programs() {
    let word = |d: &[u8], i: usize| u16::from_le_bytes([d[i], d[i + 1]]);
    let place = |d: &[u8]| (word(d, 18), word(d, 24));
    for (end, lost) in [(&[0xEB, 0xFE][..], false), (&[0xCD, 0x33], true)] {
        // FFFF:0 jumps to F800:0, which copies the program to 0000:0500 and
        // starts it: the BIOS itself is passed over. All vectors are 0.
        let mut bios = vec![0x90; 0x9800];
        let code = [
            0xFC, 0x31, 0xC0, 0x8E, 0xC0, 0x0E, 0x1F, 0xBE, 0x20, 0, 0xBF, 0, 5, 0xB9, 8, 0, 0xF3,
            0xA4, 0xEA, 0, 5, 0, 0,
        ];
        bios[..code.len()].copy_from_slice(&code);
        bios[0x20..0x23].copy_from_slice(&[0xB8, 0x34, 0x12]);
        bios[0x23..0x23 + end.len()].copy_from_slice(end);
        bios[0x7FF0..0x7FF5].copy_from_slice(&[0xEA, 0, 0, 0, 0xF8]);
        let mut w = Web::new();
        watch(&mut w, true);
        w.give(&bios);
        assert!(power_on(&mut w, 48000, false, 0));
        run_frame(&mut w);
        watch_steps(&mut w, 1);
        let steps = w.output().to_vec();
        assert!(steps.len() > 1000 * 38 && steps.len() % 38 == 0);
        watch_way(&mut w, 0x500, 0xF0000, 10);
        let way = w.output().to_vec();
        watch_stray(&mut w);
        let stray = w.output().to_vec();
        if lost {
            assert_eq!((stray.len(), place(&stray)), (76, (0, 0x503)));
            assert_eq!((word(&stray, 0), &stray[28..30]), (0x1234, end));
        } else {
            assert_eq!((place(&steps), stray.len()), ((0, 0x503), 0));
            assert_eq!((way.len(), place(&way)), (38, (0, 0x500)));
        }
        read_memory(&mut w);
        assert_eq!((out_len(&w), &w.output()[0x503..0x505]), (256 * 1024, end));
    }
}

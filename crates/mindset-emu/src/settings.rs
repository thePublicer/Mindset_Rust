//! Saved settings: a text file holding command-line options, one per line.
//!
//! `mindset` without options starts from this file, and the window's menu
//! writes it. Options for a single run (recording, scripting, debugging)
//! are never saved.

use std::path::{Path, PathBuf};

use mindset::Model;

use crate::Args;

/// The folder for the settings file and NVRAM files the menu creates.
pub fn dir() -> PathBuf {
    let var = |v: &str| std::env::var_os(v).filter(|s| !s.is_empty());
    let base = if cfg!(target_os = "macos") {
        var("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else if cfg!(windows) {
        var("APPDATA").map(PathBuf::from)
    } else {
        var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| var("HOME").map(|h| PathBuf::from(h).join(".config")))
    };
    base.unwrap_or_default().join("mindset")
}

pub fn default_path() -> PathBuf {
    dir().join("settings.txt")
}

fn home() -> Option<PathBuf> {
    let v = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(v)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// Where file lists start: the current folder, or the home folder when
/// started by the desktop (macOS starts apps in `/`).
pub fn start_dir() -> PathBuf {
    std::env::current_dir()
        .ok()
        .filter(|d| d.parent().is_some())
        .or_else(home)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// Where screenshots go: as `start_dir`, but Pictures instead of home.
pub fn picture_dir() -> PathBuf {
    let d = start_dir();
    let pictures = d.join("Pictures");
    if Some(&d) == home().as_ref() && pictures.is_dir() {
        return pictures;
    }
    d
}

/// Where videos go: as `start_dir`, but Movies (Videos) instead of home.
pub fn movie_dir() -> PathBuf {
    let d = start_dir();
    if Some(&d) == home().as_ref() {
        let movies = ["Movies", "Videos"].map(|n| d.join(n));
        if let Some(m) = movies.into_iter().find(|m| m.is_dir()) {
            return m;
        }
    }
    d
}

/// Where printed pages go when the menu fits the printer.
pub fn print_dir() -> PathBuf {
    picture_dir().join("Mindset Prints")
}

/// The options in a settings file, as command-line arguments.
pub fn parse(text: &str) -> Vec<String> {
    let mut v = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match line.split_once(' ') {
            Some((opt, val)) => v.extend([opt.to_string(), val.trim().to_string()]),
            None => v.push(line.to_string()),
        }
    }
    v
}

/// Saved paths must not depend on the folder the emulator is started from.
fn absolute(p: &Path) -> String {
    std::path::absolute(p)
        .unwrap_or_else(|_| p.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

/// Options that only take effect when the machine is built.
pub fn machine_options(a: &Args) -> Vec<String> {
    let mut v = Vec::new();
    for (opt, p) in [
        ("--bios", &a.bios),
        ("--rom-dir", &a.rom_dir),
        ("--nvram", &a.nvram),
        ("--hd", &a.hd),
        ("--cf", &a.cf),
        ("--cart1", &a.cart[0].rom),
        ("--cart2", &a.cart[1].rom),
    ] {
        if let Some(p) = p {
            v.push(format!("{opt} {}", absolute(p)));
        }
    }
    for (i, c) in a.cart.iter().enumerate() {
        let n = i + 1;
        for (half, p) in [("lo", &c.lo), ("hi", &c.hi)] {
            // One EPROM per 64 KB bank, comma separated.
            let list = p.as_ref().map(|p| {
                let l: Vec<String> = p
                    .to_string_lossy()
                    .split(',')
                    .map(|s| absolute(Path::new(s)))
                    .collect();
                l.join(",")
            });
            if let Some(l) = list {
                v.push(format!("--cart{n}-{half} {l}"));
            }
        }
        match (&c.nvram_file, c.nvram) {
            (Some(p), true) => v.push(format!("--cart{n}-nvram-file {}", absolute(p))),
            (None, true) => v.push(format!("--cart{n}-nvram")),
            _ => {}
        }
    }
    match a.model {
        Model::Auto => {}
        Model::M1001 => v.push("--m1001".into()),
        Model::Mindset2 => v.push("--mindset2".into()),
    }
    if let Some(kb) = a.ram_kb {
        v.push(format!("--ram {kb}"));
    }
    if let Some(p) = &a.printer {
        v.push(format!("--printer {}", absolute(p)));
    }
    if let Some(t) = a.hd_type {
        v.push(format!("--hd-type {t}"));
    }
    if a.cf.is_some() {
        v.push(format!("--cf-slot {}", a.cf_slot));
        if let Some((c, h, s)) = a.cf_chs {
            v.push(format!("--cf-chs {c},{h},{s}"));
        }
    }
    for (on, opt) in [
        (a.stereo, "--stereo"),
        (a.hd_readonly, "--hd-readonly"),
        (a.hd_ram, "--hd-ram"),
    ] {
        if on {
            v.push(opt.into());
        }
    }
    v
}

/// Everything worth keeping, one option per line.
pub fn options(a: &Args) -> Vec<String> {
    let mut v = machine_options(a);
    for (opt, p) in [("--floppy-a", &a.floppy[0]), ("--floppy-b", &a.floppy[1])] {
        if let Some(p) = p {
            v.push(format!("{opt} {}", absolute(p)));
        }
    }
    if let Some(g) = a.genlock.as_deref().filter(|g| *g != "-") {
        v.push(format!("--genlock {}", absolute(Path::new(g))));
    }
    if let Some(l) = &a.rs232 {
        v.push(format!("--rs232 {l}"));
        v.push(format!("--rs232-baud {}", a.rs232_baud));
    }
    v.push(format!("--scale {}", a.scale));
    v.push(format!("--volume {}", a.volume));
    v.push(format!("--beeper-hz {}", a.beeper_hz));
    v.push(format!(
        "--mouse-port {}",
        if a.mouse_on_a { "a" } else { "b" }
    ));
    for (on, opt) in [
        (a.save_disks, "--save-disks"),
        (a.composite, "--composite"),
        (a.no_ghosting, "--no-ghosting"),
        (a.mute, "--mute"),
    ] {
        if on {
            v.push(opt.into());
        }
    }
    v
}

pub fn save(path: &Path, a: &Args) -> std::io::Result<()> {
    if let Some(d) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(d)?;
    }
    let mut text = String::from(
        "# Mindset emulator settings: command-line options, one per line.\n\
         # Used when mindset is started without options.\n",
    );
    for o in options(a) {
        text.push_str(&o);
        text.push('\n');
    }
    std::fs::write(path, text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_args;

    #[test]
    fn options_round_trip() {
        let line = "--bios /r/boot rom.rom --mindset2 --ram 384 --stereo --nvram /n \
                    --cart1-lo /a,/b --cart1-hi /c,/d --cart2-nvram-file /v \
                    --floppy-a /f/my disk.imd --save-disks --hd /h.hdv --hd-type 2 --hd-ram \
                    --cf /my card.img --cf-slot 5 --cf-chs 612,4,17 \
                    --hd-readonly --printer /p/my pages --rs232 loopback --rs232-baud 1200 --genlock /g.png \
                    --composite --scale 2 --volume 40 --beeper-hz 1800 --mouse-port a \
                    --no-ghosting --mute";
        // Split at options only: two of the paths contain spaces.
        let text = line.replace(" --", "\n--");
        let a = parse_args(parse(&text)).unwrap();
        assert_eq!(a.bios.as_deref(), Some(Path::new("/r/boot rom.rom")));
        let out = options(&a);
        let mut got: Vec<&str> = out.iter().map(String::as_str).collect();
        let mut want: Vec<&str> = text.lines().map(str::trim).collect();
        got.sort();
        want.sort();
        #[cfg(unix)]
        assert_eq!(got, want);
        // And once more through the file format.
        assert_eq!(options(&parse_args(parse(&out.join("\n"))).unwrap()), out);
    }

    #[test]
    fn single_run_options_are_not_saved() {
        let a = ["--bios", "/b", "--wav", "/w", "--frames", "5", "--io-log"];
        let a = parse_args(a.map(String::from).to_vec()).unwrap();
        let text = options(&a).join("\n");
        assert!(!text.contains("wav") && !text.contains("frames") && !text.contains("log"));
    }
}

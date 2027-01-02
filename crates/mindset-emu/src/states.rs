//! Save state files: the machine's state (`mindset::state`), compressed,
//! after a few readable lines that say when it was made and which images were
//! in the drives.
//!
//! A state holds the disks too, so after loading an old one the emulator has
//! old versions of them. Nothing is lost by that: what the running machine
//! had changed is written first, a loaded disk is written only if a program
//! changes it afterwards, and then the file it replaces is kept as a backup
//! ([`write_image`]).

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use mindset::Machine;

use crate::{settings, Args};

pub const SLOTS: usize = 6;
const MAGIC: &str = "Mindset save state 1";

pub struct Saved {
    /// When, and what was running.
    pub label: String,
    floppy: [Option<PathBuf>; 2],
    hd: Option<PathBuf>,
    cf: Option<PathBuf>,
    data: Vec<u8>,
}

fn absolute(p: &Path) -> PathBuf {
    std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf())
}

fn name(p: &Path) -> String {
    p.file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

pub fn slot(n: usize) -> PathBuf {
    settings::dir().join(format!("states/slot{}.state", n + 1))
}

/// What each slot holds.
pub fn slots() -> [Option<String>; SLOTS] {
    std::array::from_fn(|n| {
        let mut f = BufReader::new(std::fs::File::open(slot(n)).ok()?);
        Some(header(&mut f).ok()?.label)
    })
}

/// The machine as it is now.
pub fn take(m: &mut Machine, args: &Args) -> Saved {
    let c = &args.cart;
    let what = [
        &args.floppy[0],
        &c[0].rom,
        &c[1].rom,
        &args.hd,
        &args.cf,
        &args.floppy[1],
    ];
    let what = what.into_iter().flatten().next();
    let when = chrono::Local::now().format("%Y-%m-%d %H:%M");
    Saved {
        label: match what {
            Some(p) => format!("{when}  {}", name(p)),
            None => when.to_string(),
        },
        floppy: [0, 1].map(|i| args.floppy[i].as_deref().map(absolute)),
        hd: args.hd.as_deref().map(absolute),
        cf: args.cf.as_deref().map(absolute),
        data: m.save_state(),
    }
}

/// The lines before the compressed part.
fn header(f: &mut impl BufRead) -> Result<Saved, String> {
    let mut s = Saved {
        label: String::new(),
        floppy: [None, None],
        hd: None,
        cf: None,
        data: Vec::new(),
    };
    for n in 0..16 {
        let mut line = Vec::new();
        // A file of another kind may have no line ends at all.
        let mut short = f.by_ref().take(8192);
        short.read_until(b'\n', &mut line).map_err(|e| e.to_string())?;
        let line = String::from_utf8_lossy(&line);
        let line = line.trim_end_matches('\n');
        if n == 0 && line != MAGIC {
            break;
        }
        match line.split_once(' ') {
            _ if n == 0 => {}
            Some(("label", v)) => s.label = v.into(),
            Some(("floppy-a", v)) => s.floppy[0] = Some(v.into()),
            Some(("floppy-b", v)) => s.floppy[1] = Some(v.into()),
            Some(("hd", v)) => s.hd = Some(v.into()),
            Some(("cf", v)) => s.cf = Some(v.into()),
            None if line.is_empty() => return Ok(s),
            _ => break,
        }
    }
    Err("not a save state of this emulator".into())
}

impl Saved {
    pub fn write(&self, path: &Path) -> Result<(), String> {
        let save = || -> std::io::Result<()> {
            if let Some(d) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
                std::fs::create_dir_all(d)?;
            }
            // The old state stays until the new one is complete.
            let mut part = path.as_os_str().to_owned();
            part.push(".part");
            let mut f = std::fs::File::create(&part)?;
            writeln!(f, "{MAGIC}\nlabel {}", self.label)?;
            for (k, p) in [
                ("floppy-a", &self.floppy[0]),
                ("floppy-b", &self.floppy[1]),
                ("hd", &self.hd),
                ("cf", &self.cf),
            ] {
                if let Some(p) = p {
                    writeln!(f, "{k} {}", p.display())?;
                }
            }
            writeln!(f)?;
            let mut z = flate2::write::ZlibEncoder::new(f, flate2::Compression::fast());
            z.write_all(&self.data)?;
            z.finish()?.sync_all()?;
            std::fs::rename(&part, path)
        };
        save().map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn read(path: &Path) -> Result<Saved, String> {
        let load = || -> Result<Saved, String> {
            let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
            let mut f = BufReader::new(f);
            let mut s = header(&mut f)?;
            flate2::bufread::ZlibDecoder::new(f)
                .read_to_end(&mut s.data)
                .map_err(|e| format!("damaged ({e})"))?;
            Ok(s)
        };
        load().map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Put the machine in this state. Returns the one it was in, to undo it.
    pub fn load(&self, m: &mut Machine, args: &mut Args) -> Result<Saved, String> {
        for (what, a, b) in [
            ("hard disk", &self.hd, &args.hd),
            ("CompactFlash card", &self.cf, &args.cf),
        ] {
            if let (Some(a), Some(b)) = (a, b) {
                if a.file_name() != b.file_name() {
                    return Err(format!(
                        "The state is from a machine with the {what} {}.",
                        name(a)
                    ));
                }
            }
        }
        // What has been done so far is not lost with the machine.
        crate::save_machine(args, m)?;
        if args.save_disks {
            for (p, d) in args.floppy.iter().zip(&mut m.board.fdc.drives) {
                if let (Some(p), Some(d)) = (p, d) {
                    crate::save_floppy(p, d)?;
                }
            }
        }
        let before = take(m, args);
        m.load_state(self.data.clone())
            .map_err(|e| format!("Not loaded: {e}."))?;
        for d in m.board.fdc.drives.iter_mut().flatten() {
            d.dirty = false;
        }
        let b = &mut m.board;
        for d in b.sasi.disks.iter_mut().chain([&mut b.ide.disk]).flatten() {
            d.dirty = false;
        }
        for c in &mut m.board.carts {
            c.dirty = false;
        }
        args.floppy = self.floppy.clone();
        let nvram = args.cart.iter().map(|c| &c.nvram_file);
        let disks = [&args.hd, &args.cf];
        protect(args.floppy.iter().chain(disks).chain(nvram).flatten());
        Ok(before)
    }

    /// Go back to the state that [`Saved::load`] returned.
    pub fn undo(&self, m: &mut Machine, args: &mut Args) -> Result<(), String> {
        m.load_state(self.data.clone())?;
        args.floppy = self.floppy.clone();
        Ok(())
    }
}

/// Images that came out of a loaded state: their files may be newer.
static PROTECTED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn protect<'a>(paths: impl Iterator<Item = &'a PathBuf>) {
    let mut l = PROTECTED.lock().unwrap();
    for p in paths.map(|p| absolute(p)) {
        if !l.contains(&p) {
            l.push(p);
        }
    }
}

/// Write a disk or NVRAM image. The first time after a state was loaded, the
/// file as it was is kept beside it.
pub fn write_image(path: &Path, data: &[u8]) -> Result<(), String> {
    let why = |e: std::io::Error| format!("{}: {e}", path.display());
    let mut l = PROTECTED.lock().unwrap();
    if let Some(i) = l.iter().position(|p| *p == absolute(path)) {
        if std::fs::read(path).is_ok_and(|old| old != data) {
            let mut to = path.as_os_str().to_owned();
            to.push(format!(
                ".{}.bak",
                chrono::Local::now().format("%Y%m%d-%H%M%S")
            ));
            std::fs::copy(path, &to).map_err(why)?;
            eprintln!("kept the newer image as {}", Path::new(&to).display());
        }
        l.remove(i);
    }
    std::fs::write(path, data).map_err(why)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(dir: &Path) -> (Args, Machine) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("boot.rom"), vec![0u8; 38 * 1024]).unwrap();
        std::fs::write(dir.join("c.hdv"), vec![0u8; 306 * 4 * 17 * 512]).unwrap();
        std::fs::write(dir.join("card.img"), vec![0u8; 1008 * 512]).unwrap();
        for (n, b) in [("a.img", 1u8), ("b.img", 2)] {
            std::fs::write(dir.join(n), vec![b; 368_640]).unwrap();
        }
        let p = |n: &str| dir.join(n).display().to_string();
        let v = vec![
            "--bios".into(),
            p("boot.rom"),
            "--hd".into(),
            p("c.hdv"),
            "--cf".into(),
            p("card.img"),
            "--floppy-a".into(),
            p("a.img"),
            "--cart2-nvram-file".into(),
            p("ram.nvram"),
            "--save-disks".into(),
        ];
        let args = crate::parse_args(v).unwrap();
        let mut m = crate::build(&args).unwrap();
        m.board.fdc.drives[0] = Some(crate::load_floppy(0, &dir.join("a.img")).unwrap());
        (args, m)
    }

    #[test]
    fn files_and_disks_survive_loading_a_state() {
        let dir = std::env::temp_dir().join(format!("mindset-states-{}", std::process::id()));
        let (mut args, mut m) = setup(&dir);
        let byte = |n: &str| std::fs::read(dir.join(n)).unwrap()[7];
        let c_writes = |m: &mut Machine, v: u8| {
            let d = m.board.sasi.disks[0].as_mut().unwrap();
            d.data[7] = v;
            d.dirty = true;
        };
        let cf_writes = |m: &mut Machine, v: u8| {
            let d = m.board.ide.disk.as_mut().unwrap();
            d.data[7] = v;
            d.dirty = true;
        };
        let baks = || {
            let all = std::fs::read_dir(&dir).unwrap().flatten();
            let mut v: Vec<PathBuf> = all.map(|e| e.path()).collect();
            v.retain(|p| p.extension().is_some_and(|x| x == "bak"));
            v
        };
        // Written today...
        m.board.ram[5] = 0x11;
        c_writes(&mut m, 0x21);
        let file = dir.join("s/x.state");
        take(&mut m, &args).write(&file).unwrap();
        assert!(!dir.join("s/x.state.part").exists());

        // ...more work follows, with another floppy in the drive.
        m.board.ram[5] = 0x12;
        c_writes(&mut m, 0x22);
        m.board.fdc.drives[0] = Some(crate::load_floppy(0, &dir.join("b.img")).unwrap());
        args.floppy[0] = Some(dir.join("b.img"));

        let s = Saved::read(&file).unwrap();
        assert!(s.label.ends_with("a.img"), "{}", s.label);
        let undo = s.load(&mut m, &mut args).unwrap();
        assert_eq!(m.board.ram[5], 0x11);
        assert_eq!(m.board.sasi.disks[0].as_ref().unwrap().data[7], 0x21);
        // The old floppy is back, and will not be written to b.img.
        assert_eq!(args.floppy[0], Some(dir.join("a.img")));
        assert_eq!(m.board.fdc.drives[0].as_ref().unwrap().data[0], 1);
        // The newer hard disk was written first. Just looking keeps it.
        assert_eq!(byte("c.hdv"), 0x22);
        crate::save_machine(&args, &mut m).unwrap();
        assert!(byte("c.hdv") == 0x22 && baks().is_empty());
        // Writing replaces it, and keeps a copy, once.
        c_writes(&mut m, 0x31);
        crate::save_machine(&args, &mut m).unwrap();
        assert_eq!(byte("c.hdv"), 0x31);
        c_writes(&mut m, 0x32);
        crate::save_machine(&args, &mut m).unwrap();
        let b = baks();
        assert_eq!(b.len(), 1, "{b:?}");
        assert_eq!(std::fs::read(&b[0]).unwrap()[7], 0x22);

        // The same for the CompactFlash card, which was empty in the state.
        cf_writes(&mut m, 0x41);
        s.load(&mut m, &mut args).unwrap();
        assert_eq!(m.board.ide.disk.as_ref().unwrap().data[7], 0);
        crate::save_machine(&args, &mut m).unwrap();
        assert_eq!(byte("card.img"), 0x41);
        cf_writes(&mut m, 0x42);
        crate::save_machine(&args, &mut m).unwrap();
        assert_eq!(byte("card.img"), 0x42);
        let kept = |p: &PathBuf| name(p).starts_with("card.img") && std::fs::read(p).unwrap()[7] == 0x41;
        assert!(baks().iter().any(kept));

        undo.undo(&mut m, &mut args).unwrap();
        assert_eq!(m.board.ram[5], 0x12);
        assert_eq!(args.floppy[0], Some(dir.join("b.img")));

        // Another card or hard disk, or no state at all: refused.
        let card = args.cf.replace(dir.join("other.img"));
        assert!(s.load(&mut m, &mut args).is_err());
        args.cf = card;
        args.hd = Some(dir.join("other.hdv"));
        assert!(s.load(&mut m, &mut args).is_err());
        assert!(Saved::read(&dir.join("a.img")).is_err());
        let mut cut = std::fs::read(&file).unwrap();
        cut.truncate(cut.len() - 9);
        std::fs::write(&file, cut).unwrap();
        assert!(Saved::read(&file).is_err());
        assert_eq!(m.board.ram[5], 0x12);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

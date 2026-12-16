//! `mindset` — command-line / windowed frontend.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use chrono::{Datelike, Local, NaiveDateTime, Timelike};
use mindset::timing::{TU_FRAME, TU_PER_SEC};
use mindset::vdp::{H_VIS, V_VIS};
use mindset::{Config, Machine, Model, RomSet, Rtc};

#[cfg(feature = "gamepad")]
mod gamepad;
#[cfg(feature = "window")]
mod pointer;
mod serial;
#[cfg(feature = "audio")]
mod sound;
mod videoin;
mod wav;
#[cfg(feature = "window")]
mod window;

const USAGE: &str = "\
Usage: mindset [OPTIONS]

ROMs (one of):
  --bios <boot.rom>     MiSTer-style 38 KB (M1001) or 70 KB (Mindset II) boot.rom
  --rom-dir <dir>       Directory with the MAME ROM files

Machine:
  --m1001               Force 256 KB RAM / 32 KB VRAM
  --mindset2            Force 512 KB RAM / 128 KB VRAM
  --ram 256|384|512     System RAM in KB (default: 256 on the M1001, 512 on the
                        Mindset II; the M1001 takes 384 KB at most, with a RAM
                        card in the rear expansion slots)
  --stereo              Fit the Slot 0 stereo sound module
  --rtc <time>          Real-time clock at power-on: host, or YYYY-MM-DDTHH:MM:SS
                        (default: host in a window, 1985-01-01T00:00:00 headless,
                        so headless runs are deterministic)
  --nvram <file>        Battery-backed System MCU NVRAM (32 bytes; created on exit)
  --cart1 <file>        Left cartridge ROM (0x80000, up to 128 KB)
  --cart1-lo <file>     ... or split even (LO) / odd (HI) EPROMs, e.g. the
  --cart1-hi <file>         Hard Disk BIOS cart (Mindset-HardDisk-Cart-LO/HI);
                          a comma list is one EPROM per 64 KB bank
  --cart1-nvram         Battery-backed RAM in Cart 1: 64 KB pure NVRAM if no ROM,
                        else 4 KB hybrid NVRAM at 0x90000
  --cart1-nvram-file <f> Load/save Cart 1 NVRAM (implies --cart1-nvram)
  --cart2 <file>        Right cartridge ROM (0xC0000, up to 128 KB; the Video
                          Titler: --cart2-lo rom2,rom1 --cart2-hi rom4,rom3)
  --cart2-lo/-hi <file> Split EPROMs for Cart 2
  --cart2-nvram         32 KB pure NVRAM, or 4 KB hybrid at 0xD0000
  --cart2-nvram-file <f> Load/save Cart 2 NVRAM (implies --cart2-nvram)
  --floppy-a <img>      Drive A: raw .IMG/.DSK (160 KB-1.44 MB) or ImageDisk .IMD
  --floppy-b <img>      Drive B:
  --save-disks          Write modified raw floppy images back on exit (IMD
                        disks take writes in memory only)
  --hd <img>            Slot 2 SASI hard disk C: (raw .hdv/.img; type from size:
                        <=12 MB 306x4x17, <=30 MB 612x4x17, else 841x8x17).
                        Written back on exit if changed
  --hd-readonly         Mount the hard disk write-protected
  --hd-type <0-7>       Drive type on the SASI module's DIP switches (default from the
                        size: 0, 2 or 3). The BIOSes read them differently:
                          type  HD BIOS cart (M1001)  Mindset II BIOS
                          0     306x4x17              306x4x17
                          1     306x4x17              (no hard disk)
                          2     612x4x17              306x8x17
                          3     841x8x17              306x12x17
                        so a disk formatted under one may not boot on the other
  --hd-ram              Blank, formatted RAM disk on the SASI module, lost on exit:
                        D: beside --hd (same drive type), else C: (type 0 unless
                        --hd-type). 10 MB for types 0-1, 16 MB for 2-3. The M1001
                        needs the Hard Disk BIOS cart, as for --hd
  --rs232 <link>        Fit the Slot 1 RS-232 module (INS8250 UART) with: none
                        (nothing plugged in), loopback (TXD->RXD, RTS->CTS,
                        DTR->DSR plug) or tcp:<port> (server on 127.0.0.1)
  --rs232-baud <n>      Baud rate of the TCP end, 8N1 (default 9600)

Run mode:
  --headless            No window
  --frames <n>          Stop after n frames (default: run until window closes; 300 headless)
  --screenshot <png>    Save the final frame as PNG
  --type <frame>:<text> Type text from that frame on (\\n = Return, \\e = Esc,
                        \\t = Tab); headless, repeatable
  --scale <n>           Window scale (default 1)
  --joy <frame>:<keys>  Set the joystick from that frame on: any of U D L R 1 2
                        (empty = centred); headless, repeatable
  --mute                No host audio output
  --beeper-hz <n>       Pitch of the on-board beeper (default 2400; 0 = silent).
                        It sounds only with Beeper On in System Configuration
  --wav <file>          Record the audio output to a 16-bit stereo WAV
  --composite           Show the composite (TV) output: NTSC colour encoded and
                        decoded, so fine patterns make artifact colours, steady with
                        fixed phase (INT EEh AH=06h AL bit 3), else alternating
  --genlock <src>       External video for genlock (INT EEh AH=06h): a .png still,
                        a raw RGB24 file of 752x480 frames (one per frame, looped)
                        or - for such a stream on stdin, e.g. from
                        ffmpeg -i in.mp4 -vf scale=752:480 -r 60 -f rawvideo -pix_fmt rgb24 -
                        Without it, transparent colours show black

Debug:
  --trace               Log every instruction (very slow)
  --trace-from <frame>  Start the instruction log at this frame (headless)
  --io-log              Log every I/O access
  --gcp-log             Log GCP blits
  --mouse <frame>:<dx>,<dy>[,<buttons>]
                        From that frame on, move the mouse dx,dy counts per frame
                        (dy positive = down) and hold buttons L and/or R; headless,
                        repeatable (e.g. 3000:4,0,L ... 3100:0,0)
  --mouse-port a|b      Controller port the mouse is in (default b; the joystick
                        is in the other). Programs that read only mouse A (INT EEh
                        AH=1Fh BX/CX, e.g. tschak909's MOUSE.EXE) need a
  --no-ghosting         Keyboard matrix with a diode per key (default: none, so a
                        key making a rectangle with two held ones ghosts the
                        fourth, and the keyboard firmware ignores it)
  --mouse-grab          Capture the mouse pointer at startup (window; otherwise click
                        the window to capture it, Ctrl+Shift+G to release; macOS and
                        Windows, elsewhere the pointer is followed while over the window)
  --pad-log             Print every gamepad -> joystick change (window)
  --rs232-log           Print bytes passing through the RS-232 TCP bridge
";

#[derive(Default)]
struct CartArgs {
    rom: Option<PathBuf>,
    lo: Option<PathBuf>,
    hi: Option<PathBuf>,
    nvram: bool,
    nvram_file: Option<PathBuf>,
}

fn slot(opt: &str) -> usize {
    usize::from(opt.starts_with("--cart2"))
}

struct Args {
    bios: Option<PathBuf>,
    rom_dir: Option<PathBuf>,
    model: Model,
    stereo: bool,
    nvram: Option<PathBuf>,
    cart: [CartArgs; 2],
    floppy: [Option<PathBuf>; 2],
    save_disks: bool,
    hd: Option<PathBuf>,
    hd_readonly: bool,
    hd_ram: bool,
    hd_type: Option<u8>,
    rs232: Option<String>,
    rtc: Option<String>,
    mouse_on_a: bool,
    beeper_hz: u32,
    ram_kb: Option<u32>,
    no_ghosting: bool,
    rs232_baud: u32,
    rs232_log: bool,
    headless: bool,
    frames: Option<u64>,
    screenshot: Option<PathBuf>,
    genlock: Option<String>,
    composite: bool,
    scale: usize,
    typing: Vec<(u64, String)>,
    joy: Vec<(u64, u8)>,
    mouse: Vec<(u64, MouseIn)>,
    mute: bool,
    wav: Option<PathBuf>,
    trace: bool,
    trace_from: Option<u64>,
    io_log: bool,
    gcp_log: bool,
    pad_log: bool,
    mouse_grab: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        bios: None,
        rom_dir: None,
        model: Model::Auto,
        stereo: false,
        nvram: None,
        cart: Default::default(),
        floppy: [None, None],
        save_disks: false,
        hd: None,
        hd_readonly: false,
        hd_ram: false,
        hd_type: None,
        rs232: None,
        rtc: None,
        mouse_on_a: false,
        beeper_hz: 2400,
        ram_kb: None,
        no_ghosting: false,
        rs232_baud: 9600,
        rs232_log: false,
        headless: false,
        frames: None,
        screenshot: None,
        genlock: None,
        composite: false,
        scale: 1,
        typing: Vec::new(),
        joy: Vec::new(),
        mouse: Vec::new(),
        mute: false,
        wav: None,
        trace: false,
        trace_from: None,
        io_log: false,
        gcp_log: false,
        pad_log: false,
        mouse_grab: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut val = |name: &str| it.next().ok_or_else(|| format!("{name} needs a value"));
        match arg.as_str() {
            "--bios" => a.bios = Some(val("--bios")?.into()),
            "--rom-dir" => a.rom_dir = Some(val("--rom-dir")?.into()),
            "--m1001" => a.model = Model::M1001,
            "--mindset2" => a.model = Model::Mindset2,
            "--ram" => {
                a.ram_kb = Some(match val("--ram")?.as_str() {
                    "256" => 256,
                    "384" => 384,
                    "512" => 512,
                    v => return Err(format!("--ram {v}: expected 256, 384 or 512")),
                })
            }
            "--stereo" => a.stereo = true,
            "--no-ghosting" => a.no_ghosting = true,
            "--nvram" => a.nvram = Some(val("--nvram")?.into()),
            "--cart1" | "--cart2" => a.cart[slot(&arg)].rom = Some(val(&arg)?.into()),
            "--cart1-lo" | "--cart2-lo" => a.cart[slot(&arg)].lo = Some(val(&arg)?.into()),
            "--cart1-hi" | "--cart2-hi" => a.cart[slot(&arg)].hi = Some(val(&arg)?.into()),
            "--cart1-nvram" | "--cart2-nvram" => a.cart[slot(&arg)].nvram = true,
            "--cart1-nvram-file" | "--cart2-nvram-file" => {
                let c = &mut a.cart[slot(&arg)];
                c.nvram = true;
                c.nvram_file = Some(val(&arg)?.into());
            }
            "--floppy-a" => a.floppy[0] = Some(val("--floppy-a")?.into()),
            "--floppy-b" => a.floppy[1] = Some(val("--floppy-b")?.into()),
            "--save-disks" => a.save_disks = true,
            "--hd" => a.hd = Some(val("--hd")?.into()),
            "--hd-readonly" => a.hd_readonly = true,
            "--hd-ram" => a.hd_ram = true,
            "--hd-type" => {
                a.hd_type = Some(
                    val("--hd-type")?
                        .parse()
                        .ok()
                        .filter(|&t: &u8| t <= 7)
                        .ok_or("--hd-type: expected 0-7")?,
                )
            }
            "--rtc" => a.rtc = Some(val("--rtc")?),
            "--mouse-port" => {
                a.mouse_on_a = match val("--mouse-port")?.to_ascii_lowercase().as_str() {
                    "a" => true,
                    "b" => false,
                    v => return Err(format!("--mouse-port: {v} (a or b)")),
                }
            }
            "--rs232" => a.rs232 = Some(val("--rs232")?),
            "--rs232-baud" => {
                a.rs232_baud = val("--rs232-baud")?
                    .parse()
                    .ok()
                    .filter(|&b| b > 0)
                    .ok_or("--rs232-baud: expected a positive number")?
            }
            "--rs232-log" => a.rs232_log = true,
            "--headless" => a.headless = true,
            "--frames" => {
                a.frames = Some(
                    val("--frames")?
                        .parse()
                        .map_err(|e| format!("--frames: {e}"))?,
                )
            }
            "--screenshot" => a.screenshot = Some(val("--screenshot")?.into()),
            "--genlock" => a.genlock = Some(val("--genlock")?),
            "--composite" => a.composite = true,
            "--scale" => {
                a.scale = val("--scale")?
                    .parse()
                    .map_err(|e| format!("--scale: {e}"))?
            }
            "--type" => {
                let v = val("--type")?;
                let (f, t) = v.split_once(':').ok_or("--type needs <frame>:<text>")?;
                let f = f.parse().map_err(|e| format!("--type frame: {e}"))?;
                let t = t
                    .replace("\\n", "\n")
                    .replace("\\e", "\x1b")
                    .replace("\\t", "\t");
                a.typing.push((f, t));
            }
            "--mouse" => a.mouse.push(parse_mouse(&val("--mouse")?)?),
            "--joy" => {
                use mindset::keyboard::joy;
                let v = val("--joy")?;
                let (f, t) = v.split_once(':').ok_or("--joy needs <frame>:<keys>")?;
                let f = f.parse().map_err(|e| format!("--joy frame: {e}"))?;
                let mut bits = 0;
                for c in t.chars() {
                    bits |= match c.to_ascii_uppercase() {
                        'U' => joy::UP,
                        'D' => joy::DOWN,
                        'L' => joy::LEFT,
                        'R' => joy::RIGHT,
                        '1' => joy::B1,
                        '2' => joy::B2,
                        _ => return Err(format!("--joy: unknown '{c}' (use U D L R 1 2)")),
                    };
                }
                a.joy.push((f, bits));
            }
            "--mute" => a.mute = true,
            "--beeper-hz" => {
                a.beeper_hz = val("--beeper-hz")?
                    .parse()
                    .ok()
                    .filter(|&h: &u32| h <= 20_000)
                    .ok_or("--beeper-hz: expected 0-20000")?
            }
            "--wav" => a.wav = Some(val("--wav")?.into()),
            "--trace" => a.trace = true,
            "--trace-from" => {
                a.trace_from = Some(
                    val("--trace-from")?
                        .parse()
                        .map_err(|e| format!("--trace-from: {e}"))?,
                )
            }
            "--io-log" => a.io_log = true,
            "--gcp-log" => a.gcp_log = true,
            "--pad-log" => a.pad_log = true,
            "--mouse-grab" => a.mouse_grab = true,
            "-h" | "--help" => {
                print!("{USAGE}");
                std::process::exit(0);
            }
            other => return Err(format!("unknown option {other}\n\n{USAGE}")),
        }
    }
    if a.bios.is_none() && a.rom_dir.is_none() {
        return Err(format!("no ROMs given\n\n{USAGE}"));
    }
    Ok(a)
}

/// Headless mouse input: per-frame motion and held buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MouseIn {
    dx: i32,
    dy: i32,
    left: bool,
    right: bool,
}

fn parse_mouse(v: &str) -> Result<(u64, MouseIn), String> {
    let bad = || format!("--mouse {v}: expected <frame>:<dx>,<dy>[,<L|R|LR>]");
    let (f, rest) = v.split_once(':').ok_or_else(bad)?;
    let f = f.parse().map_err(|_| bad())?;
    let mut it = rest.split(',');
    let mut num = || -> Result<i32, String> {
        it.next()
            .and_then(|s| s.trim().parse().ok())
            .filter(|n: &i32| n.abs() <= 127)
            .ok_or_else(bad)
    };
    let (dx, dy) = (num()?, num()?);
    let b = rest
        .splitn(3, ',')
        .nth(2)
        .unwrap_or("")
        .to_ascii_uppercase();
    if b.chars().any(|c| c != 'L' && c != 'R') {
        return Err(bad());
    }
    Ok((
        f,
        MouseIn {
            dx,
            dy,
            left: b.contains('L'),
            right: b.contains('R'),
        },
    ))
}

fn rtc_of<T: Datelike + Timelike>(t: T) -> Rtc {
    Rtc {
        sec: t.second() as u8,
        min: t.minute() as u8,
        hour: t.hour() as u8,
        dow: t.weekday().num_days_from_sunday() as u8 + 1,
        day: t.day() as u8,
        month: t.month() as u8,
        year: (t.year() % 100) as u8,
    }
}

pub fn save_png(path: &std::path::Path, frame: &[u32]) -> std::io::Result<()> {
    let f = std::fs::File::create(path)?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), H_VIS as u32, V_VIS as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().map_err(std::io::Error::other)?;
    let data: Vec<u8> = frame
        .iter()
        .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
        .collect();
    w.write_image_data(&data).map_err(std::io::Error::other)
}

fn run() -> Result<(), String> {
    let args = parse_args()?;
    let roms = match (&args.bios, &args.rom_dir) {
        (Some(p), _) => RomSet::from_boot_rom(p),
        (None, Some(d)) => RomSet::from_dir(d, args.model == Model::Mindset2),
        _ => unreachable!(),
    }
    .map_err(|e| e.to_string())?;

    let cfg = Config {
        model: args.model,
        stereo: args.stereo,
        ram_kb: args.ram_kb,
    };
    let mut m = Machine::new(&roms, &cfg);
    m.trace = args.trace;
    m.board.io_log = args.io_log;
    m.board.gcp.log = args.gcp_log;
    // Headless runs default to a fixed clock so they stay deterministic.
    let rtc = match args.rtc.as_deref() {
        Some("host") => rtc_of(Local::now()),
        Some(t) => rtc_of(
            NaiveDateTime::parse_from_str(t, "%Y-%m-%dT%H:%M:%S")
                .map_err(|e| format!("--rtc {t}: {e} (expected YYYY-MM-DDTHH:MM:SS or host)"))?,
        ),
        None if args.headless => rtc_of(
            NaiveDateTime::parse_from_str("1985-01-01T00:00:00", "%Y-%m-%dT%H:%M:%S").unwrap(),
        ),
        None => rtc_of(Local::now()),
    };
    m.board.rtc = Some(rtc);
    m.board.keys.mouse_on_a = args.mouse_on_a;
    m.board.audio.beeper_hz = args.beeper_hz;
    m.board.keys.ghosting = !args.no_ghosting;
    if let Some(p) = &args.nvram {
        if let Ok(d) = std::fs::read(p) {
            if d.len() >= 32 {
                let mut nv = [0u8; 32];
                nv.copy_from_slice(&d[..32]);
                m.board.sys_nvram = Some(nv);
            }
        }
    }
    let read = |p: &PathBuf| std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()));
    for (i, ca) in args.cart.iter().enumerate() {
        let cart = &mut m.board.carts[i];
        let rom = match (&ca.rom, &ca.lo, &ca.hi) {
            (Some(p), None, None) => Some(read(p)?),
            (None, Some(lo), Some(hi)) => {
                // A comma-separated list is one chip per 64 KB bank.
                let chips = |p: &PathBuf| -> Result<Vec<u8>, String> {
                    let mut v = Vec::new();
                    for part in p.to_string_lossy().split(',') {
                        v.extend(read(&PathBuf::from(part))?);
                    }
                    Ok(v)
                };
                Some(mindset::cart::interleave(&chips(lo)?, &chips(hi)?))
            }
            (None, None, None) => None,
            _ => {
                return Err(format!(
                    "cart{}: give either a ROM or both -lo and -hi",
                    i + 1
                ))
            }
        };
        if let Some(r) = rom {
            cart.load_rom(&r)
                .map_err(|e| format!("cart{}: {e}", i + 1))?;
        }
        cart.nvram_en = ca.nvram;
        if let Some(p) = &ca.nvram_file {
            if let Ok(d) = std::fs::read(p) {
                cart.load_nvram(&d);
            }
        }
        if cart.rom_loaded || cart.nvram_en {
            eprintln!(
                "Cart {}: {}{}",
                i + 1,
                if cart.rom_loaded { "ROM" } else { "" },
                match (cart.nvram_en, cart.rom_loaded) {
                    (false, _) => String::new(),
                    (true, false) => format!("{} KB NVRAM", cart.size() / 1024),
                    (true, true) => " + 4 KB NVRAM".into(),
                }
            );
        }
    }
    for (i, p) in args.floppy.iter().enumerate() {
        if let Some(p) = p {
            let d = mindset::fdc::Disk::load(p).map_err(|e| format!("{}: {e}", p.display()))?;
            eprintln!(
                "{}: {} ({}x{}x{}{}{})",
                if i == 0 { "A" } else { "B" },
                p.display(),
                d.cyls,
                d.heads,
                d.spt,
                if d.trk0_spt10 { ", track 0 x10" } else { "" },
                if d.trk40_key { ", track 40 key" } else { "" }
            );
            m.board.fdc.drives[i] = Some(d);
        }
    }
    if let Some(p) = &args.hd {
        let d = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
        if d.len() < 512 {
            return Err(format!("{}: too small for a hard disk image", p.display()));
        }
        let mut hd = mindset::sasi::HardDisk::new(d, args.hd_readonly);
        hd.drive_type = args.hd_type;
        eprintln!(
            "C: {} (SASI {}{})",
            p.display(),
            hd.type_name(),
            if hd.readonly { ", read-only" } else { "" }
        );
        m.board.sasi.disks[0] = Some(hd);
    }
    if args.hd_ram {
        use mindset::sasi::{HardDisk, CART_GEOMETRY, MINDSET2_GEOMETRY};
        let m2 = m.board.bios_64k;
        let disks = &mut m.board.sasi.disks;
        // The drives share the module's drive-type switches.
        let t = match &disks[0] {
            Some(hd) => hd.drive_type(),
            None => args.hd_type.unwrap_or(0),
        };
        let table = if m2 { &MINDSET2_GEOMETRY } else { &CART_GEOMETRY };
        let ram = HardDisk::ram(t, table)
            .filter(|_| !(m2 && t == 1))
            .ok_or(format!("--hd-ram: the BIOS has no drive type {t}"))?;
        let unit = usize::from(disks[0].is_some());
        eprintln!("{}: RAM disk (SASI type {t}), lost on exit", ["C", "D"][unit]);
        disks[unit] = Some(ram);
        if !m2 && m.board.carts.iter().all(|c| !c.rom_loaded) {
            eprintln!("--hd-ram: the M1001 needs the Hard Disk BIOS cart to see it");
        }
    }
    let mut bridge = None;
    if let Some(l) = &args.rs232 {
        use mindset::rs232::Link;
        let u = &mut m.board.rs232;
        u.enabled = true;
        u.set_host_baud(args.rs232_baud);
        u.link = match l.as_str() {
            "none" => Link::None,
            "loopback" => Link::Loopback,
            t if t.starts_with("tcp:") => {
                let port: u16 = t[4..]
                    .parse()
                    .map_err(|_| format!("--rs232 {t}: bad port"))?;
                bridge = Some(
                    serial::TcpBridge::open(port, args.rs232_log)
                        .map_err(|e| format!("--rs232 {t}: {e}"))?,
                );
                eprintln!(
                    "RS-232: listening on 127.0.0.1:{port} ({} baud 8N1)",
                    args.rs232_baud
                );
                Link::Host
            }
            t => {
                return Err(format!(
                    "--rs232 {t}: expected none, loopback or tcp:<port>"
                ))
            }
        };
    }
    eprintln!(
        "Mindset {}: {} KB RAM, {} KB VRAM, {} KB BIOS",
        if m.board.bios_64k {
            "II (M1500)"
        } else {
            "M1001"
        },
        m.board.ram_top / 1024,
        if m.board.vram_128k { 128 } else { 32 },
        roms.bios.len() / 1024
    );

    // Audio: the host device sets the sample rate; otherwise 48 kHz for
    // WAV capture, or no samples at all.
    #[cfg(feature = "audio")]
    let sound = if args.headless || args.mute {
        None
    } else {
        match sound::SoundOut::open() {
            Ok(s) => Some(s),
            Err(e) => {
                eprintln!("audio disabled: {e}");
                None
            }
        }
    };
    #[cfg(feature = "audio")]
    let host_rate = sound.as_ref().map(|s| s.rate);
    #[cfg(not(feature = "audio"))]
    let host_rate: Option<u32> = None;
    let rate = host_rate.unwrap_or(if args.wav.is_some() { 48_000 } else { 0 });
    m.board.audio.set_rate(rate);
    let mut wav = match &args.wav {
        Some(p) => {
            Some(wav::WavWriter::create(p, rate).map_err(|e| format!("{}: {e}", p.display()))?)
        }
        None => None,
    };

    m.board.vdp.composite = args.composite;
    let mut video_in = match &args.genlock {
        Some(spec) => Some(videoin::VideoIn::open(spec)?),
        None => None,
    };

    let start = Instant::now();
    if args.headless {
        let frames = args.frames.unwrap_or(300);
        let mut typer = mindset::keyboard::Typer::default();
        for f in 0..frames {
            if args.trace_from == Some(f) {
                m.trace = true;
            }
            for (_, t) in args.typing.iter().filter(|(at, _)| *at == f) {
                let bad = typer.push(t);
                if !bad.is_empty() {
                    eprintln!("--type: no key for {bad:?}");
                }
            }
            if let Some((_, mi)) = args.mouse.iter().rev().find(|(at, _)| *at <= f) {
                let k = &mut m.board.keys;
                k.mouse_move(mi.dx, mi.dy);
                k.mouse_left = mi.left;
                k.mouse_right = mi.right;
            }
            if let Some((_, j)) = args.joy.iter().rev().find(|(at, _)| *at == f) {
                m.board.keys.joystick = *j;
            }
            typer.frame(&mut m.board.keys);
            if let Some(b) = &mut bridge {
                b.pump(&mut m.board.rs232);
            }
            if let Some(v) = &mut video_in {
                v.feed(&mut m);
            }
            m.run_frame();
            let s = m.board.audio.take_samples();
            if let Some(w) = &mut wav {
                w.write(&s).map_err(|e| format!("wav: {e}"))?;
            }
        }
    } else {
        #[cfg(feature = "window")]
        window::run(
            &mut m,
            args.scale,
            args.frames,
            args.pad_log,
            args.mouse_grab,
            bridge.as_mut(),
            video_in.as_mut(),
            #[cfg(feature = "audio")]
            sound.as_ref(),
            &mut wav,
        )?;
        #[cfg(not(feature = "window"))]
        return Err("built without the `window` feature; use --headless".into());
    }
    let wall = start.elapsed().as_secs_f64();
    let emu = m.now() as f64 / TU_PER_SEC as f64;
    eprintln!(
        "{:.2} s emulated in {:.2} s ({:.0}% speed), {} frames, {} instructions, CS:IP={:04X}:{:04X}{}",
        emu,
        wall,
        100.0 * emu / wall.max(1e-9),
        m.now() / TU_FRAME,
        m.cpu.cpu.instructions,
        m.cpu.cpu.sregs[1],
        m.cpu.cpu.ip,
        if m.cpu.cpu.halted { " (HLT)" } else { "" }
    );
    let (y, g, r) = m.board.leds();
    eprintln!(
        "LEDs: yellow={y} green={g} red={r}; GCP blits: {}, CPU frame-buffer waits: {}",
        m.board.gcp.blits, m.board.gcp_fb_waits
    );
    eprintln!(
        "Display fetch waits: CPU {} clocks, GCP {} clocks",
        m.board.rp_cpu_clocks, m.board.rp_gcp_clocks
    );

    if let (Some(w), Some(p)) = (wav, &args.wav) {
        w.finish().map_err(|e| format!("{}: {e}", p.display()))?;
        eprintln!("saved {}", p.display());
    }
    if let Some(p) = &args.screenshot {
        save_png(p, m.frame()).map_err(|e| format!("{}: {e}", p.display()))?;
        eprintln!("saved {}", p.display());
    }
    if args.save_disks {
        for (i, p) in args.floppy.iter().enumerate() {
            if let (Some(p), Some(d)) = (p, &m.board.fdc.drives[i]) {
                if d.dirty && d.imd {
                    eprintln!(
                        "not saved: {} (IMD images are not written back)",
                        p.display()
                    );
                } else if d.dirty && !d.write_protect {
                    std::fs::write(p, &d.data).map_err(|e| format!("{}: {e}", p.display()))?;
                    eprintln!("wrote {}", p.display());
                }
            }
        }
    }
    if let (Some(p), Some(hd)) = (&args.hd, &m.board.sasi.disks[0]) {
        if hd.dirty {
            std::fs::write(p, &hd.data).map_err(|e| format!("{}: {e}", p.display()))?;
            eprintln!("wrote {}", p.display());
        }
    }
    for (i, ca) in args.cart.iter().enumerate() {
        if let (Some(p), Some(nv)) = (&ca.nvram_file, m.board.carts[i].nvram()) {
            std::fs::write(p, nv).map_err(|e| format!("{}: {e}", p.display()))?;
        }
    }
    if let Some(p) = &args.nvram {
        std::fs::write(p, m.board.sys_nvram_snapshot())
            .map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_option() {
        let m = |dx, dy, left, right| MouseIn {
            dx,
            dy,
            left,
            right,
        };
        assert_eq!(parse_mouse("10:3,-2"), Ok((10, m(3, -2, false, false))));
        assert_eq!(parse_mouse("5:0,0,L"), Ok((5, m(0, 0, true, false))));
        assert_eq!(parse_mouse("5:1,1,rl"), Ok((5, m(1, 1, true, true))));
        assert!(parse_mouse("5:1").is_err());
        assert!(parse_mouse("5:200,0").is_err());
        assert!(parse_mouse("5:1,1,X").is_err());
    }
}

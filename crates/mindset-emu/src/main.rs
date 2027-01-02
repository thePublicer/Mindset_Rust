//! `mindset` — command-line / windowed frontend.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use chrono::{Datelike, Local, NaiveDateTime, Timelike};
use mindset::timing::{TU_FRAME, TU_PER_SEC};
use mindset::vdp::{H_VIS, V_VIS};
use mindset::fdc::Disk;
use mindset::{Config, Machine, Model, RomSet, Rtc};

#[cfg(feature = "gamepad")]
mod gamepad;
#[cfg(feature = "window")]
mod card;
#[cfg(feature = "window")]
mod debug;
#[cfg(feature = "window")]
mod menu;
#[cfg(feature = "window")]
mod menubar;
#[cfg(feature = "window")]
mod pointer;
#[cfg(feature = "window")]
mod screen;
mod printer;
mod serial;
#[cfg_attr(not(feature = "window"), allow(dead_code))]
mod settings;
#[cfg(feature = "audio")]
mod sound;
#[cfg_attr(not(feature = "window"), allow(dead_code))]
mod states;
mod video;
mod videoin;
mod wav;
#[cfg(feature = "window")]
mod window;

const USAGE: &str = "\
Usage: mindset [OPTIONS]

Without options, mindset starts with the settings saved from the window's menu
(Ctrl+Shift+M, or right-click while the mouse is not captured).

  --settings <file>     Start from this settings file (the menu saves to it);
                        options after it override or add to it

ROMs (one of; without them the window asks for a boot.rom):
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
  --cf <img>            CompactFlash module (XT-CF registers, module ID 1Dh) for the
                        XTIDE Universal BIOS cart; raw image, written back on
                        exit if changed
  --cf-slot <0-5>       Rear slot of that module (default 4)
  --cf-chs <c,h,s>      Geometry that the card reports (default n,16,63)
  --rs232 <link>        Fit the Slot 1 RS-232 module (INS8250 UART) with: none
                        (nothing plugged in), loopback (TXD->RXD, RTS->CTS,
                        DTR->DSR plug) or tcp:<port> (server on 127.0.0.1)
  --rs232-baud <n>      Baud rate of the TCP end, 8N1 (default 9600)
  --printer <folder>    Fit the printer module (Slot 3) with a dot-matrix printer
                        that understands Epson FX codes; every page becomes a PNG
                        in the folder. A name ending in .prn, .bin or .txt is a
                        file instead, for the bytes as they were sent

Run mode:
  --headless            No window
  --frames <n>          Stop after n frames (default: run until window closes; 300 headless)
  --screenshot <png>    Save the final frame as PNG
  --type <frame>:<text> Type text from that frame on (\\n = Return, \\e = Esc,
                        \\t = Tab); headless, repeatable
  --scale <n>           Window scale (default 1)
  --joy <frame>:<keys>  Set the joystick from that frame on: any of U D L R 1 2
                        (empty = centred); headless, repeatable
  --menu                Open the settings menu at startup
  --mute                No host audio output
  --volume <0-100>      Host volume in percent (default 100; --wav is unaffected)
  --beeper-hz <n>       Pitch of the on-board beeper (default 2400; 0 = silent).
                        It sounds only with Beeper On in System Configuration
  --wav <file>          Record the audio output to a 16-bit stereo WAV
  --video <file.mov>    Record the picture and the sound as a QuickTime movie
                        (H.264 with exact brightness, PCM sound; Ctrl+Shift+V in
                        the window). Big when much moves: up to 2 GB a minute
  --load-state <file>   Go on from a save state (made by the same version, with
                        the same ROMs, memory, modules and hard disk)
  --save-state <file>   Save the state at the end
  --midi <file>         Write down the notes that the sound chip plays, as a MIDI
                        file: one channel per voice, noise as a drum
  --composite           Show the composite (TV) output: NTSC colour encoded and
                        decoded, so fine patterns make artifact colours, steady with
                        fixed phase (INT EEh AH=06h AL bit 3), else alternating
  --genlock <src>       External video for genlock (INT EEh AH=06h): a .png still,
                        a raw RGB24 file of 752x480 frames (one per frame, looped)
                        or - for such a stream on stdin, e.g. from
                        ffmpeg -i in.mp4 -vf scale=752:480 -r 60 -f rawvideo -pix_fmt rgb24 -
                        Without it, transparent colours show black

Debug:
  --debug               Open the debug window at startup (memory and graphics;
                        Ctrl+Shift+D in the window)
  --debug-dump <folder> At the end, save the machine there: memory.bin (the 1 MB
                        that the processor sees), state.txt (registers, display,
                        palette, last blits), screen.png and graphics.png (the
                        debug window's graphics page)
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
                        the window to capture it, Ctrl+Shift+G to release; without an
                        X display on Linux the pointer is followed while over the
                        window)
  --menu-keys <keys>    Play keys in the window, 0.1 s each: m (open or close the
                        menu), u d l r (arrows), e (Enter), b (back), t (Tab),
                        . (wait 1 s). The menu ignores the real mouse and
                        keyboard until the last one
  --pad-log             Print every gamepad -> joystick change (window)
  --rs232-log           Print bytes passing through the RS-232 TCP bridge
";

#[derive(Clone, Default)]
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

#[derive(Clone)]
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
    cf: Option<PathBuf>,
    cf_slot: u8,
    cf_chs: Option<(u16, u8, u8)>,
    rs232: Option<String>,
    printer: Option<PathBuf>,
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
    volume: u32,
    /// Where the menu saves the settings.
    settings: PathBuf,
    wav: Option<PathBuf>,
    midi: Option<PathBuf>,
    video: Option<PathBuf>,
    load_state: Option<PathBuf>,
    save_state: Option<PathBuf>,
    trace: bool,
    trace_from: Option<u64>,
    io_log: bool,
    gcp_log: bool,
    pad_log: bool,
    mouse_grab: bool,
    menu: bool,
    menu_keys: String,
    debug: bool,
    debug_dump: Option<PathBuf>,
    /// Started from the saved settings (or nothing), e.g. by a double-click:
    /// problems are shown in the window, since there may be no terminal.
    saved_start: bool,
}

/// The command line, with the settings file (if one applies) put first.
fn command_line() -> Result<(Vec<String>, bool), String> {
    let mut v: Vec<String> = std::env::args().skip(1).collect();
    let file = match v.iter().position(|a| a == "--settings") {
        Some(i) if i + 1 < v.len() => PathBuf::from(&v[i + 1]),
        None if v.is_empty() => settings::default_path(),
        _ => return Ok((v, false)),
    };
    match std::fs::read_to_string(&file) {
        Ok(t) => {
            eprintln!("Settings: {}", file.display());
            v.splice(0..0, settings::parse(&t));
            Ok((v, true))
        }
        // Not saved yet.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((v, true)),
        Err(e) => Err(format!("{}: {e}", file.display())),
    }
}

fn parse_args(args: Vec<String>) -> Result<Args, String> {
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
        cf: None,
        cf_slot: CF_SLOT,
        cf_chs: None,
        rs232: None,
        printer: None,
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
        volume: 100,
        settings: settings::default_path(),
        wav: None,
        midi: None,
        video: None,
        load_state: None,
        save_state: None,
        trace: false,
        trace_from: None,
        io_log: false,
        gcp_log: false,
        pad_log: false,
        mouse_grab: false,
        menu: false,
        menu_keys: String::new(),
        debug: false,
        debug_dump: None,
        saved_start: false,
    };
    let mut it = args.into_iter();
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
            "--cf" => a.cf = Some(val("--cf")?.into()),
            "--cf-slot" => {
                a.cf_slot = val("--cf-slot")?
                    .parse()
                    .ok()
                    .filter(|s| *s < 6)
                    .ok_or("--cf-slot: expected 0-5")?
            }
            "--cf-chs" => {
                let v = val("--cf-chs")?;
                let p: Vec<u16> = v.split(',').filter_map(|n| n.parse().ok()).collect();
                a.cf_chs = match p[..] {
                    [c, h @ 1..=16, s @ 1..=63] if c > 0 => Some((c, h as u8, s as u8)),
                    _ => return Err("--cf-chs: expected cylinders,heads,sectors".into()),
                }
            }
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
            "--printer" => a.printer = Some(val("--printer")?.into()),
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
            "--volume" => {
                a.volume = val("--volume")?
                    .parse()
                    .ok()
                    .filter(|v| *v <= 100)
                    .ok_or("--volume: expected 0-100")?
            }
            "--settings" => a.settings = val("--settings")?.into(),
            "--beeper-hz" => {
                a.beeper_hz = val("--beeper-hz")?
                    .parse()
                    .ok()
                    .filter(|&h: &u32| h <= 20_000)
                    .ok_or("--beeper-hz: expected 0-20000")?
            }
            "--wav" => a.wav = Some(val("--wav")?.into()),
            "--midi" => a.midi = Some(val("--midi")?.into()),
            "--video" => a.video = Some(val("--video")?.into()),
            "--load-state" => a.load_state = Some(val("--load-state")?.into()),
            "--save-state" => a.save_state = Some(val("--save-state")?.into()),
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
            "--menu" => a.menu = true,
            "--debug" => a.debug = true,
            "--debug-dump" => a.debug_dump = Some(val("--debug-dump")?.into()),
            "--menu-keys" => {
                a.menu_keys = val("--menu-keys")?;
                if let Some(c) = a.menu_keys.chars().find(|c| !"mudlrebt.".contains(*c)) {
                    return Err(format!("--menu-keys: unknown '{c}' (use m u d l r e b t .)"));
                }
            }
            "-h" | "--help" => {
                print!("{USAGE}");
                std::process::exit(0);
            }
            other => return Err(format!("unknown option {other}\n\n{USAGE}")),
        }
    }
    let window = cfg!(feature = "window") && !a.headless;
    if a.bios.is_none() && a.rom_dir.is_none() && !window {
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
    save_picture(path, frame, H_VIS, V_VIS)
}

/// Save the machine's memory and state as files in a folder.
fn dump(dir: &Path, m: &Machine) -> Result<(), String> {
    let save = || -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        std::fs::write(dir.join("memory.bin"), mindset::debug::memory(m))?;
        std::fs::write(dir.join("state.txt"), mindset::debug::report(m))?;
        #[cfg(feature = "window")]
        save_picture(
            &dir.join("graphics.png"),
            &debug::graphics(m),
            debug::W,
            debug::H,
        )?;
        save_png(&dir.join("screen.png"), m.frame())
    };
    save().map_err(|e| format!("{}: {e}", dir.display()))?;
    eprintln!("saved {}", dir.display());
    Ok(())
}

fn save_picture(path: &Path, frame: &[u32], w: usize, h: usize) -> std::io::Result<()> {
    let f = std::fs::File::create(path)?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().map_err(std::io::Error::other)?;
    let data: Vec<u8> = frame
        .iter()
        .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
        .collect();
    w.write_image_data(&data).map_err(std::io::Error::other)
}

/// The rear slot that the CompactFlash module is in by default.
const CF_SLOT: u8 = 4;

impl Args {
    /// Which rear slots have one of Mindset's own modules.
    fn taken_slots(&self) -> [bool; 6] {
        [
            self.stereo,
            self.rs232.is_some(),
            self.hd.is_some() || self.hd_ram,
            self.printer.is_some(),
            false,
            false,
        ]
    }
}

/// The options without anything that needs a file: the machine that stands
/// still behind the menu until a system ROM is chosen. Its own options must
/// name no disk or NVRAM, or they would be overwritten on exit.
fn blank(args: &Args) -> Args {
    Args {
        bios: None,
        rom_dir: None,
        nvram: None,
        cart: Default::default(),
        floppy: [None, None],
        hd: None,
        hd_ram: false,
        cf: None,
        ..args.clone()
    }
}

/// Build the machine the options describe, with its cartridges and hard
/// disks but without floppies or a sample rate.
fn build(args: &Args) -> Result<Machine, String> {
    let roms = match (&args.bios, &args.rom_dir) {
        (Some(p), _) => RomSet::from_boot_rom(p),
        (None, Some(d)) => RomSet::from_dir(d, args.model == Model::Mindset2),
        // See `blank`: such a machine is never run.
        (None, None) => Ok(RomSet {
            bios: vec![0; 0x8000],
            sys_mcu: vec![0; 0x800],
            snd_mcu: vec![0; 0x800],
            kbd_mcu: vec![0; 0x800],
        }),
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
        if let Some(p) = ca.nvram_file.as_ref().filter(|_| ca.nvram) {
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
    if let Some(p) = &args.cf {
        let d = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
        if d.len() < 512 || d.len() % 512 != 0 {
            return Err(format!("{}: not a raw disk image", p.display()));
        }
        if args.taken_slots()[args.cf_slot as usize] {
            return Err(format!("--cf-slot {}: the slot has another module", args.cf_slot));
        }
        let ide = &mut m.board.ide;
        ide.slot = args.cf_slot;
        ide.chs = args
            .cf_chs
            .unwrap_or_else(|| mindset::ide::default_chs((d.len() / 512) as u32));
        eprintln!("CompactFlash: {} (slot {}, {:?})", p.display(), ide.slot, ide.chs);
        ide.disk = Some(mindset::sasi::HardDisk::new(d, false));
        ide.reset(0);
    }
    if args.rs232.is_some() {
        m.board.rs232.enabled = true;
        serial::plug(&mut m.board.rs232, args)?;
    }
    m.board.printer.enabled = args.printer.is_some();
    m.board.vdp.composite = args.composite;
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
    Ok(m)
}

/// Load a floppy image and say what it is.
fn load_floppy(drive: usize, p: &Path) -> Result<Disk, String> {
    let d = Disk::load(p).map_err(|e| format!("{}: {e}", p.display()))?;
    eprintln!(
        "{}: {} ({}x{}x{}{}{}{})",
        ["A", "B"][drive],
        p.display(),
        d.cyls,
        d.heads,
        d.spt,
        if d.trk0_spt10 { ", track 0 x10" } else { "" },
        if d.trk40_key { ", track 40 key" } else { "" },
        if d.tracks.is_some() { ", mixed sectors" } else { "" }
    );
    Ok(d)
}

/// Write a changed raw floppy image back (`--save-disks`).
fn save_floppy(p: &Path, d: &mut Disk) -> Result<(), String> {
    if d.dirty && d.imd {
        eprintln!(
            "not saved: {} (IMD images are not written back)",
            p.display()
        );
    } else if d.dirty && !d.write_protect {
        states::write_image(p, &d.data)?;
        d.dirty = false;
        eprintln!("wrote {}", p.display());
    }
    Ok(())
}

/// Write back what survives a power cycle: the hard disk and the NVRAMs.
fn save_machine(args: &Args, m: &mut Machine) -> Result<(), String> {
    if let (Some(p), Some(hd)) = (&args.hd, &mut m.board.sasi.disks[0]) {
        if hd.dirty {
            states::write_image(p, &hd.data)?;
            hd.dirty = false;
            eprintln!("wrote {}", p.display());
        }
    }
    if let (Some(p), Some(d)) = (&args.cf, &mut m.board.ide.disk) {
        if d.dirty {
            states::write_image(p, &d.data)?;
            d.dirty = false;
            eprintln!("wrote {}", p.display());
        }
    }
    for (i, ca) in args.cart.iter().enumerate() {
        let cart = &mut m.board.carts[i];
        let changed = std::mem::take(&mut cart.dirty);
        if let (Some(p), Some(nv)) = (&ca.nvram_file, cart.nvram()) {
            if !changed && p.exists() {
                continue;
            }
            // The menu's own NVRAM files live in the settings folder.
            if p.starts_with(settings::dir()) {
                let _ = std::fs::create_dir_all(settings::dir());
            }
            states::write_image(p, nv)?;
        }
    }
    if let Some(p) = &args.nvram {
        std::fs::write(p, m.board.sys_nvram_snapshot())
            .map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(())
}

fn run() -> Result<(), String> {
    #[cfg_attr(not(feature = "window"), allow(unused_mut))]
    let (line, saved_start) = command_line()?;
    let mut args = parse_args(line)?;
    args.saved_start = saved_start;
    // What the menu starts with, and why the machine can't run yet.
    #[cfg_attr(not(feature = "window"), allow(unused_variables))]
    let wanted = args.clone();
    let mut problem = None;
    if args.bios.is_none() && args.rom_dir.is_none() {
        eprintln!("No system ROM yet: choose one in the window (--help lists the options)");
        problem = Some("Choose the system ROM: a 38 or 70 KB boot.rom".to_string());
        args = blank(&args);
    }
    let mut m = match build(&args) {
        Err(e) if saved_start && !args.headless => {
            eprintln!("{e}");
            problem = Some(e);
            args = blank(&args);
            build(&args)?
        }
        r => r?,
    };
    for i in 0..2 {
        if let Some(p) = &wanted.floppy[i] {
            match load_floppy(i, p) {
                Ok(d) => {
                    m.board.fdc.drives[i] = Some(d);
                    args.floppy[i] = Some(p.clone());
                }
                Err(e) if saved_start && !args.headless => {
                    eprintln!("{e}");
                    args.floppy[i] = None;
                    problem.get_or_insert(e);
                }
                Err(e) => return Err(e),
            }
        }
    }
    // A saved setting that can't be used now (the port is taken, the file is
    // gone) is left out and shown in the window.
    let mut bridge = None;
    if let Err(e) = serial::TcpBridge::update(&mut bridge, &args) {
        if !saved_start || args.headless {
            return Err(e);
        }
        eprintln!("{e}");
        args.rs232 = Some("none".into());
        serial::plug(&mut m.board.rs232, &args)?;
        problem.get_or_insert(e);
    }
    let mut printer = match printer::Printer::plug(&args.printer, &m) {
        Err(e) if saved_start && !args.headless => {
            eprintln!("{e}");
            args.printer = None;
            m.board.printer.enabled = false;
            problem.get_or_insert(e);
            None
        }
        r => r?,
    };
    let mut video_in = None;
    if let Some(spec) = args.genlock.clone() {
        match videoin::VideoIn::open(&spec) {
            Ok(v) => video_in = Some(v),
            Err(e) if saved_start && !args.headless => {
                eprintln!("{e}");
                args.genlock = None;
                problem.get_or_insert(e);
            }
            Err(e) => return Err(e),
        }
    }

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
    let recording = args.wav.is_some() || args.video.is_some();
    let rate = host_rate.unwrap_or(if recording { 48_000 } else { 0 });
    m.board.audio.set_rate(rate);
    let mut wav = match &args.wav {
        Some(p) => {
            Some(wav::WavWriter::create(p, rate).map_err(|e| format!("{}: {e}", p.display()))?)
        }
        None => None,
    };

    let video = match &args.video {
        Some(p) => Some(video::Video::start(p, rate)?),
        None => None,
    };

    if let Some(p) = args.load_state.clone() {
        let s = states::Saved::read(&p)?;
        s.load(&mut m, &mut args)?;
        eprintln!("State: {} ({})", p.display(), s.label);
    }
    if args.midi.is_some() {
        m.record();
    }
    if args.debug_dump.is_some() {
        m.board.gcp.recent = Some(Default::default());
    }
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
            if let Some(p) = &mut printer {
                p.pump(&mut m);
            }
            let s = m.board.audio.take_samples();
            if let Some(w) = &mut wav {
                w.write(&s).map_err(|e| format!("wav: {e}"))?;
            }
            if video.as_ref().is_some_and(|v| !v.add(m.frame().to_vec(), &s)) {
                break;
            }
        }
        if let Some(v) = video {
            eprintln!("saved {}", v.finish()?.display());
        }
    } else {
        #[cfg(feature = "window")]
        window::run(
            &mut m,
            &mut args,
            wanted,
            problem,
            &mut bridge,
            &mut printer,
            video_in,
            #[cfg(feature = "audio")]
            sound.as_ref(),
            &mut wav,
            video,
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

    if let Some(p) = printer {
        p.finish(&mut m);
    }
    if let (Some(w), Some(p)) = (wav, &args.wav) {
        w.finish().map_err(|e| format!("{}: {e}", p.display()))?;
        eprintln!("saved {}", p.display());
    }
    if let (Some(r), Some(p)) = (&m.recorder, &args.midi) {
        std::fs::write(p, r.midi(m.now())).map_err(|e| format!("{}: {e}", p.display()))?;
        eprintln!("saved {}: {} notes", p.display(), r.len());
    }
    if let Some(p) = &args.screenshot {
        save_png(p, m.frame()).map_err(|e| format!("{}: {e}", p.display()))?;
        eprintln!("saved {}", p.display());
    }
    if let Some(p) = &args.debug_dump {
        dump(p, &m)?;
    }
    if let Some(p) = &args.save_state {
        states::take(&mut m, &args).write(p)?;
        eprintln!("saved {}", p.display());
    }
    if args.save_disks {
        for (p, d) in args.floppy.iter().zip(&mut m.board.fdc.drives) {
            if let (Some(p), Some(d)) = (p, d) {
                save_floppy(p, d)?;
            }
        }
    }
    save_machine(&args, &mut m)
}

/// Started by a double-click, Windows opens a console just for us: close it.
/// From a terminal there is another process on it, and it stays.
#[cfg(windows)]
fn drop_own_console() {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
        fn FreeConsole() -> i32;
    }
    let mut list = [0u32; 2];
    // SAFETY: the buffer holds the two entries its count says.
    unsafe {
        if std::env::args_os().len() == 1 && GetConsoleProcessList(list.as_mut_ptr(), 2) == 1 {
            FreeConsole();
        }
    }
}

fn main() -> ExitCode {
    #[cfg(windows)]
    drop_own_console();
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

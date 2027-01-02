# Mindset_Rust

An accuracy-focused emulator of the **1984 Mindset M1001** and **1986 Mindset II (M1500)**
in Rust. Hardware behaviour is ported from the
[Mindset_MiSTer](https://github.com/thePublicer/Mindset_MiSTer) FPGA core (`rtl/*.sv`), which
follows MAME's `mindset.cpp`.

## Status

| Subsystem | State | Notes |
|---|---|---|
| 80186 CPU | Working | Full 8086 + 80186 ISA, INT 6/7 traps, data-sheet clock counts + prefetch-queue model, odd-address word penalty, interruptible REP |
| 80186 PCB | Working | Interrupt controller (edge/level, SFNM), 3 timers @ CLKOUT/4, 2 DMA channels, RELREG |
| Memory map | Working | 256/512 KB RAM, 32/128 KB VRAM, 32/64 KB BIOS |
| Cartridges | Working | ROM up to the full 128 KB slot (flat or split LO/HI EPROMs, one per bank), pure and 4 KB hybrid NVRAM with save files; Hard Disk BIOS v1.02 cart installs; Video Titler v1.06 runs from Cart 2; DOS NV-RAMDISK on Cart 2 formats and keeps files |
| VDP | Working | All native + IBM modes, palette, border, screen position, VBlank/scanline IRQs, 752x480 raster, interlaced fields (400-line modes and the interlaced-sync bit: odd/even fields woven, odd-field interrupt one line lower), NTSC composite view (`--composite`: artifact colours, steady with the fixed-phase bit as Vyper uses it on a TV), genlock overlay (`--genlock`: unkeyed colours show a PNG or an RGB24 video stream) |
| GCP blitter | Working | Pattern fill, fast copy, bit-shifted ROP blit, masks, transparency |
| System / sound / keyboard MCUs | Working | Real firmware on a cycle-exact MCS-48/UPI-41 core, lock-stepped |
| Floppy (i8272A) | Working | Raw `.IMG/.DSK` + `.IMD`, DMA, MFM byte pacing, 300 RPM rotation (sector latency, index-to-index search and format), SPECIFY step rate, head load/unload and settle, 500 ms motor spin-up, overrun errors (IMD disks writable in memory), Vyper/Chess/GW-BASIC layouts, IMD disks with other sector sizes and numbers (128 bytes to 8 KB, mixed) |
| I/O trap | Working | PC-speaker emulation verified (DOS `echo ^G` beeps); port reads return the BIOS's value through NMI, so PC keyboard handlers can read port 60h |
| Keyboard input | Working | Matrix (no diodes: rectangles ghost, `--no-ghosting` to turn off) + window key mapping; verified by typing at the DOS prompt; `--type` for scripted runs |
| Mouse | Working | Verified in PC Paintbrush (cursor, tool and colour clicks, drawing) through the BIOS INT EEh mouse call; `--mouse-port a|b` picks the controller port (default B; tschak909's MOUSE.EXE reads A); click the window to capture the pointer (Ctrl+Shift+G releases; macOS, Windows and Linux/X11); capture and release play-tested in PC Paintbrush on macOS; `--mouse` for scripted runs |
| Joystick | Working | Verified in Vyper (left/right turn the ship the right way, up/down pitch, fire); host gamepads (macOS: Apple GameController, play-tested with a Switch Pro Controller; elsewhere gilrs): D-pad, left stick, A/X = B1, B/Y = B2, all pads merged; `--pad-log` prints changes |
| Audio | Working | Multiplying DACs + RTL filter chain (boxcar, 6th-order Butterworth, DC blocker), live output via cpal, `--wav` capture, `--midi` note capture, Stereo Sound Module (`--stereo`: second CSP on the right channel, verified through the BIOS sound calls) |
| SASI hard disk | Working | Slot 2 Xebec-style controller, raw `.hdv/.img`, type from size; boots MS-DOS 2.11 from `C:` with the Hard Disk BIOS v1.02 cart, writes persist; Mindset II BIOS detects it; `--hd-ram` adds a formatted RAM disk (`D:` beside `--hd`, else `C:`) |
| CompactFlash | Working | A module that no real Mindset has: XT-CF registers in any free slot (`--cf`), for the XTIDE Universal BIOS cartridge; boots MS-DOS 2.11 from `C:` on both BIOSes, writes persist |
| RS-232 | Working | Slot 1 INS8250 module (`--rs232`): BIOS detects it, DOS `AUX` sends and receives over a TCP bridge or a loopback plug |
| Printer | Working | Slot 3 parallel module with an Epson-style dot-matrix printer (`--printer`): every page becomes a PNG; verified with DOS `PRN`, Print Screen, programs that write to the PC's printer ports, and GEM Paint |

Verified headless: M1001 v1.7 and Mindset II v2.10 POST, the animated logo, MS-DOS 2.11 to
the prompt from floppy and from hard disk, Odesta Chess 7.0 (copy-protected) to its board
screen, and Vyper in play with joystick control.

## Build

```bash
cargo build --release
```

## Packages

`packaging/` turns the emulator into an application that starts from a double-click, each script
run on its own system and writing to `dist/`:

| System | Command | Result |
|---|---|---|
| macOS | `packaging/macos.sh` (`--universal` for Apple silicon + Intel) | `Mindset.app` and a zip |
| Windows | `packaging/windows.ps1` | zip with `mindset.exe` |
| Linux | `packaging/linux.sh` | `.tar.gz` (with `install.sh` for the applications menu) and `.deb` |

`.github/workflows/build.yml` builds all of them on GitHub; pushing a tag such as `v0.1.0`
publishes them as a release. The first start asks for the system ROM and remembers it. The
packages are not signed by Apple or Microsoft, so both systems warn the first time
(see `packaging/README.txt`).

## In a web browser

`web/build.py` compiles the machine to WebAssembly and puts it into one page, `dist/mindset.html`,
that also works offline. It needs Python 3 and `rustup target add wasm32-unknown-unknown`. A built
copy is [online](https://thepublicer.github.io/mindset_computer_doc/tools/emulator.html).

The page has two floppies (changes are kept when you save the disk as an `.img`), two cartridges, a
CompactFlash card for the XTIDE Universal BIOS cartridge (own images up to 256 MB, or a new blank one; save it to
keep changes), sound with the stereo module, mouse, gamepads and a joystick for touch screens. It also runs
`.COM` programs, from a cartridge that it makes itself. It asks for the
system ROM and remembers it in the browser. The SASI hard disk, RS-232, printer, genlock and composite view are
only in the program. `crates/mindset-web` is the part between the page and `crates/mindset`.

## Run

ROMs are not included (see `roms/README.md`).

```bash
./target/release/mindset --bios boot.rom --floppy-a dos.imd --scale 2
```

On macOS and Windows the menu bar (File, Machine, State, View, Sound, Input, Debug) changes disks, ROMs,
cartridges and every setting, with the system's own file dialogs; it asks before a change that needs
the Mindset restarted and before it drops unsaved floppy changes. On macOS, Cmd+O and Cmd+Shift+O put
in floppies A and B, Cmd+E and Cmd+Shift+E eject them, Cmd+P pauses, and Cmd+1, 2 and 4 set the window
size. Windows has no shortcuts, because Mindset software uses Ctrl and Alt itself.

The same settings are in a menu drawn in the window, which is the only one on Linux: right-click or
press Ctrl+Shift+M (use the keys while the Mindset has the mouse). It pauses the machine and changes floppies, window size, RGB or composite
picture, volume, genlock picture or video, mouse port and ghost keys at once; the system ROM,
memory, stereo module, hard disk, RAM disk, CompactFlash card, RS-232 module, printer and cartridges
take effect with "Restart with these settings". With the RS-232 module fitted, its cable (nothing, loopback plug or a TCP
port), port number and speed change at once. Arrow keys, Enter
and Esc or the mouse work it; in a file list, a letter jumps to a name and Tab shows all files.
Changed raw floppy images are only written with "Save changes to floppy images" on
(`--save-disks`); otherwise the menu asks before it drops changes. "Save settings" stores it all,
so that plain `mindset` starts the same way next time (`--settings <file>` uses another file).

Save states: Ctrl+Shift+S saves the whole machine, with its disks, in slot 1 and Ctrl+Shift+L goes
back to it. The State menu (or "Save states" in the settings menu) has six slots and *Undo Load
State*; `--save-state <file>` and `--load-state <file>` do it from the command line. A state loads
into a machine with the same ROMs, memory, modules and hard disk, and only in a version of the
emulator with the same devices. Its disks are as old as the state is: a disk file is replaced only
when a program writes to that disk afterwards, and then the newer file is kept beside it as
`<name>.<time>.bak`.

Video: Ctrl+Shift+V (or File > Record a Video) starts and stops a recording of the picture and the
sound, a `.mov` in the Movies or Videos folder (`--video <file.mov>` from the command line, headless
too). It is H.264 that keeps every pixel's brightness exact and colour at half the resolution: about
50 MB a minute for a game like Vyper, but up to 2 GB when everything moves, as on the composite
picture. `ffmpeg -i in.mov -crf 18 out.mp4` makes it small.

Debugging: Ctrl+Shift+D, the Debug menu, "Debug window" in the settings menu or `--debug` opens a second
window that shows the machine while it runs. Click the Mindset's window to use the program, and the
debug window to give it keys. Tab changes between its two pages:

- **Memory**: the registers and the 1 MB that the processor sees, with bytes that change marked in
  orange. G goes to an address (`B8000`, `1234:0010`, `DS:SI`), 1-8 to the code, data, stack, screen,
  cartridges and ROM; F finds bytes or, after a `'`, text; Enter changes bytes (not in ROM).
- **Graphics**: the screen memory as a picture, the display's mode, the palette and the last blits.
  A click goes to that pixel's byte. G, the arrows, Z/X (row length) and B (bits per pixel) show any
  other memory as pixels, such as sprites in RAM; O outlines what the blitter drew in the last frame.

Space pauses, N runs one frame and S one instruction; closing the window lets the machine run on.
W saves a folder with `memory.bin`, `state.txt`, `screen.png` and `graphics.png`;
`--debug-dump <folder>` does that at the end of a run, headless too.

Headless with a screenshot:

```bash
./target/release/mindset --bios boot.rom --floppy-a dos.imd --headless --frames 1800 --screenshot out.png
```

DOS's NV-RAMDISK (drive `C:`) lives in Cart 2 NVRAM, saved between runs:

```bash
./target/release/mindset --bios boot.rom --floppy-a dos.imd --cart2-nvram-file c2.nvram
```

Run `A:NVWPFMT` once to format it. The Hard Disk BIOS cartridge loads from its two EPROMs:
`--cart1-lo Mindset-HardDisk-Cart-LO-U3-27C64-A900.bin --cart1-hi Mindset-HardDisk-Cart-HI-U1-27C64-0375.bin`
(add `--cart1-nvram-file` for its 4 KB NVRAM). The Video Titler cart (four 27256 EPROMs) goes in
Cart 2: `--cart2-lo rom2_27256.bin,rom1_27256.bin --cart2-hi rom4_27256.bin,rom3_27256.bin`.

Genlock: programs that turn it on (INT EEh AH=06h; the Video Titler does) show an external
picture through every palette colour without the key bit. Give it a still or a video:

```bash
./target/release/mindset --bios boot.rom --cart2-lo rom2_27256.bin,rom1_27256.bin \
  --cart2-hi rom4_27256.bin,rom3_27256.bin --genlock camera.png
ffmpeg -i clip.mp4 -vf scale=752:480 -r 60 -f rawvideo -pix_fmt rgb24 - | \
  ./target/release/mindset --bios boot.rom ... --genlock -
```

`--composite` shows the TV output instead of RGB: NTSC-encoded and decoded, so fine pixel
patterns turn into artifact colours, which hold still when a program turns on fixed phase
(Vyper does on a TV).

Hard disk `C:` (Slot 2 SASI; the M1001 needs the Hard Disk BIOS cart, the Mindset II BIOS
has it built in):

```bash
./target/release/mindset --bios boot.rom --hd c.hdv \
  --cart1-lo Mindset-HardDisk-Cart-LO-U3-27C64-A900.bin --cart1-hi Mindset-HardDisk-Cart-HI-U1-27C64-0375.bin
```

The image is written back on exit if it changed (`--hd-readonly` to prevent that).

The drive type comes from DIP switches on the SASI module, and the two BIOSes read the
same switches as different geometries (`--hd-type 0-7` sets them; `mindset --help` has the
table). A 20 MB image formatted under the Hard Disk BIOS cart (type 2 = 612x4x17) does not
boot on the Mindset II, which reads type 2 as 306x8x17; `--hd-type 0` (306x4x17 on both)
boots it there, with only the first 10 MB reachable. A blank
20 MB disk: `truncate -s 21307392 c.hdv`.

`--hd-ram` fits a blank, already formatted RAM disk that is lost on exit (a reset keeps it):
`D:` beside `--hd`, or `C:` on its own, e.g. under a floppy boot. It has 10 MB with drive
type 0 (the default on its own) and 16 MB with types 2 and 3; beside `--hd` it uses that
disk's type. The M1001 needs the Hard Disk BIOS cart for it too. With a SASI disk fitted,
DOS's NV-RAMDISK moves to the next drive letter.

CompactFlash: `--cf card.img` fits a module with XT-CF registers (module ID `1Dh`), for the Mindset version
of XTIDE Universal BIOS as a cartridge. Nobody has built such a module yet:

```bash
./target/release/mindset --bios boot.rom --cart1 xub_mindset.bin --cf card.img
```

`--cf-slot 0-5` picks the rear slot (default 4) and `--cf-chs c,h,s` the geometry that the card reports
(default 16 heads, 63 sectors). Both menus make blank, formatted cards of 1 to
16 MB (Machine > CompactFlash Card > New Blank Card; in the window, "New blank card here" in the card's file list).
Add DOS from your own floppy: press A while the cartridge looks for drives, then type `A:`, `SYS C:` and
`COPY COMMAND.COM C:`. `mindsetcf.pl` in [XTIDE_Mindset](https://github.com/thePublicer/XTIDE_Mindset) makes the same
blank cards, and converts images of SASI disks, whose boot sectors are made for another geometry. The image
is written back on exit if it changed. Both menus have the card and its slot under Machine; the geometry is
an option only, and choosing another card in a menu sets it back to the default.

RS-232 (Slot 1): `--rs232 tcp:2323` listens on 127.0.0.1:2323 at 9600 baud 8N1 (`--rs232-baud`),
so `nc 127.0.0.1 2323` talks to DOS's `AUX` (e.g. `copy aux con`, `ctty aux`);
`--rs232 loopback` fits a loopback plug, `--rs232 none` the bare module.

Printer (Slot 3): `--printer pages` puts every printed page into the folder `pages`, as
`page-001.png` and so on (8.5 x 11 inches at 240 dots an inch); older pages are never overwritten.
The menu calls it "Printer" and uses the folder `Mindset Prints` in Pictures, or in the current
folder when started from a terminal. The printer understands the codes of Epson's FX-80: text styles,
line spacing, tabs and all graphics densities. For programs that send a carriage return without a line
feed (GEM), it feeds the paper by itself. A page is written when it is full, at a form feed, after two
quiet seconds (and again if more comes), and at the end; "Eject the printed page" starts a new one.
`--printer out.prn` writes the bytes to a file instead, for a real printer or another program.

Headless runs can type and use the joystick and mouse: `--type '1800:dir\n'` types `dir` and Return from frame 1800,
`--joy 2800:L1` holds left + button 1 from frame 2800 (`--joy 3000:` releases),
`--mouse 5000:2,-1,L` moves the mouse 2 right and 1 up per frame with the left button held
from frame 5000 (`--mouse 5040:0,0` stops and releases).

In the window, click to capture the mouse pointer (the click is not passed on): the host cursor
is hidden and held in place, and its motion drives the Mindset mouse. Ctrl+Shift+G or switching to
another app releases it; `--mouse-grab` captures it at startup. One count is two pixels of the
752x480 picture (at `--scale 1`), the speed at which PC Paintbrush's cursor matches the host
pointer. Capture works on macOS, Windows and Linux; on Linux the window is
X11 (under Wayland it runs on XWayland, which turns the capture into a pointer lock), and without an
X display the Mindset mouse follows the pointer while it is over the window. Only macOS has been
play-tested.

Sound plays through the default output device (`--mute` to turn it off); `--wav out.wav`
records it, headless too. To compare that with a recording of a real Mindset playing the same
music: `cargo run --release -p mindset --example sound_compare -- real.wav out.wav ab.wav`
prints the tuning, tempo, note, loudness and tone differences and writes a listening test
(real left, emulator right). `--midi out.mid` writes down the notes instead, one MIDI
channel per voice, by reading the pitches and volumes in the sound processor's memory; noise
becomes a drum and digitized sound is left out. `--help` lists every option. In the window, F11 is the Mindset
System Configuration key and F12 its Reset key (as in the FPGA core): Alt+F11 opens the
configuration menu, Alt+F12 is the BIOS's soft reset (hold Alt first), and Ctrl+Shift+R
hard-resets the emulator. `--ram 384` fits the 384 KB an M1001 takes at most.
`--stereo` fits the Stereo Sound Module in slot 0: a second sound processor on the right
channel (without it the on-board one plays on both). The on-board beeper sounds when "Beeper On" is set in System Configuration (`--beeper-hz`
sets its pitch, 2400 Hz by default). The machine runs on its own thread, paced by the
sound card, so a hidden, minimized or covered window no longer slows it down or stutters
the sound.

## Layout

| Crate | Contents |
|---|---|
| `crates/i186` | 80186 chip: CPU core + Peripheral Control Block, `Bus` trait |
| `crates/mcs48` | MCS-48 / UPI-41A microcontroller core |
| `crates/state` | Save states: reading and writing the devices' fields |
| `crates/mindset` | Board: memory/I/O decode, cartridges, SASI, VDP, GCP, FDC, I/O trap, keyboard matrix, audio, timebase |
| `crates/mindset-emu` | `mindset` binary: CLI, headless runner, minifb window, cpal audio, gamepads (GameController / gilrs), WAV writer |
| `crates/mindset-web`, `web/` | The same machine for a web page |

See `docs/ACCURACY.md` for the timing model and known gaps, and `docs/todo.md` for what is left.

## License

GPL-2.0-or-later, matching Mindset_MiSTer (see `LICENSE`).

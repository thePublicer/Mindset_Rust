# Mindset_Rust

An accuracy-focused emulator of the **1984 Mindset M1001** and **1986 Mindset II (M1500)**
in Rust. Hardware behaviour is ported from the
[Mindset_MiSTer](https://github.com/thePublicer/Mindset_MiSTer) FPGA core (`rtl/*.sv`), which
follows MAME's `mindset.cpp`.

## Status

| Subsystem | State | Notes |
|---|---|---|
| 80186 CPU | Working | Full 8086 + 80186 ISA, INT 6/7 traps, data-sheet clock counts, odd-address word penalty, interruptible REP |
| 80186 PCB | Working | Interrupt controller (edge/level, SFNM), 3 timers @ CLKOUT/4, 2 DMA channels, RELREG |
| Memory map | Working | 256/512 KB RAM, 32/128 KB VRAM, 32/64 KB BIOS, cart ROMs |
| VDP | Working | All native + IBM modes, palette, border, screen position, VBlank/scanline IRQs, 752x480 raster |
| GCP blitter | Working | Pattern fill, fast copy, bit-shifted ROP blit, masks, transparency |
| System / sound / keyboard MCUs | Working | Real firmware on a cycle-exact MCS-48/UPI-41 core, lock-stepped |
| Floppy (i8272A) | Working | Raw `.IMG/.DSK` + `.IMD`, DMA, MFM byte pacing, Vyper/Chess/GW-BASIC layouts |
| I/O trap | Working | PC-speaker emulation verified (DOS `echo ^G` beeps) |
| Keyboard input | Working | Matrix + window key mapping; verified by typing at the DOS prompt |
| Audio | Working | Multiplying DACs + RTL filter chain (boxcar, 6th-order Butterworth, DC blocker), live output via cpal, `--wav` capture, stereo module |
| RS-232, SASI hard disk, cart NVRAM | Not yet | Slots read as empty |

Verified headless: M1001 v1.7 and Mindset II v2.10 POST, the animated logo, MS-DOS 2.11 to
the prompt, and Odesta Chess 7.0 (copy-protected) to its board screen.

## Build

```bash
cargo build --release
```

## Run

ROMs are not included (see `roms/README.md`).

```bash
./target/release/mindset --bios boot.rom --floppy-a dos.imd --scale 2
```

Headless with a screenshot:

```bash
./target/release/mindset --bios boot.rom --floppy-a dos.imd --headless --frames 1800 --screenshot out.png
```

Sound plays through the default output device (`--mute` to turn it off); `--wav out.wav`
records it, headless too. `--help` lists every option. In the window, F11 is the Mindset
System Configuration key and F12 resets.

## Layout

| Crate | Contents |
|---|---|
| `crates/i186` | 80186 chip: CPU core + Peripheral Control Block, `Bus` trait |
| `crates/mcs48` | MCS-48 / UPI-41A microcontroller core |
| `crates/mindset` | Board: memory/I/O decode, VDP, GCP, FDC, I/O trap, keyboard matrix, audio, timebase |
| `crates/mindset-emu` | `mindset` binary: CLI, headless runner, minifb window, cpal audio, WAV writer |

See `docs/ACCURACY.md` for the timing model and known gaps, and `docs/todo.md` for what is left.

## License

GPL-2.0-or-later, matching Mindset_MiSTer (see `LICENSE`).

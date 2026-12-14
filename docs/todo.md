# TODO

What is left, roughly in priority order. Port behaviour from `../Mindset_MiSTer/rtl` rather
than guessing, and record any deliberate deviation in `ACCURACY.md`.

## Done

- [x] 80186 CPU + PCB, MCS-48/UPI-41 core, memory/I/O map, VDP, GCP, i8272A FDC, I/O trap
- [x] M1001 v1.7 and Mindset II v2.10 POST, MS-DOS 2.11 boot, Odesta Chess copy protection
- [x] Keyboard matrix input (typing at the DOS prompt)
- [x] RS-232 module (Slot 1, 0x80C0): INS8250 port with loopback plug and TCP bridge;
      DOS `AUX` verified both ways
- [x] Audio: DACs + RTL filter chain, live output (cpal), `--wav`, stereo module, RTL sound
      tests ported (`crates/mindset/tests/sound.rs`)
- [x] Cartridge NVRAM (pure + 4 KB hybrid, save files), split LO/HI EPROM loading; Hard Disk
      BIOS v1.02 installs; NV-RAMDISK formats and keeps files across runs
- [x] Host gamepad -> joystick (gilrs); `--type` scripted keyboard input
- [x] SASI hard disk (Slot 2): boots DOS from `C:` with the Hard Disk BIOS v1.02 cart, writes
      persist; Mindset II BIOS detects the drive
- [x] Joystick verified in Vyper (steering + fire, `--joy`), and play-tested on macOS with a
      Switch Pro Controller: no phantom input, held fire registers

## Hardware still missing

- [ ] **Finer 80186 bus timing**: the prefetch model puts Vyper's music within ~1.5% of a real
      recording; still missing are prefetch cycles delaying EU bus cycles and odd-address
      fetches. Needs more real-hardware references to check against.

- [ ] **SASI timing**: commands complete instantly (as in the FPGA core); a real Xebec has
      seek/rotation delays and the cart's ~24 s cold-boot drive scan.
- [ ] **128 KB NV-RAMDISK**: DOS's NVDISKWP driver reports a 128 KB disk, but Cart 2 (like the
      FPGA core) has a 32 KB window, so data past 32 KB would alias. Find how the real 128 KB
      cart is addressed (banking?) and model it.
- [ ] **Mouse pointer capture on Linux**: macOS and Windows capture by warping the pointer
      back each frame (`crates/mindset-emu/src/pointer.rs`); Linux still follows motion over the window.
- [ ] **Gamepads on Linux/Windows**: try gilrs pads there (macOS is play-tested).

## Accuracy

- [ ] **GCP blit timing**: `GCP_CLOCKS_PER_OP` is a guess. Measure on hardware or find a
      timing-sensitive title to calibrate against.
- [ ] **80186 prefetch queue and wait states**: data-sheet counts assume a full queue.
- [ ] **FDC rotational latency and head settle** (index pulse, sector position).
- [ ] **Mid-line VDP register writes** (currently sampled once per line).
- [ ] **DIV/IDIV divide-error return address** on a real 80186.
- [ ] **Audio vs. real hardware**: compare the DOS BEL chime and music software against a
      recording of a real Mindset; the analog stage after the DACs is undocumented.

## Software to test

- [ ] GW-BASIC (A: = DOS, B: = `GWB1.IMD`), including `SOUND` / `PLAY`
- [ ] `sound_editor.exe` (needs a FAT image with it on, or host-folder disk support)
- [ ] Hard Disk BIOS `X217` (x1.27) cart with a 306x8x17 image; Mindset II booting `C:`
      (needs an image partitioned with its 306-cylinder geometry)
- [ ] `HFORMAT` / `FDISK` on a blank image; 10 MB and 57 MB geometries
- [ ] Audio vs. the existing Vyper recordings (`vyper-good-*.wav`)
- [ ] `PCPB1.IMD`
- [ ] Lumena, 4-Point Graphics, Time Arts, Art Designer, Mindset demos
- [ ] Stereo-aware software with `--stereo` (L/R separation)

## Frontend

- [ ] Interactive window testing on macOS (keyboard layout, F-keys, focus, scaling)
- [ ] Disk mount/eject/swap at runtime
- [ ] Save states (the machine is deterministic, so they also make good regression fixtures)
- [ ] Composite/NTSC colour-artifact filter (`--composite` in the MiSTer simulator)
- [ ] Video recording with audio

## Testing

- [ ] Golden-frame tests: hash the screen after N frames of BIOS / DOS / Chess boot
      (skipped when ROMs are absent, like the real-firmware sound test)
- [ ] CPU tests against the SingleStepTests 8088/80186 JSON suite
- [ ] CI (GitHub Actions) for build, clippy, and the ROM-free tests

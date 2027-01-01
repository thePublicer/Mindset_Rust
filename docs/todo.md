# TODO

What is left, most useful first within each section. Port behaviour from `../Mindset_MiSTer/rtl`
rather than guessing, and record any deliberate deviation in `ACCURACY.md`, which has the details
behind most of these. What already works is in the README's status table.

## Next up

- [ ] **CI (GitHub Actions)**: build, clippy and the tests that need no ROM, on macOS, Linux and
      Windows. Only macOS is built and run regularly; the others are type-checked by hand.
- [ ] **Golden-frame tests**: hash the screen and the instruction count after N frames of the DOS,
      hard-disk, Chess and Vyper boots (skipped without the ROMs, like `sound_reference`). These
      checks are done by hand now.
- [ ] **Save IMD disks**: writes to an `.imd` stay in memory and are lost on exit.

## Needs a real Mindset

Measurements or recordings would settle these; until then the values are fitted or typical ones.

- [ ] **Output filter**: the emulator is 5-6 dB brighter than both Vyper recordings at 2-4 kHz.
      A direct line-out recording of known origin would show whether the real filter is lower.
- [ ] **More sound recordings**: the DOS beep, sound modes the Vyper music doesn't use, game effects,
      the stereo module. `sound_compare` can check each one against `--wav`.
- [ ] **Beeper pitch**: 2400 Hz is a typical buzzer, not a documented value.
- [ ] **GCP blit time**: 4 clocks per operation is fitted to one video.
- [ ] **`BLT` on `mindset360.imd`**: the video of it looks ~1.7x faster than the emulator, while
      `tools/blt128.asm` matches. Time this exact build on hardware to see if the CPU or the disk's
      version of the program is the reason.
- [ ] **Floppy drive**: 500 ms spin-up and 15 ms head settle are standard figures.
- [ ] **Keyboard**: confirm that the switch matrix has no diodes (the emulator ghosts by default).
- [ ] **Divide error**: the return address INT 0 pushes on a real 80186.
- [ ] **Interlace and fixed phase**: exact sync and line lengths, and what VDP register 5 bit 7
      (always 1 here) really shows.
- [ ] **Composite levels**: the hue matches a capture of Vyper (ACCURACY.md, "Fixed phase and the
      composite output"); black level and gain are not measured, and Vyper's outer walls are darker
      on the real machine.
- [ ] **Screen position step**: that capture suggests 4 pixel clocks per horizontal step, not the
      FPGA core's 7.4.

## Hardware accuracy

- [ ] **SASI timing**: commands finish instantly, as in the FPGA core; a real Xebec controller and
      drive take time to seek and rotate.
- [ ] **128 KB NV-RAMDISK**: DOS's driver expects a 128 KB cart but Cart 2 NVRAM is a 32 KB window,
      so data past ~32 KB would alias. Find out how the real cart is addressed.
- [ ] **Finer 80186 bus timing**: a prefetch in progress does not delay the CPU's own bus cycle, and
      fetches from odd addresses still deliver 2 bytes.
- [ ] **DMA during blits**: the GCP's bus hold is charged in one piece, where real hardware
      interleaves DMA with it. It could cause a floppy overrun the real machine would not have.
- [ ] **Mid-line VDP writes**: registers are read once per line.

## Software to test

- [ ] GW-BASIC `SOUND` and `PLAY` (`GWB1.IMD` in drive B:; its graphics programs work)
- [ ] `HFORMAT` / `FDISK` on a blank hard disk, and the largest drive type (3)
- [ ] `sound_editor.exe` and `PCPB1.IMD`
- [ ] Lumena, 4-Point Graphics, Time Arts, Art Designer
- [ ] Stereo-aware software with `--stereo` (so far only checked through the BIOS sound calls)

## Window and host

- [ ] **Linux and Windows play-test**: window, debug window, the Windows menu bar and file dialogs, sound, mouse capture (X11 and XWayland) and gamepads.
- [ ] **`--hd-ram` in the window**, including a reset: only tested headless.
- [ ] Save states (the machine is deterministic, so they would also make good test fixtures)
- [ ] Video recording with sound
- [ ] Packages: sign and notarize the macOS app (needs an Apple developer account), sign the Windows
      program; try the Windows and Linux packages by hand.

## Tests and docs

- [ ] CPU tests against a public 80186 single-step suite, if one fits
- [ ] `ACCURACY.md`: the beeper text has lost its heading, and known gap 7 still says the CPU speed is
      checked against one recording (there are two)

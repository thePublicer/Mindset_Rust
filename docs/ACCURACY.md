# Timing model and known gaps

## Timebase

Every Mindset clock divides 2520 MHz exactly, so the whole machine runs on one integer
timebase (1 TU = 1/2520 MHz, `crates/mindset/src/timing.rs`): 80186 CLKOUT 6 MHz = 420 TU,
VDP dot 28.636 MHz = 88 TU, System MCU 7.159 MHz, sound MCU 12 MHz, FDC 8 MHz. No fractional
accumulators, no drift.

## Scheduling

- The CPU executes one instruction (or one REP iteration, DMA transfer or interrupt
  acknowledge) per step; the board is then synced to the new time.
- Before any CPU I/O access the MCUs and FDC are brought up to the instruction's start time,
  so handshakes see current state.
- The MCUs run in lock-step (the one furthest behind always steps next), so the keyboard
  MCU's bit-banged serial link into the System MCU's T0 is sampled per machine cycle.
- The VDP renders each raster line at the end of that line.
- Sound MCU DAC writes take effect at the end of the writing instruction; the audio
  integrator is advanced to that instant first, so the 64-tick boxcar sums exactly what the
  RTL's per-12 MHz-tick accumulator would.

## Audio

`crates/mindset/src/audio.rs` is a bit-exact port of the `mindset_sound.sv` output stage
(same fixed-point widths, shifts and saturation): `s8(P1-0x80) * u8(P2)`, a 64-tick boxcar
(187.5 kHz), three Chamberlin SVF stages (6th-order Butterworth, fc ~3.58 kHz) and a 14.6 Hz
DC blocker. Host samples are point-sampled from the 187.5 kHz filter output. In the window,
emulation is paced by the sound card's clock (about 3 frames queued), so audio never drifts.
`crates/mindset/tests/sound.rs` ports the RTL's cocotb sound tests with the same pass bands,
including the real firmware's 1000 Hz PC beep (measured 984.8 Hz; the RTL expects ~985 Hz).

The analog stage after the DACs on the real board is not documented; the filter chain is
the FPGA core's reconstruction, not a measured response.

## Where this is more precise than the FPGA core

- CPU instruction timing uses the 80186 data-sheet clock counts instead of the core's
  5/10/4-clock pacing budget.
- Floppy data bytes are paced at the 250 kbit/s MFM rate (32 us/byte).

## Known gaps (most important first)

1. GCP blit duration is a guess (`GCP_CLOCKS_PER_OP` in `board.rs`): MAME runs it instantly,
   real timing is undocumented.
2. The CPU has no prefetch-queue model: data-sheet counts assume a full queue, and wait states
   are not applied.
3. The FDC has no rotational latency or head-settle time.
4. The VDP samples registers once per line, so mid-line register writes are not visible.
5. The DIV/IDIV divide-error return address follows the 8086 (next instruction); verify against
   real 80186 behaviour.
6. The RS-232 UART is clocked like the RTL (1.5 MHz, baud x16 state machines), but modem
   status changes are sampled on register accesses and baud ticks rather than every clock,
   and the TCP bridge exchanges bytes once per frame. SASI commands complete instantly, with no seek, rotation or
   controller overhead (the FPGA core does the same).
7. Audio has only been checked against the RTL tests and the DOS beep; there is no recording
   of real hardware to compare against.
8. Cartridge slots follow the FPGA core: Cart 2 is a 32 KB window, while DOS's NV-RAMDISK
   driver expects a 128 KB cart, so a ramdisk holding more than ~32 KB would alias.

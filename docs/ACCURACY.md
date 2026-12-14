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
6. Audio output, RS-232, SASI hard disk, cartridge NVRAM and the stereo module's output are
   not implemented.

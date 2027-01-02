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
frames go out on a steady 59.9 Hz clock that the sound queue trims by up to 1% to hold about
3 frames queued, so audio never drifts. (Waiting on the queue itself released frames in the
~10 ms bursts the sound card drains it in: 10/22 ms frame times that juddered the picture.)
`crates/mindset/tests/sound.rs` ports the RTL's cocotb sound tests with the same pass bands,
including the real firmware's 1000 Hz PC beep (measured 984.8 Hz; the RTL expects ~985 Hz).

The analog stage after the DACs on the real board is not documented; the filter chain is
the FPGA core's reconstruction, not a measured response.

## Keyboard matrix scan

The matrix is combinational, as in `mindset_kbd.sv` and MAME: the scan timing is the real
keyboard MCU firmware's, run cycle by cycle at 6 MHz. It walks the twelve select lines (rows
0-10 on P1 and P2.0-2, then P2.3) about 45 us apart, a 0.54 ms pass every 12.1 ms. There is
no debounce beyond that interval: the first pass that sees a change re-reads rows 6 and 10,
and the serial transfer to the System MCU starts ~2 ms after the pass, so a key reaches the
System MCU 2-14 ms after it changes. `crates/mindset/tests/keyboard.rs` pins these numbers.
Not modelled: switch bounce (no data on the Mindset's switches; with a 12 ms scan it could
only delay a key by one pass) and host key changes between frames (the window and `--type`
apply them at frame starts; the frame and the scan drift against each other, so the delay
still varies over the 12 ms the way a real keypress's does).

## Keyboard ghosting

The matrix is modelled without diodes (the RTL and MAME read each row on its own): a held key
connects its row and column even when they are not selected, so the third key of a rectangle
(A, S and W held: rows 6 and 4, columns 2 and 3) also pulls the fourth (E) low, and chains
of held keys reach further. The evidence is the keyboard firmware itself: when a pass shows a
rectangle it ignores the new key (and its release), since it cannot tell the real key from
the ghost; two keys pressed at once, or a third key that makes no rectangle, are sent
normally. A matrix with a diode per key would not need that. Tech Time Traveller's video
("Accelerated graphics in 1984! The Mindset", ~32:20) shows the keyboard's controller board
(the 8749 labelled "KB V3.0", 4503 buffers) but not the switch board, so the diodes
themselves are not confirmed. The mouse and joystick buffers are combined with the key
columns as before (not through the ghost paths). `--no-ghosting` gives the RTL's
behaviour; `crates/mindset/tests/keyboard.rs` checks the firmware's rejection.

## Memory size and the Reset key

The M1001 takes 384 KB of system RAM at most (Tech Time Traveller's video: 256 KB with the
disk unit's 192 KB, plus a RAM card in the rear expansion slots). `--ram 384` maps RAM up to
0x5FFFF; the BIOS reports "RAM = 384k bytes" and DOS CHKDSK 393,216 bytes. The FPGA core
offers 256 or 512 KB only. F12 is the keyboard's Reset key as in the core (it was an
emulator reset before), so Alt+F12 does the BIOS soft reset the video shows; Alt must go
down first, since the two keys landing in the same scan do nothing.

## Sound modes 3 and 4

The custom sound processor (CSP) is the Sound 8042 running its own firmware (253006-001), which
the emulator runs cycle by cycle, so all four modes come from the real code; nothing is modelled
per mode. SET SOUND MODE (INT EEh AH=24h, BL = 1/2/4/8) ends up in firmware RAM 0x50, and its
idle loop jumps on bits 0-3 to mode 1 (0x17C), 2 (0x27C), 3 (0x400) or 4 (0x44D). Each mode's
loop clears the byte on entry and polls it to exit.

- **Mode 3 (max voice):** six 16-bit phase accumulators stepped once per 80-cycle loop
  (12 MHz / 15 / 80 = 10 kHz, hence the guide's pitch = count / 6.5536). Each voice's
  phase high byte (a rising ramp) goes to P1 in turn, and the one volume register (RAM 0x1C,
  table byte 10) goes to P2. The DAC is time-shared, so the analogue filter averages the six
  ramps weighted by how long each is held: 8, 14, 12, 12, 12 and 22 cycles. Voice 6 is
  therefore 2.75x as loud as voice 1 on real hardware. The emulator's integrating DAC gives
  the same weights (fundamental per held cycle 256-269 for all six voices).
- **Mode 4 (see-through):** P2 = 0x80 (the guide's half volume), then a 6-cycle (7.5 us) loop
  copies firmware R0 (RAM 0x18) to P1. R0 is the RAM pointer a write to the command port
  (0x82A2, "CSP address + 2") sets through the IBF interrupt, so a raw write reaches the DAC
  about 18 cycles (~22 us) later. That matches the guide's "approximately 22 microseconds"
  for SOUND DATA (AH=26h).

`real_firmware_mode3_six_voices` and `real_firmware_mode4_see_through` in
`crates/mindset/tests/sound.rs` check pitch, levels, latency and leaving mode 4. A DOS
program calling AH=24h/25h (voice 6 at count 5243) and AH=26h produced an 800.0 Hz ramp and
then a half-volume square wave.


The board's beeper hangs on the System MCU's P2.5 (low = sounding); the FPGA core leaves it
out. The BIOS drives it only with "Beeper On" in System Configuration (NVRAM byte 0x1D
bit 6): on each beep it sends the System MCU command 01 with data C3 (P2.5 low) and, when
the beep ends, E3. P2.5 is held steady for the whole beep, so the part is a self-oscillating
buzzer, as the developer's guide's SET BEEPER (INT EEh AH=38h) says: it "sounds from the
time SET BEEPER turns it on until the time SET BEEPER turns it off". Its pitch is not in
the service manual or the guide; the emulator plays a 2400 Hz square wave (a typical
active buzzer; `--beeper-hz` changes it, 0 silences it) at about -18 dBFS, mixed after the
line-out filter. With the beeper on, DOS's BEL sounds the buzzer for ~140 ms alongside the
usual DAC beep.

## Where this is more precise than the FPGA core

- CPU instruction timing uses the 80186 data-sheet clock counts plus a bus interface unit
  model (6-byte prefetch queue, 4-clock word fetches into idle bus clocks, EU stalls for
  missing code bytes, queue flush on jumps) instead of the core's 5/10/4-clock pacing budget.
  Vyper's loop-timed music matches a real-hardware recording to ~1.5% (FPGA core: 13% fast).
- Floppy data bytes are paced at the 250 kbit/s MFM rate (32 us/byte), and the disk rotates
  (see "Floppy rotation").

## Known gaps (most important first)

1. GCP blit duration (`GCP_CLOCKS_PER_OP` in `board.rs`, 4 CPU clocks per 16-bit memory
   operation) is fitted to one real-hardware video, not documented: see "GCP speed from The 8-Bit
   Guy's video". MAME runs blits instantly, the FPGA at ~1 clock per operation.
2. The prefetch model is approximate: a prefetch in progress does not delay an EU bus cycle,
   and odd-address fetches still deliver 2 bytes.
3. The floppy motor's spin-up time (500 ms) is a standard figure, not measured on a Mindset
   drive.
4. The VDP samples registers once per line, so mid-line register writes are not visible.
5. The DIV/IDIV divide-error return address follows the 8086 (next instruction); verify against
   real 80186 behaviour.
6. The RS-232 UART is clocked like the RTL (1.5 MHz, baud x16 state machines), but modem
   status changes are sampled on register accesses and baud ticks rather than every clock,
   and the TCP bridge exchanges bytes once per frame. SASI commands complete instantly, with no seek, rotation or
   controller overhead (the FPGA core does the same).
7. CPU speed is checked against one recording only: Vyper's loop-timed title music against
   `vyper-good-2.wav` (an analog capture, apparently of real hardware) is now within ~0.25%
   (see "Vyper audio" below). More reference recordings or cycle counts would pin it down.
8. Cartridge NVRAM follows the FPGA core: pure NVRAM in Cart 2 is a 32 KB window, while DOS's
   NV-RAMDISK driver expects a 128 KB cart, so a ramdisk holding more than ~32 KB would alias.
   ROM carts use the full 128 KB slots (see "Video Titler and 128 KB cartridges").
9. Genlock's sync side is not modelled: the external picture is fed in already aligned to the
   Mindset's raster (see "Genlock").
10. Interlace follows the guide and the BIOS (see "Interlaced display"), but the field bit and
   the exact sync lengths are not documented: register 5 reads bit 7 set always, as in the RTL,
   and every frame is 525 lines.
11. The composite output (`--composite`) is a model of a plain NTSC TV: box filters for luma and
   chroma, no comb filter, no colour-burst PLL. Only its hue is fitted to a real machine; black
   level and gain are not. Fixed phase is taken to mean
   that the subcarrier restarts every scan line, with the line length unchanged (see "Fixed phase
   and the composite output").

## GCP global modes

The blitter runs global modes 0x0005 and 0x0101 (as the FPGA core and MAME do), plus 0x0007 (below),
and only sets the done bits for anything else. The BIOS also issues 0x0501: in the INT 10h mode set (F800:4678, over
a stale packet, without waiting) and before drawing a character (F800:2ABE, after writing 0x05xx to
port 0x8322, waiting for the done bit and reading nothing back). It looks like a reset/sync, so
"done at once" is what it needs; a plain DOS boot issues it three times. 

Global mode 0x0007 (INT EFh AH=16h with AL bit 2, which toggles bit 0x0002) runs the same blit as
0x0005 and then raises the GCP interrupt, which the FPGA core and MAME do not model. The wiring
here follows the BIOS's INT3 handler (F800:14D0) and is confirmed by the schematics (below): when the system MCU has no event of its own it
sends MCU command 0x00, which returns the MCU's P1 pins; P1.7 low means the GCP interrupt, which it
acknowledges by writing port 0x8340 and then runs its completion code (F800:3ED0), which calls the
ES:BX callback from AH=16h. So the latch drives INT3 alongside the MCU, reads as P1.7 low, and is
cleared by a write to 0x8340. No Mindset software found so far turns it on (SAMPLE2 and FRIEZE call
AH=16h with AL=0); a copy of SAMPLE2 patched to AL=4 runs normally with every fill interrupting
and being acknowledged. Not modelled: any delay before the interrupt (blits are instant).

Collision detection (packet mode bit 0x0080, which INT EFh AH=16h AL bit 1 toggles) is modelled;
the FPGA core and MAME set the collision status bit (0x0400 in the CPU's word, 0x0004 as AH=24h
returns it) after every command. Here it is set only when a pixel the blit writes (inside the
write masks and, if transparent, non-zero) lands on a destination pixel whose old value matches
kmask (packet word 13): high nibble = mask, low nibble = value, per pixel. Its user is Mindset
GW-BASIC's object driver (`ON COLLISION`; AT.BAS on `GWB1.IMD`): when two objects' boxes overlap
it clears a scratch area, blits one object in, sets AH=16h AL=3 and kmask 0101 (AH=12h, BH/BL),
blits the other in transparently and tests AH=24h bit 0x0004. Over 12,000 frames of AT.BAS that
is 77 checks, 49 hits and 28 misses (boxes overlapping, faces not touching); with the old
always-set bit all 77 were hits. The Mindset Software Developer's Guide (in thePublicer/mindset-c, `doc/`; also on bitsavers)
confirms the pattern: SET COLLISION PATTERN (AH=12h) takes the pattern in BL and a don't-care mask
in BH (0 bits are ignored, so mask 0 collides after every blit); the BIOS stores them as the
packet's kmask with BH in the high byte. Packet mode bit 0x0400 is the ISV Toolkit Guide's
"all-except mode" (Oct 1984, on bitsavers): SET COLLISION PATTERN's AL, which the Developer's
Guide calls reserved, is a polarity, and AL=1 "reverses the meaning of the pattern/mask, indicating
a collision on anything except pixels matching the pattern/mask"; the BIOS turns AL != 0 into
this bit (F800:3D77). So it inverts the per-pixel match, not the final flag (MAME's "invert
collision flag"). No known software uses it. The pattern is compared with the destination pixel
before the write: GW-BASIC's check blits with replace, so comparing the written pixel would make
every opaque pixel a hit. The Apr 1984 Service Manual lists "Graphics Coprocessor Test Failed"
among the power-on self-test errors, which is the boot-time test below.

A collision also raises the GCP interrupt, with or without the task-done interrupt: the guide says
"The system makes a collision interrupt call at the end of a BLT operation that caused a
collision", and GCP WAIT (AH=18h) returns per-blit collision bits that the BIOS only records in
its interrupt path (F800:3ED0). The guide's interrupt table lists one shared "Keyboard/GCP"
interrupt, which matches the wiring above. AH=16h's three flags are, per the guide, bit 0 clip
detect (done by the BIOS in software), bit 1 collision detect, bit 2 task-done interrupt. AH=24h
status: bit 0 idle, bit 1 "system flag", bit 2 collision. The ISV Toolkit Guide's get_GCP_status
names bit 1 system_fly: "system is in flyback trace of video signal, GCP is inactive, but may have
task pending". Here it is set together with bit 0 when a command finishes (as the FPGA core does);
the BIOS waits for it before reprogramming the GCP, so tying it to vertical retrace would stall
those waits for up to a frame, and nothing seen so far shows that the real machine does. During boot the BIOS ends a run of
one-pixel blits at all 16 shifts with one that has collision detection on and mask 0; it collides,
and the BIOS acknowledges the interrupt once its interrupts are on (+23 instructions in the DOS
boot). AT.BAS gets one interrupt per collision (49 in 12,000 frames).

The CPU-board schematics on bitsavers (`pdf/mindset/schematic_set/cpu_*.tif`, 2024 scans) confirm
the wiring. The GCP is U43, a socketed 40-pin custom chip labelled "RHB" with an 8086-style
multiplexed bus. U20 (74LS155) splits the GCP select (8300-837F, PCS6) by A5/A6 into "-RHB CA"
(8300, channel attention: the trigger), "-RP CS" (8320, display processor) and "-RHB IRST" (8340,
interrupt reset). The GCP's INTR pin is "-RHB INTR" (10K pull-up); it goes to the 8042's P1.7
(pin 39) and, with the 8042's P2.7 "-KB INTR", into a 74LS00 NAND (U56) whose output is the
80186's INT3. The 8042 firmware never reads P1.7 to raise P2.7, so this gate is what delivers the
GCP interrupt. The I/O map calls 8300-831E "RHB CHANNEL ATTN." The GCP's BUSY pin drives the 80186's
TEST pin through an inverter, so the CPU runs on during a blit and the BIOS's WAIT instructions
(before it rewrites the packet) stall until the GCP is idle. That is modelled: a command's memory
effects happen when it is started, but its status bits and INTR come when its busy time is up (`GCP_CLOCKS_PER_OP` CPU clocks per 16-bit operation; 1 when this was added, now 4), and
WAIT holds until then. The FPGA core instead holds the CPU's I/O cycle for the whole blit, as this
emulator did before. Effect: SAMPLE2 runs 2.7% more instructions in 2700 frames, SATURN 3.6%,
AT.BAS runs 90 collision checks in 12,000 frames instead of 77, the DOS boot +1,797 instructions;
Vyper's title-music tempo is unchanged (zero lag at 10-29 s). In SAMPLE2, 47 WAITs find the GCP
busy, for up to 18,680 clocks each.

Bus contention follows the "Synchronization and Arbitration" sheet: an arbiter (U24 latches and a
PAL10H8, U23) grants the graphics bus cycle by cycle to the display read processor, the 80186 and
the GCP, and when the GCP addresses anything outside the frame buffer ("RHB FB SEL" low) the PAL
raises the 80186's HOLD and waits for HLDA. Modelled: each GCP access outside the frame buffer
(system RAM, ROM, cartridges) costs the CPU one GCP cycle, spread evenly over the command; each CPU data access to the frame buffer while a frame-buffer command runs waits
one GCP cycle and pushes the GCP's completion back by as much. Not modelled: the PAL's priorities
(its equations are not on the sheet), the HOLD/HLDA handshake time, and code fetches from the
frame buffer. Effect on top of concurrency: the DOS boot -154
instructions (2,242 CPU frame-buffer waits), SAMPLE2 -0.03% (279,071 waits), SATURN -0.5%
(431,180 waits), AT.BAS 87 collision checks in 12,000 frames; Vyper's tempo unchanged. The
headless summary line prints the wait count.

WAIT takes interrupts while it holds, as on the chip, and they return to the WAIT: the hold runs in
steps of 16 clocks (`WAIT_STEP`). It used to be one step for the rest of the GCP command, and the
CPU's HOLD clocks were one lump at the command's start, so for up to ~17 ms no interrupt was taken.
The keyboard sends a byte every 4 ms and the System 8042 doesn't keep them, so scan codes and
joystick packets got lost: Doom8088, which copies its screen from system RAM with the GCP, missed 11
of 90 joystick presses in its menu, now 0 of 90. Effect: the DOS boot +185 instructions, SATURN
-0.01%, AT.BAS -0.03%, `BLT` -0.16%, Doom8088's speed -0.1 to -0.2%; Vyper's tempo unchanged.

The display read processor (U42, socketed, the third arbiter client: "+RP BRQ"/"+RP BGT") drives
the colour DAC directly with no external line buffer, so it fetches over the graphics bus while it
scans out. Its bus timing is undocumented (the FPGA core uses dual-port RAM and has no display
contention at all), so the model is an estimate: during the 640 active dots of each displayed row
the RP fetches that row's words (80 in the 16-colour and 640-wide 4-colour modes, 40 in the
320-wide 4-colour and 640-wide 2-colour modes, 20 in the 320-wide 2-colour mode, none when the
display shows black), spread evenly, each holding the bus for two ticks of the arbiter's ~7 MHz
clock (704 TU). The real NTSC line has the same active fraction as the emulator's progressive one,
so the bus share is the same: 50% in the 80-word modes. A CPU frame-buffer data access in a fetch
window waits, on average, half an RP cycle times that share (a remainder carries over, so the
waits stay deterministic). The GCP's frame-buffer accesses wait the same, averaged over the part
of the command that overlaps fetch windows; the display mode is taken from when the command
starts. Effect: the DOS boot -9,953 instructions (CPU 108,920 clocks, GCP 729); SAMPLE2 -0.17%
(CPU 276,983, GCP 407,076); SATURN -0.49% (CPU 361,075, GCP 4,637,548); AT.BAS 80 collision
checks in 12,000 frames; Vyper's tempo unchanged. Costs about 5% host speed. The headless
summary prints both clock counts.

SATURN.BAS (`GWB1.IMD`) bounces a ringed planet over a striped "MINDSET" text background with
transparent 2 bpp object blits (14 views from edge-on to tilted); it uses no collision detection.
It draws the same as the FPGA simulator at frames 3000 and 4200 (planet positions differ, as with
SAMPLE2). For the simulator, which cannot type: a raw copy of `dos.imd` holding BASIC.COM,
BASIC.EXE and SATURN.BAS (copied with DOS `copy`, since GWB1.IMD is copy-protected and mtools reads
it wrongly), `AUTOEXEC.BAT` = `basic saturn`, and `GWB1.IMD` in drive B (BASIC checks for its
master disk).
SAMPLE2.EXE ("Real Time Cubes" by Ralph Russell) draws the same as the FPGA simulator (palette,
face shading, clipping); its cube positions at a given frame differ because the simulator's CPU is
faster (item 7).

## Right-to-left blits

Packet mode bit 0x0020 is set by the BIOS for right-to-left copies (INT EFh AH=08h, DX bits 2 and 3).
The FPGA core and MAME ignore it, so a copy to the right onto itself destroyed its source, and even a
copy without overlap landed in the wrong words. **The behaviour here is a guess**: no document
describes the bit and nobody has checked it on a real Mindset. It rests on the packets of BIOS 1.07
and 2.10, which give the addresses of the words with the right-hand pixels but the shifts of the left
edge. The emulator computes the left-hand addresses and reads each source line completely before
writing it; the real chip more likely works backwards through the line. Fast word copies (0x4000)
step backwards with the bit set; only BIOS 2.10 can ask for that (1.07 ignores the direction there).

## 80186 details that differ from the FPGA core

From the Intel 80186 Hardware Reference Manual (1990), checked by `tools/accuracy.py` in
thePublicer/mindset_computer_doc, not on a real Mindset:

- A word at offset FFFFh has its second byte behind the segment (physical address + 1), not at
  offset 0 as on the 8086 (appendix A). The FPGA core does this too.
- ESC opcodes trap to INT 7 if bit 15 (ET) of the relocation register is set (Fig. 53, p. 5-2). The
  FPGA core never traps.
- A DMA channel interrupts at the end of its count only if both INT and TC are set in its control
  word (p. 8-2). The FPGA core looks at INT alone.

## SASI drive types

The drive type is the module's DIP switches (`~dip & 0x70`), and each BIOS has its own table:
the Hard Disk BIOS cart reads types 0-3 as 306x4, 306x4, 612x4 and 841x8 (x17 sectors), the
Mindset II BIOS v2.10 as 306x4, (module skipped), 306x8 and 306x12. Like the FPGA core, the
default type comes from the image size (0, 2 or 3, sized for the cart); `--hd-type` overrides
it. `test_c_boot.hdv` (formatted 612x4 under the cart) boots on the M1001 with the default and
on the Mindset II with `--hd-type 0`; with type 2 the Mindset II translates CHS with 8 heads,
loads DOS from the wrong sectors (LBA 142 instead of 74) and hangs. On a cold boot the
Mindset II also waits up to 20 s for a second drive (unit 1) before its "Press any key" prompt.

## Second SASI drive and the RAM disk

The FPGA core answers "not ready" for every SASI unit but 0. Both BIOSes look for a unit 1 and
retry about 30,000 commands when it is missing, so the emulator can fit one (a deliberate
addition). The module has one set of drive-type switches, so both units share a type.

`--hd-ram` puts a RAM disk there (or at unit 0 without `--hd`), laid out for the BIOS's own
geometry table: one FAT12 partition from the second track, at most 32,623 sectors (16 MB, 4 KB
clusters). DOS 2.11 takes the format from the boot sector only if its OEM name is `MINDSET `;
otherwise it assumes 8-sector FATs, which fits 10 MB but corrupts a 16 MB disk (12-sector FATs).
Checked on both machines, as `D:` beside `test_c_boot.hdv` and as `C:` with types 0 (M1001), 2
and 3: files copied to it and back to a floppy are identical and CHKDSK finds no errors. With unit
1 absent nothing changes.

## 80186 chip-select wait states

The 80186's chip-select unit inserts 0-3 wait states (the R1:R0 field of each chip-select
register) into every bus cycle in its range, now modelled for CPU data and I/O cycles and DMA
transfers. The BIOS programs:

| Register | Value | Range | Wait states |
|---|---|---|---|
| UMCS | E03Ch | ROM, E0000h-FFFFFh | 0 |
| LMCS | 3FFCh | RAM, 00000h-3FFFFh | 0 |
| MMCS/MPCS | A1F8h / 90B9h | MCS0-3, A0000h-BFFFFh (frame buffer) | 0 (+ board READY) |
| PACS | 083Bh | PCS0-3, I/O 8000h-81FFh | 3 (+ READY) |
| MPCS | 90B9h | PCS4-6, I/O 8200h-837Fh (sound, GCP, VDP) | 1 (+ READY) |

So memory runs without wait states, while every I/O access to the board's peripherals takes 3
extra clocks (8000h-81FFh) or 1 (8200h-837Fh). As on the chip, UCS works from reset (FFC00h-FFFFFh,
3 wait states) and LCS, MCS and PCS only once their registers are written (MCS and PCS also need
MPCS). Cartridges (80000h-9FFFFh, C0000h-DFFFFh) have no chip select; their wait state is board
hardware on READY (see "Cartridge wait states"). Interrupt acknowledge cycles have no waits to
model: the BIOS sets INT0 to 0013h and INT1 to 0005h/000Dh (cascade bit 5 clear), and in that
non-cascade master mode the 80186 takes the vector type from its own controller and runs no INTA
bus cycles. The sequence's real bus cycles (three pushes and two vector-table reads) are ordinary
memory cycles and take the chip-select and board waits like any other. Effect: the DOS boot 14,045,250 -> 14,050,653 instructions (more
polling time), SAMPLE2 +0.02%, SATURN +0.10%; Vyper's tempo against the real-hardware recording
stays at 1.00x (0.9975x, within the 0.25% step) and the match improves (correlation 0.68 ->
0.75).

## Cartridge wait states

The Developer's Guide (8-1) gives cartridges 0 or 1 wait states, chosen by ROM/RAM CART STATUS
(INT EEh AH=14h). That BIOS call sends the System 8042 command EBh (wait) or E3h (no wait) through
port 8280h, and the 8042 firmware copies the command byte to its port 2. The schematic (sheet 6)
wires P2.3 of the 8042 (U17) as "+CART WAIT", which presets U15 (74LS74) in the "Cart ready
generator" (sheet 24); U15's Q, ORed in U57 (74LS32), makes +CART RDY, holding READY low for one
clock of each bus cycle in the cartridge windows. Modelled: with P2.3 high every CPU access,
prefetch and DMA cycle at 80000h-9FFFFh or C0000h-DFFFFh takes 1 extra clock (`Board::cart_wait`).
The 8042's port 2 resets high, so cartridge code run before the BIOS's E3h (the cart directory
scan) waits; the boot ends with E3h (no wait), so running DOS is not affected.

Prefetch cycles now take wait states too: `Bus::fetch_wait` and the chip-select waits for the
code's range lengthen each 4-clock prefetch bus cycle (`Cpu::biu`), so code run from cartridges
with the wait on, or from UCS before the BIOS clears its 3 reset waits, slows down. DMA memory
cycles also add the board's waits (cartridge, frame-buffer contention). Effect: the DOS boot
14,050,653 -> 14,050,741 instructions together with the GCP change below (+1,032 for these waits
alone).

Until 2026-12-22 `Cpu::fetch8` also charged every code byte the wait states of a data access (chip
select, cartridge, frame-buffer contention), on top of the prefetch cycles' own, and moved the
frame-buffer arbitration state for code run from there. It now reads through `Sys::code8`, which
charges nothing: `Cpu::biu` alone accounts for code fetches. Effect: the DOS boot 13,805,050 ->
13,804,833 instructions; Vyper's tempo against the recordings is unchanged (1.0003x, 0.9991x).

## GCP speed from The 8-Bit Guy's video

The 8-Bit Guy's "Mindset-The graphics workstation you've never heard of!" (2019, real Mindset,
CGA monitor) runs GW-BASIC's SATURN.BAS from 9:28. Its pre-render draws a view, GETs it and clears
the screen 14 times; the clears come every 0.583 s in the video (6 periods, 30 fps). The same
program here:

| `GCP_CLOCKS_PER_OP` | 1 | 2 | 4 |
|---|---|---|---|
| Seconds per view | 0.542 | 0.567 | 0.584 |

The CPU side is pinned by Vyper's tempo (1.000x), so the 7% gap at 1 clock is GCP time (CLS and the
fills are big blits). 4 clocks, one bus cycle per 16-bit access, matches. Vyper in the same video
(10:55) redraws every 6 fields (~10 Hz); here it redraws every 5-6 at 1 clock, every 6 at 2 and 4.
The BLITTER-speed test below disagrees somewhat: at 4 clocks `tools/blt128.asm` does 174 passes
per 10 s, 0.86x its 1-clock rate, where the video fit put real hardware at 0.97x (but only within
0.8x-1.2x). The video also says the Mindset has 64 KB base RAM, 16 colours on a CGA monitor, and
that GW-BASIC's objects keep moving after Ctrl-C (the GCP runs them on its own), which the
emulator does. Effect of 4 clocks: SAMPLE2 -5.3% instructions in 2700 frames (22,604,433),
SATURN -7.9% (34,073,425), the DOS boot -944 instructions (the logo is its only blit work); AT.BAS 66 collision
hits in 12,000 frames; Vyper's title tempo stays at 0.9975x.

## Blitter speed vs real hardware

tschak909's YouTube video "MINDSET Computer Demo: BLITTER speed." (Aug 2019, a real Mindset
filmed on a monitor, 60 fps) runs 128 16x16 16-colour ghosts per BIOS BLT COPY call (INT EFh
AH=08h) at random positions, repeated. `tools/blt128.asm` does the same (opaque, as the video's
black gaps between ghosts show; new random positions each pass; ghost data in system RAM). Its
program is not public, so this compares how fast the pile churns: the fraction of the ghost area
that changes between frames 1, 2, 3, 4, 6, 8 and 16 frames apart, divided by the change between
unrelated frames:

| Frames apart | 1 | 2 | 3 | 4 | 6 | 8 | 16 |
|---|---|---|---|---|---|---|---|
| Video | 0.354 | 0.538 | 0.659 | 0.746 | 0.833 | 0.885 | 0.976 |
| Emulator | 0.326 | 0.535 | 0.669 | 0.754 | 0.853 | 0.902 | 0.964 |

The best time-scale fit puts real hardware at 0.97x the emulator's speed, with the fit error
doubling at 0.8x or 1.2x: the emulator's BIOS + GCP blit path (~20 passes of 128 ghosts per
second, ~2,600 blits/s) matches real hardware within about 10%. The test is dominated by the
BIOS's per-blit software (GCP_CLOCKS_PER_OP 1 -> 2 -> 4 only moves it 20 -> 19 -> 17 passes/s), so
it bounds the GCP's own speed only loosely; SATURN.BAS bounds it better (see above: 4 clocks,
174 passes per 10 s here).
Unknowns: the demo's own per-pass overhead (C `rand()` and its loop), its exact region and ghost
image, and the camera's exposure.

## DRAM refresh

Nothing on the CPU board refreshes DRAM by itself: the frame-buffer control sheet starts a RAS
cycle only for a display read-processor, GCP or 80186 bus cycle, and the 32 KB system RAM's
address mux switches to the graphics bus on "+RP BGT", so the display's fetches refresh those
rows as a side effect. The rest of system RAM is refreshed by software: the BIOS leaves 80186 DMA
channel 0 running as a refresh channel (control F7B3h: word transfers, memory to memory, source
incrementing through RAM, destination fixed at FFFFEh in the ROM, high priority, requested by
timer 2), with timer 2 counting to 23 at CLKOUT/4: one transfer every 15.3 us (65.2 kHz, 256 rows
in 3.9 ms). The chip selects are set to 0 wait states (UMCS E03Ch, LMCS 3FFCh).

Each transfer is two 4-clock bus cycles, as before. What changed: the 80186's execution unit runs
on from its prefetch queue while DMA holds the bus, so a transfer now goes into the bus model
(`Cpu::biu`) instead of stopping the CPU. It takes the next instruction's idle bus clocks (which
then do not refill the queue), and the CPU waits only for what does not fit, or for the whole
transfer if too few code bytes are queued to start. An interrupt acknowledge waits for it. This
covers isolated transfers only (the refresh, one floppy byte at a time): while a channel keeps
requesting after a transfer, DMA keeps the bus and the CPU's next bus cycle waits for the burst to
end, so the CPU does not run (as before). Overlapping bursts too broke hard-disk boot: the Hard
Disk BIOS cart's PC-port accesses go through the I/O trap, whose 2-word FIFO record DMA channel 1
drains, and the CPU's next instruction (often another trapped access) landed between the two
words, so the cart retried forever at the MINDSET logo. Without the prefetch model a transfer
still stops the CPU. With bursts held: the DOS boot 14,002,409 instructions, SAMPLE2 22,527,533,
SATURN 33,966,168; Vyper tempo 1.000x. Refresh used to cost 8 of every 92 clocks (8.7%); now most of it is hidden. Effect: the
DOS boot +3.4% instructions (14,045,250), SAMPLE2 +1.3%, SATURN +1.9%, both drawing correctly;
AT.BAS 80 collision checks in 12,000 frames; Vyper's title-music tempo against the real-hardware
recording moved from 0.985x to 1.000x. The display's own refresh of the 32 KB system RAM costs
nothing extra beyond its fetches (already modelled).

## Default screen position

Without an NVRAM file the screen position (NVRAM byte 0x1E) is 77h, which centres the picture in
the 752x480 raster: a 640x400 screen has borders of 51/61 pixels left/right and 37/43 lines
top/bottom. The FPGA core uses 6Dh (96/16 and 32/48), the value the BIOS itself writes after a
"Power Fail" (F800:6EBC in v1.07). That default may have looked centred on a 1984 TV, whose visible
area need not match this raster; this has not been checked on real hardware. Saved NVRAM files keep
their own position, and a blank one still gets the BIOS's 6Dh.

## PC port reads and NMI

A read of a PC port (0000h-7FFFh) raises NMI once DMA channel 1 has drained the I/O trap FIFO;
writes raise only INT0. The FPGA core ties NMI to 0 and MAME's model has the trap on INT0 only, so
this deviates from both. It is inferred from the BIOS, not from the schematics or real hardware:

- The INT 02h handler (F800:6558 in v1.07, F000:6C8C in v2.10) clears the 80186's DMA halt bit
  (DHLT, which an NMI sets), reads 8048h to clear the trap, sends INT0's end of interrupt, runs the
  port emulation and returns with its result in AX.
- The INT0 handler (F800:0E64) runs the same emulation but restores the old AX, so a read serviced
  there always returned 0.
- INT0 is also blocked while the keyboard's INT3 is in service, so an INT 09h handler could never
  have read port 60h through it.

With NMI, a test program that hooks INT 09h and reads port 60h gets 1E 9E 30 B0 ... for typed
"ab..." on both BIOSes, with or without STI and chaining to the BIOS; before, every read gave 0.
The time between the end of the DMA transfer and the NMI is not known; here it is taken before the
next instruction. The CPU sets DHLT on an NMI and clears it on IRET, per Intel's data sheet.

## Floppy rotation

The FDC model used to start a sector's data 32 us after the command. Now the disk turns at
300 RPM: 6,250 MFM byte times (200 ms) per revolution, its angle taken from the emulated time.
Sectors sit on the track in the IBM MFM layout: 146 bytes from the index pulse to the first ID
field (gap 4a, sync, index mark, gap 1), then one sector every 654 bytes (ID field 22, gap 2 22,
data sync and mark 16, 512 data bytes, CRC 2, gap 3 80, the PC's GPL), packed closer on tracks
with more sectors than fit (Vyper's 11-sector track 0). Sectors are in numerical order (the
interleave an IMD file records is only used for the disks in "Mixed sector sizes" below); GW-BASIC's key sector (R=90h on track 40) is the only one
on its track. So:

- READ/WRITE DATA wait for the sector's ID field to come round, then its data (up to 200 ms; 100
  ms on average). Multi-sector transfers continue with the next sector one pitch later, without
  losing a turn; a sector that arrives too late for its data waits a whole turn (the real 765
  would report an overrun instead).
- A sector that is not on the track (No Data / wrong cylinder) takes until the second index
  pulse, as on the 765 (200-400 ms), instead of 50 us. With no disk the result still comes at
  once (the drive's READY handling is not modelled).
- READ ID returns the first ID field to pass the head (it returned R=1 every time).
- FORMAT TRACK starts at the index pulse, asks for each sector's C, H, R, N one pitch apart and
  ends at the next index pulse: one revolution a track.

Not modelled: index pulses as a signal (the Mindset's 765 does not expose them). Motor spin-up:
see "Floppy motor spin-up". The FPGA core and MAME
do not model rotation. Effect: the DOS boot 14,002,409 -> 13,866,128 instructions (the CPU waits
for sectors in the BIOS's polling loops); Vyper loads and its title-music tempo stays at 0.9975x,
while the match with the real-hardware recording improves (correlation 0.64 -> 0.79); copy-
protected Odesta Chess and GW-BASIC (AT.BAS, SATURN.BAS) still run; DOS 2.11 FORMAT formats a
360 KB disk that mtools reads.

## Floppy seek and head timing

Seeks used to take a fixed 100 us (the FPGA core's figure). Now the 765 uses the times SPECIFY
gives it. The BIOS sends CFh 02h and DOS DFh 02h, the IBM PC's values; at 250 kbit/s the 765's
units are twice the data sheet's 8" ones, so:

| SPECIFY field | Time | BIOS | DOS |
|---|---|---|---|
| SRT (step rate) | (16 - SRT) x 2 ms | 8 ms | 6 ms |
| HUT (head unload) | HUT x 32 ms (0 = 512 ms) | 480 ms | 480 ms |
| HLT (head load) | HLT x 4 ms (0 = 512 ms) | 4 ms | 4 ms |

- SEEK steps |target - PCN| times and RECALIBRATE PCN times (at most 77), each one step time; the
  seek interrupt comes after the last step (100 us when there is nothing to step). The head is
  assumed to be where the PCN says.
- Head load: a read, write, Read ID or format that finds the head unloaded (another drive's, or
  more than HUT since the last such command ended) waits HLT before it looks for ID fields.
- Head settle: the 765 does not time it; software does (the BIOS waits after a seek). The drive
  cannot read until its head settles, modelled as 15 ms (typical for 5.25" DD drives) after the
  last step pulse during which ID fields go by unread. A command started sooner waits for the
  first ID field after it, which can cost a revolution.

Effect: the DOS boot 13,866,128 -> 13,841,508 instructions; Vyper, Odesta Chess, GW-BASIC (AT.BAS,
SATURN.BAS), DOS 2.11 FORMAT and both hard-disk boots unchanged in behaviour; Vyper's title tempo
stays at 0.9975x (correlation 0.78).

## Floppy motor spin-up

Port 8050h bit 1 switches the motor of the drive bit 0 selects; as in the FPGA core and MAME,
selecting one drive stops the other's motor. A drive reaches speed 500 ms after its motor starts
(the IBM PC's diskette table allows 500 ms for 5.25" DD drives; the Mindset's drive is not
documented). Until then its ID fields are unreadable, but index pulses still come, and the 765
gives up at the second one: a read issued soon after the motor starts ends with Missing Address
Mark (ST1 01h) at about 400 ms, and the BIOS retries. A command for a drive whose motor is off
waits (busy, no RQM) until software turns the motor on; turning it off mid-command is not
modelled.

The BIOS issues its first read 61-75 ms after starting a motor, so with this model the first
read after each motor start (boot, and every switch between drives A and B) fails once and is
retried; DOS boots, Vyper, Odesta Chess, GW-BASIC (AT.BAS, SATURN.BAS, reading drive B), DOS
2.11 FORMAT and the `mindset360.imd` demos all run. Effect: the DOS boot 13,841,508 ->
13,804,261 instructions; Odesta Chess reaches its board later (between frames 3000 and 3600);
Vyper's title tempo stays at 0.9975x.

## Floppy overrun

Data bytes used to wait for the host: a late DMA or CPU read just made the next byte later. Now
they come every 32 us from the disk's own timing (one after another from the first byte of each
sector's data field), and the 765 stops a READ/WRITE DATA or FORMAT with Overrun (ST0 40h, ST1
10h, INT) when a byte is not taken, or on a write not given, before the next one is due. None of
the floppy software tried (DOS boot, Vyper loading during play, Odesta Chess, GW-BASIC, SAMPLE2,
DOS 2.11 FORMAT, SYSFONT writing) overruns. The DMA request is seen at the end of a CPU step and
served at the start of the next, so a step longer than a byte time (~190 CPU clocks) could cause
an overrun real hardware would not have; the GCP's HOLD time, charged in one piece when a blit
starts, is the likeliest source, as real hardware interleaves DMA with the GCP's accesses. Effect:
the DOS boot 13,804,261 -> 13,805,050 instructions.

## Mouse port

The keyboard MCU scans two controller ports the same way: select bit 13 low reads port A and bit
15 low port B, each with the axis (bit 12) and nibble (bit 11) selects. The BIOS returns port A's
switches in AL and its X/Y change in BX/CX, port B's in AH and DX/SI (INT EEh AH=1Fh, Developer's
Guide 10-6). The FPGA core and MAME put a switch joystick on A and the mouse on B, so a program
that reads only mouse A (tschak909's MOUSE.EXE on `mindset360.imd`: `dx = BX; dy = CX`) saw the
idle joystick's lines (nibbles Fh: -1, -1) every time the mouse moved, and its cursor ran off the
top left. `--mouse-port a` puts the mouse in port A and the joystick in B; MOUSE.EXE's cursor then
follows the mouse (it does not clamp its own x/y, so it can leave the screen). Port B stays the
default (PC Paintbrush and Vyper's joystick were tested that way).

### Steps of -1 can get lost

The keyboard firmware (`kbd_v3.0`, 247h-258h) drops a scan when both nibbles of all four counters
are equal and nothing changed since the scan before. That is how it ignores idle joysticks and
empty ports, but a mouse that moves by -1 (FFh) scan after scan looks the same. Measured with
INT EEh AH=1Fh on both BIOS versions: +1 per frame for 100 frames gives +100, -1 gives -53, -2
gives -200. +17 (11h) is lost the same way. The emulator runs the firmware, so it does this too.
Whether a real mouse does depends on its counters, which are modelled after MAME.

The window therefore holds a lone -1 for up to four frames and sends it with the next one
(`Pairs` in `window.rs`). `--mouse` sends exactly what it is told.

### Keys get lost while the mouse moves

The keyboard firmware reads the ports every 20 ms and queues 5 bytes if a mouse has moved. It sends a
byte every 4 ms, so a mouse that never rests takes the whole line, and every key makes the queue
longer. The queue has 20 places. The mouse code (262h-26Dh) does not check whether it is full, and a
full queue looks empty, so all 20 bytes are gone: after about 8 keys, if the mouse moved in every
single scan. The BIOS then waits for the rest of a packet, takes it from the next one, and reads
that one's last byte as a key (a movement of 3 down types `2`). Both BIOS versions do this. It
follows from the firmware's own counts and not from its clock, so a real Mindset should do it too,
but nobody has checked.

The window and the web page therefore hold movement back while more than 5 bytes wait
(`Board::mouse_motion`), and send it a moment later. `--mouse` sends exactly what it is told.
`crates/mindset/tests/keyboard.rs` checks both.

## IMD disks take writes

IMD images used to be mounted write-protected, because the emulator does not write IMD files
back. IMD records no write-protect tab, so programs that save to their disk got "Write protect
error". Now an IMD disk takes writes in memory; they are lost on exit (`--save-disks` says
"not saved" for it). Convert to a raw image to keep changes.

## Mixed sector sizes

A disk image used to be flattened to 512-byte sectors numbered from 1, so an IMD file with anything
else lost those sectors. Now an IMD image with a sector that has no place in that layout (another
size, a number outside the track's range, or an ID field naming another cylinder or head) is kept
track by track (`Disk::tracks`): each sector's C, H, R, N and data, in the order the file records.
Loading prints ", mixed sectors" for it. All other images, Vyper, Chess and the GW-BASIC key disk
among them, stay flat and behave as before (DOS boot still 13,804,866 instructions).

On such a disk READ/WRITE DATA look for the whole ID field, size included (else No Data, with Wrong
Cylinder if an ID on the track names another one), the head select line picks the side whatever the
ID's H says, READ ID returns the recorded ID, a track without sectors gives Missing Address Mark,
and FORMAT TRACK replaces the track with whatever it is given. Sectors have standard gaps, shrunk
to fit. Not modelled: IMD's deleted-data and CRC-error marks (read as good data), SK, and DTL for
N = 0. Raw images and flat disks still hold 512-byte sectors only, also after a FORMAT with others.

Microsoft Flight Simulator 2.1 and 2.12 use this: 512-byte sectors on track 0, then five 1024-byte
ones numbered 101-105. Both now load through the BIOS's INT 13h (1.07 and 2.10) to their first
question, and stop there because they replace INT 0Fh, the Mindset's keyboard interrupt.

## mindset360.imd demos

`mindset360.imd` (a 360 KB DOS disk made with HxC, cylinders 40-41 empty) holds 12 Open Watcom C
demo programs: BLT, BOXES, COLORBARS (run as `colorb~1` under DOS 2.11), DESTBUFF, FBDUMP, FONT,
MOUSE, POLYGON, POLYLINE, SCENE, SYSFONT and VBI. All run (DOS on `dos.imd` in A:, the demo disk
in B:); MOUSE needs `--mouse-port a` (see "Mouse port"). Their sources are tschak909's
mindset-examples. FBDUMP and SYSFONT write files to the disk, which needed the change above. DESTBUFF prints
"Width: 160 Height: 200" and exits.

BLT is the program in tschak909's "BLITTER speed" video (the same 128-ghost pile, one BLT COPY
call per 128 ghosts). This build does 26 ghosts a frame here (6 calls in 30 frames; ~125
instructions of its own per ghost, Watcom `rand()` with three MULs and `kbhit()`, plus ~190 of the
BIOS's), and its frame-difference curve (1 frame apart: 0.18 of saturation) is slower than the
video's (0.354), which the 1-2 clock GCP builds hardly change (0.199, 0.193). If the video ran this
exact build, real hardware runs it ~1.7x faster than the emulator; `tools/blt128.asm`, with no C
overhead, matched the video. The disk's BLT was built in 2026 and may differ from the 2019
program, so this is not yet evidence against the CPU timing (which Vyper's tempo and SATURN.BAS
support).

## Vyper audio comparison

`cargo test --release -p mindset --test sound_reference -- --nocapture` checks this: it runs
Vyper in the emulator, finds each recording in the title music (which starts ~19.5 s after
power-on and loops every 14.8 s) and compares them. `vyper-good-1.wav` (22 s) covers the whole
tune, `vyper-good-2.wav` 3 s of it. Both look like analog captures of a real machine, but where
they come from is not documented.

| | 22 s recording | 3 s recording | Test limit |
|---|---|---|---|
| Tempo | 1.0003x | 0.9987x | 0.5% |
| Timing error of any 2 s stretch | 1 ms | (too short) | 30 ms |
| Tuning | -1.4 cents | -3.1 cents | 8 cents |
| Partials found (theirs / ours) | 99% / 98% | 99% / 98% | 90% |
| Loudness changes | 0.7 dB | 0.4 dB | 1.5 dB |
| 125 Hz-1 kHz balance | within 2.2 dB | within 2.2 dB | 3 dB |
| 1-2 kHz / 2-4 kHz | +1.7 / +6.0 dB | +2.9 / +5.0 dB | printed only |

Deliberate faults show what it can tell: no prefetch queue (tempo 1.06x), the Sound MCU's clock
1% slow (tuning), a stuck DAC bit (similarity) and a low-pass set far too low (balance, loudness) all
fail. An ignored volume register or a DAC without hold-time weighting pass here, because Vyper's
music hardly depends on them, but fail `--test sound`. Not covered by any recording: sound modes
Vyper's music doesn't use, effects, the stereo module and the beeper.

Both recordings are duller than the emulator above 1 kHz by about the same amount, so the real
output stage may roll off earlier than the FPGA core's 3.58 kHz filter; two captures of unknown
origin are not enough to change it.

For other music, record the emulator with `--wav` and run
`cargo run --release -p mindset --example sound_compare -- <real.wav> <emulator.wav> [ab.wav]`;
`ab.wav` has the real machine on the left and the emulator, lined up, on the right.

The first comparison, which led to the CPU timing work:

Title music (no input, ~8-31 s after boot) recorded with `--wav`, against `vyper-good-2.wav`
(3 s, 48 kHz) and the MiSTer Verilator sim's `--wav`:

| | Reference | This emulator | FPGA sim |
|---|---|---|---|
| Pitch (low voice) | 243.1 / 306.5 / 324.4 Hz | 242.8 / 305.9 / 323.8 Hz | 242.8 / 305.9 / 323.7 Hz |
| Long note | 0.60 s | 0.57 s (0.61 s with prefetch model) | 0.53 s |
| Tempo vs reference | 1.00 | 1.07x (0.985x with prefetch model, 1.000x with DMA overlap) | 1.13x |
| RMS | 3334 (capture gain) | 6581 | 6607 |

Slowing the emulated CPU by 7% makes the tempo match, while the GCP blit cost has no effect,
so the tempo depends on instruction timing. The prefetch-queue model (no tuning constants: the
80186's 6-byte queue and 4-clock bus cycle) brings it to within ~1.5%, and overlapping the DRAM
refresh DMA with execution (see "DRAM refresh") to 1.000x (best time-stretch match of the 8-31 s
envelope against the reference, 0.25% steps; correlation 0.60 -> 0.68). The spectrum matches the FPGA sim within ~1 dB up to
16 kHz. The reference is darker above 1 kHz and its channels differ by 2.7% in gain, so it went
through an analog path (the board's real output stage and the capture) that neither core models.

## Video Titler and 128 KB cartridges

The Developer's Guide memory map gives each cartridge slot 128 KB (Cart 1 80000-9FFFF, Cart 2
C0000-DFFFF). The FPGA core maps a 64 KB window in Cart 1 and 32 KB in Cart 2, which is
enough for the Hard Disk BIOS cart but not for the Video Titler v1.06: four 27256 EPROMs,
128 KB. Its entry code copies from C800:0 and C700:0, so it is a
Cart 2 cartridge (in Cart 1 it shows a blank screen). ROMs 2 and 4 are the low (even) and
high (odd) bytes of the lower 64 KB; ROMs 1 and 3 are those of the upper 64 KB:

    --cart2-lo rom2_27256.bin,rom1_27256.bin --cart2-hi rom4_27256.bin,rom3_27256.bin

Each `-lo`/`-hi` list is concatenated, then the two sides are interleaved. A ROM bigger than
the slot's window grows the window to 64 KB, and the rest is mapped at the slot's upper
64 KB (zero-filled to 64 KB; writes there are ignored). Pure and hybrid NVRAM carts keep the
core's windows. The Titler runs: title screen, "ARE YOU USING A PREVIEW MONITOR?", then the
editor, and typed text appears in its preview window. The title screen uses genlock (see
"Genlock").

A later Hard Disk BIOS cart, x1.27, also loads this way. It hangs with the default drive
type and boots with `--hd-type 0` (see "SASI drive types").

## Genlock

The FPGA core stores the palette key bit and VDP register 5 but has no video input, so it
ignores both. The emulator takes an external picture with `--genlock`: a still PNG (scaled
to the 752x480 raster), a raw RGB24 file of 752x480 frames (looped), or `-` for such a
stream on stdin, one source frame per emulated frame (e.g. a clip or a webcam through
`ffmpeg ... -vf scale=752:480 -r 60 -f rawvideo -pix_fmt rgb24 -`).

The BIOS's SET DISPLAY SYNC FEATURES (INT EEh AH=06h) sets, from AL (traced with a test
program):

| AL bit | Function (guide) | Hardware |
|---|---|---|
| 0 | genlock | VDP register 5 bit 9 (0x0200) |
| 2 | interlaced sync | display control (0x8322) bit 7 (see "Interlaced display") |
| 3 | fixed phase | VDP register 5 bit 8 (0x0100) (see "Fixed phase and the composite output") |

With genlock on, every palette colour whose key bit (bit 9 of the palette word, "key onto
external video") is clear shows the external picture, border included; keyed colours stay
opaque. That follows the guide ("If genlock is enabled, only those colors with the key bit
set are displayed"). The BIOS's default palettes have no key bits, so enabling genlock
without setting a palette makes the whole screen transparent. The key is applied per pixel
when each line is drawn, so it follows palette and register changes between lines.

With no `--genlock` source, transparent colours show black. On real hardware genlock locks
to the external sync, so with nothing plugged in the picture would lose sync instead.

The Video Titler turns genlock on for its title screen and keys its text, so "MINDSET VIDEO
TITLER" appears over the external picture. Its editor screen is opaque, with or without a
preview monitor.

## Interlaced display

The FPGA core, like MAME, draws a progressive 752x480 raster at twice the NTSC line rate: each of
the Mindset's 262.5 scan lines per field is two raster lines, 200-line data is line-doubled, and the
400-line modes show all 400 rows every frame. Neither decodes interlace. The real machine drives a
15.7 kHz TV or monitor: 200-line modes put each row on one scan line per field, and interlaced
sync alternates even and odd fields, the odd one half a scan line lower.

What turns interlace on (traced through the BIOS):

- SET DISPLAY SYNC FEATURES (INT EEh AH=06h) AL bit 2 sets display control bit 7: interlaced
  sync for 200-line data, "an even/odd scan line pair to display each row".
- SET SCREEN MODE 5 and 6 (320x400 4 colours, 640x400 2 colours, "interlaced" in the guide's
  mode table) set only the interleave bit (display control bit 11, high byte 0x8B / 0x8A), never
  bit 7, so a 400-line mode must interlace by itself.
- The Video Titler runs in 320x200 16 colours with bit 7 set (display control 0x91D0).

Modelled, with half a scan line = one raster line:

- The VDP keeps a field flag that toggles every frame while interlaced (bit 7, or a native
  400-line mode) and stays even otherwise.
- A field draws only its own lines: raster line dy + 2k + field shows scan line k, that is
  row k of 200-line data or row 2k + field of 400-line data. The other field's lines stay as
  they were (a weave, like the phosphor's persistence), so a still picture is the same as
  before, pixel for pixel (checked with mode 6 text, the AH=06h bit in a 200-line mode and the
  Titler), while anything that moves shows interlace combing, refreshed at 30 Hz per line.
- The scanline interrupt (INT2) is one raster line later on odd fields, as the guide says: line
  199 "is effectively the 398th (on even line passes) or 399th (on odd line passes) line
  displayed". The display read processor's fetch windows move with it.

Not modelled: VDP register 5 bit 7 (the RTL's "field / palette-ready" bit) reads 1 always, as in
the RTL; the BIOS's VBlank handler reads the register and discards the value, so whether it
shows the field is unknown. Frames stay 525 raster lines (262.5 scan lines) whether interlaced
or not. Effect: the DOS boot is unchanged (DOS never interlaces); mode 6 and the Titler run a few
instructions apart because odd-field interrupts and fetch windows move.

## Mindset II display bank port (8200h)

The Mindset II has 128 KB of video memory, and the display reads one 32 KB bank of it. VDP register
5 bit 11 picks the 32 KB half (as in the FPGA core); I/O port 8200h, which neither the FPGA core nor
version 0.1.6 decodes, picks the 64 KB:

| 8200h bit 0 | reg 5 bit 11 | Display reads |
|---|---|---|
| 1 (normal) | 1 | B8000h-BFFFFh |
| 1 | 0 | B0000h-B7FFFh |
| 0 | 1 | A8000h-AFFFFh |
| 0 | 0 | A0000h-A7FFFh |

This was derived from the code of BIOS 2.10 and from PC Paintbrush II 3.11, not checked on a real
Mindset II. INT EEh AH=42h (F000:2770) writes AL to the port, at once for AL = 0 or 1; with bit 4 or
5 of AL set, the display interrupt (F000:5913) writes it at the next frame. Paintbrush gets 640x400
in 4 colours from a 200-line mode this way: interlaced sync, with AX=4210h or 4211h every frame, so
that the even lines come from B8000h and the odd ones from A8000h.

Assumptions: only bit 0 of the low byte counts, the port is 1 after a reset (the BIOS does not have to
set it for its own screen), reading it gives 0, and the VDP's interrupt data (register 1, the pixels
at the interrupt position) comes from the displayed bank, so it follows the port too. Only the exact
address 8200h is decoded. A machine with 32 KB of video memory ignores the port.

## Fixed phase and the composite output

The guide says fixed-phase synchronization (INT EEh AH=06h AL bit 3, VDP register 5 bit 8)
"provides more flexibility in pixel-by-pixel color mixing and prevents flashing on the display.
However, it also changes the television display so that some pictures may appear distorted."
Neither the FPGA core nor MAME has a composite output, so they ignore the bit. On an RGB monitor
it changes nothing.

It concerns the NTSC colour subcarrier (3.579545 MHz, a quarter of the 14.318 MHz pixel clock). A
standard line is 227.5 subcarrier cycles, so the subcarrier's phase at the start of a line flips
180° every line and moves on each frame. Detail near the subcarrier frequency, such as a 640-wide
1100 pixel pattern (exactly one cycle), decodes on a TV as an "artifact" colour whose hue follows
that phase: with the standard phase it alternates line by line and changes every frame (the
"flashing"); with the phase fixed per line it is one steady colour, so dithered pixel patterns mix
into new colours. A signal whose phase does not advance 180° per line is non-standard, hence "may
appear distorted" on some sets.

Software confirms that reading: Vyper reads GET SCREEN MODE and, only when BX bit 14 (TV
operation) is set, calls AH=06h with AL=08h. That is the default configuration (BX = 4005h). Its
hangar and tunnel scenes (from about frame 5500 after a key at 1850) draw walls in fine vertical
stripes that are meant to blend into a solid colour on the TV. The Video Titler sets genlock but
not fixed phase. A DOS utility on `dos.imd` (hex-digit arguments) and several programs on
`test_c_boot.hdv` also call AH=06h.

`--composite` shows what a TV would show. The emulator's raster line is half a scan line, so each
of its 910 positions is one 14.318 MHz clock: 4 per subcarrier cycle (640-wide pixels are a
quarter cycle, 320-wide ones half). Each line is encoded as Y + I cos θ + Q sin θ (θ in 90° steps)
and decoded with a one-cycle box filter for luma, synchronous demodulation and a two-cycle box
filter for chroma, then converted back to RGB. The subcarrier phase at a scan line's start is
continuous with the standard line length: +180° per scan line (227.5 cycles) and +270° per
525-raster-line frame (262.5 scan lines). With fixed phase it is the same on every line.

Checked with a 640x200 two-colour test program: a 1100 pattern decodes as alternating yellow and
blue lines that turn green and magenta on the next frame, and as solid, steady magenta with fixed
phase; flat colours come through unchanged (unit tests check both). Vyper's striped walls at
frame 6000 become a solid brown under `--composite`.

Hue against a real machine: Tech Time Traveller's video "Accelerated graphics in 1984! The Mindset"
(43:00-44:30) shows Vyper through a real Mindset's composite output. The flat colours give the
capture's levels and tint; with those removed, the striped areas give the phase at the picture's
left edge: 250° from the normal palette and 245-250° from the bright one of the hit flashes. The
emulator uses 248°. (The FPGA simulator's preview uses -45° at the frame's edge, which is 225° at
the default position.)

| Stripes | Real capture | Emulator |
|---|---|---|
| rose / olive (gate walls) | brown (50,30,2) | (127,79,0) |
| rose / white (buildings) | hot pink (255,88,230) | (246,107,255) |
| white / olive (outer walls) | dark green (34,76,3) | green, much brighter |

The emulator's dark colours are lighter because the capture crushes black: it shows flat olive
(73,73,36) as (2,4,1). That does not fully explain the outer walls.

The real hues stay the same while Vyper shakes the screen position, so the phase is counted from
the picture's left edge. It used to be counted from the raster line's, which turned the hue with
every shake (orange buildings flashing white-green). In the capture two position steps move the
picture about 7.5 positions, so a real step seems to be 4 clocks, exactly one subcarrier cycle,
which would explain why the hue holds. The emulator keeps the FPGA core's 7.4 per step.

Not modelled: whether fixed phase lengthens
the line to 228 cycles (912 clocks; that would also change the line and frame timing) or restarts
the subcarrier at each line, since both give the same picture. The emulator keeps the timing.
The composite view costs host speed (the DOS boot runs at ~490% of real time instead of ~1450%).

## Printer module

The RTL has no printer module: this one is a deviation, in Slot 3 (`8140h`-`817Fh`) because the
stereo, RS-232 and SASI modules have the first three. Both BIOSes look for module ID `70h` in all six
slots. The module is an Intel 8255 (the chip on a photo of the real board is a P8255A-5), low byte
lane only, register = `port[2:1]`:

| Port | 8255 | Use in the BIOS |
| :--- | :--- | :--- |
| base + 0 | A, out | Data |
| base + 2 | B, in | Status: bit 7 BUSY, 6 -ACK, 5 paper out, 4 selected, 3 -ERROR |
| base + 4 | C, out | `19h` then `18h` is a strobe; `1Ch` then `18h` a reset |
| base + 6 | control | `82h` at power-on: A and C out, B in |

The status bits are worked out from what `INT 17h` does with them (`XOR C8h`), the control bits from
the values it writes; bit 4 of the control, always 1, has no effect here. The module's interrupt is not
modelled, since the BIOS doesn't use it. After each strobe BUSY lasts 50 us, which is a guess.

The printer (`crates/mindset/src/epson.rs`) follows Epson's codes, not one printer's look. Its letters
are the 8 x 8 ones in the BIOS ROM (`FF66Eh`: 128-255, `FFA6Eh`: 0-127), dots are drawn as rectangles
without ink spread, and letters sent by a program (`ESC &`), proportional spacing and the italic set at
128-255 are left out. Line feeds after a CR alone are decided for each page: a page is drawn both ways
until a line feed comes (then CR only moves the head) or the page ends without one.

Checked on BIOS 1.07 and 2.10, which gave the same pictures dot for dot: DOS `PRN`, Print Screen,
`INT EEh` function `23h`, a program that writes to `3BCh`-`3BEh`, and GEM Paint with the Epson driver of
Tandy's GEM 1.2. The boot without `--printer` has the same instruction count as before. Nothing was
compared with a real Mindset or a real printout.

## CompactFlash module

Neither the RTL nor any real Mindset has this module (`crates/mindset/src/ide.rs`): it was made up to
run XTIDE Universal BIOS. Its registers are those of the XT-CF cards for the PC, which fit a slot with even
ports only: ATA registers 0-7 at base + `00h`-`0Eh`, device control and alternate status at base + `1Ch`.
In module-ID mode it returns `9Dh` (ID `1Dh`, picked because no known module has it) and ignores writes.
It has 8-bit PIO only, no interrupt and no DMA. The card is busy for 200 us before each block of data,
which is a guess, so it says nothing about the speed of a real one. A transfer that would go past the end
of the card fails at once, before any data. Without `--cf` nothing changes (same instruction counts).

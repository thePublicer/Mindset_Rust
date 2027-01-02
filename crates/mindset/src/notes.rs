//! What the sound processors play, as a MIDI file.
//!
//! [`Recorder`] looks into the Sound MCU's RAM, where its firmware
//! (253006-001) keeps the pitch and volume of every voice, instead of
//! listening to the sound. So it hears every program, whether it plays with
//! the BIOS, with BASIC or straight through the ports, and envelopes are
//! already worked out. It changes nothing in the machine.
//!
//! RAM addresses are the ones SET SOUND REGISTERS (INT EEh AH=25h) writes.

use mcs48::Mcs48;

use crate::timing::TU_PER_SEC;

/// Time between two looks: 1 ms.
const STEP: u64 = TU_PER_SEC / 1000;
/// Pitch: low and high byte of each voice.
const FREQ: [(usize, usize); 6] = [
    (0x00, 0x01),
    (0x02, 0x03),
    (0x20, 0x22),
    (0x24, 0x26),
    (0x28, 0x2A),
    (0x2C, 0x2E),
];
const VOLUME: usize = 0x1C;
/// Amplitude modulation, bits 0-3. It replaces the volume.
const MODULATION: usize = 0x52;
/// Noise masks of voices 1 and 2 in mode 2.
const NOISE: [usize; 2] = [0x40, 0x42];
/// Count per hertz, and cycles that each voice holds the DAC, by mode.
const PER_HZ: [f64; 3] = [
    65536.0 * 81.0 / 800_000.0,
    65536.0 * 98.0 / 800_000.0,
    6.5536,
];
const SHARE: [&[u32]; 3] = [&[16, 27, 15, 23], &[24, 17, 55], &[8, 14, 12, 12, 12, 22]];
/// Volumes below this are silence.
const QUIET: u8 = 4;
/// Ticks per second: 480 a beat at 120 beats a minute.
const TICKS: f64 = 960.0;
const DRUMS: u8 = 9;

/// What one voice does at one moment. `key` is a MIDI note number.
#[derive(Clone, Copy, PartialEq)]
struct Tone {
    key: f64,
    noise: bool,
}

#[derive(Clone, Copy, Default)]
struct Voice {
    /// The note that sounds: when it began, its tone, and its loudest volume.
    now: Option<(u64, Tone, u8)>,
    /// Seen once, not yet believed: the two bytes of a pitch arrive one
    /// after the other.
    next: Option<(u64, Option<Tone>)>,
    /// Volume at the last look.
    volume: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Note {
    /// Milliseconds since the recording began.
    pub start: f64,
    pub end: f64,
    pub key: u8,
    /// 1-127, with the different loudness of the voices.
    pub velocity: u8,
    /// 0-5, or 6-11 on the stereo module.
    pub voice: u8,
    pub noise: bool,
}

#[derive(Default)]
struct Chip {
    /// 1-3 as in the BIOS guide's table, 4 for digitized sound, 0 for none.
    mode: u8,
    /// Modes whose code ran since the last look, a bit for each.
    ran: u8,
    voices: [Voice; 6],
}

impl Chip {
    /// The firmware has one loop for each mode; elsewhere it runs code that
    /// they share, or an interrupt.
    fn watch_mode(&mut self, pc: u16) {
        self.ran |= match pc {
            0x120..=0x1BF => 1 << 1,
            0x220..=0x2DF => 1 << 2,
            0x400..=0x44F => 1 << 3,
            0x450..=0x45F => 1 << 4,
            _ => 0,
        };
    }

    /// A command from the 80186 takes the firmware through mode 2's code for
    /// a moment, so a mode counts only when the last one has stopped.
    fn settle_mode(&mut self) {
        let ran = std::mem::take(&mut self.ran);
        if ran != 0 && ran >> self.mode & 1 == 0 {
            self.mode = ran.trailing_zeros() as u8;
        }
    }

    fn voice(&self, ram: &[u8; 128], v: usize) -> (Option<Tone>, u8) {
        let m = match self.mode {
            1..=3 if v < SHARE[self.mode as usize - 1].len() => self.mode as usize - 1,
            _ => return (None, 0),
        };
        let volume = if m == 2 {
            ram[VOLUME]
        } else if ram[MODULATION] >> v & 1 != 0 {
            0x80
        } else {
            ram[VOLUME + v]
        };
        let count = u16::from_le_bytes([ram[FREQ[v].0], ram[FREQ[v].1]]);
        // Above 7FFFh the pitch folds back.
        let hz = count.min(0u16.wrapping_sub(count)) as f64 / PER_HZ[m];
        if volume < QUIET || hz < 16.0 {
            return (None, volume);
        }
        let noise = m == 1 && v < 2 && ram[NOISE[v]] != 0;
        let key = 69.0 + 12.0 * (hz / 440.0).log2();
        (Some(Tone { key, noise }), volume)
    }
}

pub struct Recorder {
    begin: u64,
    next: u64,
    chips: [Chip; 2],
    notes: Vec<Note>,
    /// Added to the machine's time: loading a state makes that jump.
    shift: u64,
}

impl Recorder {
    pub fn new(now: u64) -> Self {
        Recorder {
            begin: now,
            next: now,
            chips: Default::default(),
            notes: Vec::new(),
            shift: 0,
        }
    }

    /// The machine's time went from `old` to `new` at once: go on as if it
    /// had not.
    pub fn jump(&mut self, old: u64, new: u64) {
        self.shift = self.shift.wrapping_add(old).wrapping_sub(new);
    }

    /// Called after every instruction; looks every millisecond.
    #[inline]
    pub fn watch(&mut self, now: u64, left: &Mcs48, right: Option<&Mcs48>) {
        let now = now.wrapping_add(self.shift);
        for (chip, mcu) in self.chips.iter_mut().zip([Some(left), right]) {
            if let Some(mcu) = mcu {
                chip.watch_mode(mcu.pc);
            }
        }
        if now >= self.next {
            self.next = now + STEP;
            self.look(now, [Some(&left.ram), right.map(|m| &m.ram)]);
        }
    }

    fn look(&mut self, now: u64, rams: [Option<&[u8; 128]>; 2]) {
        for (c, ram) in rams.into_iter().enumerate() {
            let Some(ram) = ram else { continue };
            self.chips[c].settle_mode();
            for v in 0..6 {
                let chip = &mut self.chips[c];
                let (tone, volume) = chip.voice(ram, v);
                let mode = chip.mode;
                let voice = &mut chip.voices[v];
                let same = match (voice.now, tone) {
                    (None, None) => true,
                    (Some((since, a, _)), Some(b)) => {
                        // Suddenly louder: the same note again. Not at once,
                        // as an attack raises the volume in steps.
                        let again = volume.saturating_sub(voice.volume) >= 24
                            && now > since + TU_PER_SEC / 30;
                        a.noise == b.noise && (a.noise || (a.key - b.key).abs() < 0.6) && !again
                    }
                    _ => false,
                };
                if same {
                    voice.next = None;
                    if let Some((_, _, loudest)) = &mut voice.now {
                        *loudest = (*loudest).max(volume);
                    }
                    voice.volume = volume;
                    continue;
                }
                let since = match voice.next {
                    Some((since, before)) if close(before, tone) => since,
                    // One byte turns a voice off: no doubt about that.
                    _ if volume < QUIET => now,
                    _ => {
                        voice.next = Some((now, tone));
                        continue;
                    }
                };
                voice.next = None;
                if let Some((start, t, loudest)) = voice.now.take() {
                    self.notes
                        .extend(note(self.begin, start, since, t, loudest, mode, c * 6 + v));
                }
                let voice = &mut self.chips[c].voices[v];
                voice.now = tone.map(|t| (since, t, volume));
                voice.volume = volume;
            }
        }
    }

    /// Notes that are over or still sound.
    pub fn len(&self) -> usize {
        let sounding = |c: &Chip| c.voices.iter().filter(|v| v.now.is_some()).count();
        self.notes.len() + self.chips.iter().map(sounding).sum::<usize>()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The notes so far, with those that still sound cut off at `now`.
    pub fn notes(&self, now: u64) -> Vec<Note> {
        let now = now.wrapping_add(self.shift);
        let mut all = self.notes.clone();
        for (c, chip) in self.chips.iter().enumerate() {
            for (v, voice) in chip.voices.iter().enumerate() {
                if let Some((start, t, loudest)) = voice.now {
                    all.extend(note(
                        self.begin,
                        start,
                        now,
                        t,
                        loudest,
                        chip.mode,
                        c * 6 + v,
                    ));
                }
            }
        }
        all.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.voice.cmp(&b.voice)));
        all
    }

    /// A MIDI file, one channel for each voice. It begins with the first note.
    pub fn midi(&self, now: u64) -> Vec<u8> {
        let notes = self.notes(now);
        let first = notes.first().map_or(0.0, |n| n.start);
        let tick = |ms: f64| ((ms - first) * TICKS / 1000.0).round() as u32;
        let mut events: Vec<(u32, u8, [u8; 3])> = Vec::new();
        for n in &notes {
            let channel = if n.noise {
                DRUMS
            } else {
                n.voice + (n.voice >= DRUMS) as u8
            };
            // Noise is a snare drum: MIDI has no pitch for it.
            let key = if n.noise { 38 } else { n.key };
            let (a, b) = (tick(n.start), tick(n.end));
            events.push((a, 1, [0x90 | channel, key, n.velocity]));
            events.push((b.max(a + 1), 0, [0x80 | channel, key, 0]));
        }
        events.sort_by_key(|e| (e.0, e.1));
        let mut track = vec![0, 0xFF, 0x51, 3, 0x07, 0xA1, 0x20]; // 120 beats a minute
        if notes.iter().any(|n| n.voice >= 6) {
            for v in 0..12u8 {
                let channel = v + (v >= DRUMS) as u8;
                track.extend([0, 0xB0 | channel, 10, if v < 6 { 0 } else { 127 }]);
            }
        }
        let mut last = 0;
        for (at, _, bytes) in events {
            number(&mut track, at - last);
            track.extend(bytes);
            last = at;
        }
        track.extend([0, 0xFF, 0x2F, 0]);
        let mut out = b"MThd\0\0\0\x06\0\0\0\x01\x01\xE0MTrk".to_vec();
        out.extend((track.len() as u32).to_be_bytes());
        out.extend(track);
        out
    }
}

fn close(a: Option<Tone>, b: Option<Tone>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.noise == b.noise && (a.noise || (a.key - b.key).abs() < 0.6),
        _ => false,
    }
}

fn note(
    begin: u64,
    start: u64,
    end: u64,
    t: Tone,
    volume: u8,
    mode: u8,
    voice: usize,
) -> Option<Note> {
    let ms = |at: u64| (at - begin) as f64 * 1000.0 / TU_PER_SEC as f64;
    let share = SHARE[mode.clamp(1, 3) as usize - 1];
    let part = *share.get(voice % 6)? as f64 / *share.iter().max()? as f64;
    Some(Note {
        start: ms(start),
        end: ms(end),
        key: t.key.round().clamp(0.0, 127.0) as u8,
        velocity: (volume as f64 / 255.0 * part * 127.0)
            .round()
            .clamp(1.0, 127.0) as u8,
        voice: voice as u8,
        noise: t.noise,
    })
}

/// A MIDI number: 7 bits to a byte, the highest first.
fn number(out: &mut Vec<u8>, n: u32) {
    for shift in [21, 14, 7] {
        if n >> shift != 0 {
            out.push((n >> shift) as u8 | 0x80);
        }
    }
    out.push(n as u8 & 0x7F);
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = TU_PER_SEC / 1000;

    struct Player {
        mcu: Mcs48,
        rec: Recorder,
        now: u64,
    }

    impl Player {
        fn new(pc: u16) -> Self {
            let mut mcu = Mcs48::new(true);
            mcu.pc = pc;
            Player {
                mcu,
                rec: Recorder::new(0),
                now: 0,
            }
        }

        fn set(&mut self, v: usize, hz: f64, mode: usize, volume: u8) {
            let [lo, hi] = ((hz * PER_HZ[mode - 1]).round() as u16).to_le_bytes();
            self.mcu.ram[FREQ[v].0] = lo;
            self.mcu.ram[FREQ[v].1] = hi;
            self.mcu.ram[VOLUME + if mode == 3 { 0 } else { v }] = volume;
        }

        fn run(&mut self, ms: u64) {
            for _ in 0..ms {
                self.now += MS;
                self.rec.watch(self.now, &self.mcu, None);
            }
        }

        /// Start, length, key and voice of every note, in whole milliseconds.
        fn heard(&self) -> Vec<(i64, i64, u8, u8)> {
            let whole = |x: f64| x.round() as i64;
            let notes = self.rec.notes(self.now);
            let line = |n: &Note| (whole(n.start), whole(n.end - n.start), n.key, n.voice);
            notes.iter().map(line).collect()
        }
    }

    #[test]
    fn notes_of_two_voices() {
        let mut p = Player::new(0x130);
        p.run(10);
        p.set(0, 440.0, 1, 200);
        p.set(3, 261.6, 1, 200);
        p.run(100);
        p.set(0, 440.0, 1, 0); // the same note again after 2 ms
        p.run(2);
        p.set(0, 440.0, 1, 200);
        p.run(100);
        p.set(0, 493.9, 1, 200);
        p.run(100);
        assert_eq!(
            p.heard(),
            [
                (11, 100, 69, 0),
                (11, 301, 60, 3),
                (113, 100, 69, 0),
                (213, 99, 71, 0)
            ]
        );
        assert_eq!(p.rec.len(), 4);
    }

    #[test]
    fn fades_attacks_and_wobbles_are_one_note() {
        let mut p = Player::new(0x130);
        for v in (4..=250).step_by(30).chain((0..=250).rev().step_by(5)) {
            p.set(0, 440.0 + (v % 3) as f64, 1, v);
            p.run(3);
        }
        assert_eq!(p.heard().len(), 1);
        // The loudest volume counts: 250 of 255, on a voice with 16 of 27 shares.
        assert_eq!(p.rec.notes(p.now)[0].velocity, 74);
    }

    #[test]
    fn half_written_pitch_is_no_note() {
        let mut p = Player::new(0x130);
        p.set(0, 440.0, 1, 200);
        p.run(50);
        p.mcu.ram[FREQ[0].0] = 0xFF; // the low byte of the next pitch
        p.run(1);
        p.set(0, 880.0, 1, 200);
        p.run(50);
        assert_eq!(p.heard().iter().map(|n| n.2).collect::<Vec<_>>(), [69, 81]);
    }

    #[test]
    fn a_visit_to_another_modes_code_changes_nothing() {
        let mut p = Player::new(0x130);
        p.set(3, 440.0, 1, 200);
        p.run(20);
        p.mcu.pc = 0x240;
        p.rec.watch(p.now, &p.mcu, None);
        p.mcu.pc = 0x130;
        p.run(20);
        assert_eq!(p.heard(), [(1, 39, 69, 3)]);
    }

    #[test]
    fn noise_is_a_drum_and_samples_are_nothing() {
        let mut p = Player::new(0x230);
        p.mcu.ram[NOISE[0]] = 0xFF;
        p.set(0, 440.0, 2, 200);
        p.run(20);
        assert_eq!(p.rec.midi(p.now)[30..33], [0x99, 38, 43]);
        let mut p = Player::new(0x452);
        p.set(0, 440.0, 1, 200);
        p.run(20);
        assert!(p.rec.is_empty());
    }

    #[test]
    fn midi_file() {
        let mut p = Player::new(0x410);
        p.run(500);
        p.set(5, 440.0, 3, 255);
        p.run(250);
        p.set(5, 0.0, 3, 0);
        p.run(5);
        let want = b"MThd\0\0\0\x06\0\0\0\x01\x01\xE0MTrk\0\0\0\x14\0\xFF\x51\x03\x07\xA1\x20\0\x95\x45\x7F\x81\x70\x85\x45\0\0\xFF\x2F\0";
        assert_eq!(p.rec.midi(p.now), want);
    }
}

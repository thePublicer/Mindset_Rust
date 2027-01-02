//! Sound output: the multiplying DACs on the Sound MCU ports and the
//! reconstruction filter chain, ported bit-for-bit from
//! `mindset_sound.sv`.
//!
//! * DAC: `s8(P1 - 0x80) * u8(P2)` (P1 = waveform, P2 = volume).
//! * 64-tick boxcar integrator on the 12 MHz Sound MCU clock (187.5 kHz).
//! * Three cascaded Chamberlin SVF stages (f = 1/8) forming a 6th-order
//!   Butterworth low-pass at ~3.58 kHz, in Q19.10 fixed point.
//! * 14.6 Hz first-order DC blocker (alpha = 2^-11, Q19.21).
//!
//! The DAC latches only change when an MCU writes P1/P2, so instead of
//! stepping every 12 MHz tick the integrator multiplies the held product
//! by the number of ticks it was held: the result is identical to the
//! per-tick RTL accumulator.
//!
//! Host samples average the 187.5 kHz filter outputs that fall in each
//! host sample period, like the MiSTer simulator's WAV recorder. Plain
//! point-sampling would fold the residue above 24 kHz back into the
//! audible band (~30 dB more energy at 16-24 kHz in Vyper's music).

use crate::timing::TU_SNDMCU;

/// Filter output rate in Hz (12 MHz / 64).
pub const FILTER_RATE: u32 = 187_500;
const BOX: u64 = 64;

/// Sign-extend the low `bits` of `v` (models RTL register widths).
#[inline]
fn wrap(v: i64, bits: u32) -> i64 {
    let s = 64 - bits;
    (v << s) >> s
}

#[derive(Clone, Copy, Debug)]
pub struct Channel {
    pub wave: u8,
    pub vol: u8,
    acc: i64,
    lp: [i64; 3],
    bp: [i64; 3],
    dc: i64,
}

impl Channel {
    fn new() -> Self {
        Channel {
            wave: 0x80,
            vol: 0,
            acc: 0,
            lp: [0; 3],
            bp: [0; 3],
            dc: 0,
        }
    }

    #[inline]
    fn product(&self) -> i64 {
        (self.wave.wrapping_sub(0x80) as i8 as i64) * self.vol as i64
    }

    /// One 187.5 kHz filter step; `acc_next` is the completed 64-tick sum.
    fn filter(&mut self, acc_next: i64) {
        let w = |v| wrap(v, 29);
        let input = w(wrap(acc_next, 22) << 4);
        let (lp, bp) = (self.lp, self.bp);
        // Stage 0: d0 = 2 - 1/16
        let hp0 = w(input - lp[0] - ((bp[0] << 1) - (bp[0] >> 4)));
        let bp0 = w(bp[0] + (hp0 >> 3));
        let lp0 = w(lp[0] + (bp0 >> 3));
        // Stage 1: d1 = 1 + 1/2 - 1/16 (input is the *registered* lp0)
        let hp1 = w(lp[0] - lp[1] - (bp[1] + (bp[1] >> 1) - (bp[1] >> 4)));
        let bp1 = w(bp[1] + (hp1 >> 3));
        let lp1 = w(lp[1] + (bp1 >> 3));
        // Stage 2: d2 = 1/2 + 1/16
        let hp2 = w(lp[1] - lp[2] - ((bp[2] >> 1) + (bp[2] >> 4)));
        let bp2 = w(bp[2] + (hp2 >> 3));
        let lp2 = w(lp[2] + (bp2 >> 3));
        // DC blocker tracks the registered lp2.
        let diff = wrap((lp[2] << 11) - self.dc, 40);
        self.dc = wrap(self.dc + (diff >> 11), 40);
        self.lp = [lp0, lp1, lp2];
        self.bp = [bp0, bp1, bp2];
    }

    /// Current output (`sat_q19_10_to_s16(lp2 - dc[39:11])`).
    fn output(&self) -> i16 {
        let ac = wrap(self.lp[2] - wrap(self.dc >> 11, 29), 29);
        (ac >> 10).clamp(-32768, 32767) as i16
    }
}

pub struct Audio {
    pub ob: Channel,
    pub st: Channel,
    pub stereo_en: bool,
    /// DAC port writes seen (debug statistic).
    pub dac_writes: u64,
    /// 12 MHz ticks elapsed (the RTL `lpf_div` is `tick % 64`).
    tick: u64,
    /// Host output rate; 0 (the default) disables sample generation.
    rate: u32,
    frac: u32,
    /// Sum and count of filter outputs in the current host sample.
    sum: [i64; 2],
    n: i64,
    out: Vec<[i16; 2]>,
    /// The on-board beeper (System MCU P2.5 low): a self-oscillating
    /// buzzer, heard on its own rather than through the line-out filter.
    pub beeper_on: bool,
    /// Buzzer pitch (not documented; see ACCURACY.md "Beeper").
    pub beeper_hz: u32,
    beeper_ph: u32,
    beeper_hi: bool,
}

/// Beeper level in the host samples (about -18 dBFS: the BIOS beeps the
/// Sound MCU near full scale at the same time).
const BEEPER_AMP: i64 = 4096;

impl Default for Audio {
    fn default() -> Self {
        Self::new()
    }
}

impl Audio {
    pub fn new() -> Self {
        Audio {
            ob: Channel::new(),
            st: Channel::new(),
            stereo_en: false,
            dac_writes: 0,
            tick: 0,
            rate: 0,
            frac: 0,
            sum: [0; 2],
            n: 0,
            out: Vec::new(),
            beeper_on: false,
            beeper_hz: 2400,
            beeper_ph: 0,
            beeper_hi: false,
        }
    }

    pub fn reset(&mut self) {
        self.ob = Channel::new();
        self.st = Channel::new();
        self.beeper_on = false;
    }

    /// Switch the beeper at time `t` (TU).
    pub fn set_beeper(&mut self, t: u64, on: bool) {
        if on != self.beeper_on {
            self.run_until(t);
            self.beeper_on = on;
        }
    }

    /// The beeper's contribution to this filter-rate sample.
    fn beeper(&mut self) -> i64 {
        if !self.beeper_on || self.beeper_hz == 0 {
            return 0;
        }
        self.beeper_ph += 2 * self.beeper_hz;
        if self.beeper_ph >= FILTER_RATE {
            self.beeper_ph -= FILTER_RATE;
            self.beeper_hi = !self.beeper_hi;
        }
        if self.beeper_hi {
            BEEPER_AMP
        } else {
            -BEEPER_AMP
        }
    }

    /// Host sample rate (0 = don't produce samples).
    pub fn set_rate(&mut self, rate: u32) {
        self.rate = rate;
        self.frac = 0;
        self.sum = [0; 2];
        self.n = 0;
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Drain the stereo samples produced so far.
    pub fn take_samples(&mut self) -> Vec<[i16; 2]> {
        std::mem::take(&mut self.out)
    }

    /// Integrate the held DAC values up to time `t` (TU).
    pub fn run_until(&mut self, t: u64) {
        let target = t / TU_SNDMCU;
        let (pob, pst) = (self.ob.product(), self.st.product());
        while self.tick < target {
            let pos = self.tick % BOX;
            let n = (BOX - pos).min(target - self.tick);
            self.tick += n;
            if pos + n < BOX {
                self.ob.acc += pob * n as i64;
                if self.stereo_en {
                    self.st.acc += pst * n as i64;
                }
                continue;
            }
            // Block complete: tick 63's product is included via acc_next.
            let ob_next = self.ob.acc + pob * n as i64;
            self.ob.acc = 0;
            self.ob.filter(ob_next);
            if self.stereo_en {
                let st_next = self.st.acc + pst * n as i64;
                self.st.acc = 0;
                self.st.filter(st_next);
            } else {
                self.st = Channel {
                    wave: self.st.wave,
                    vol: self.st.vol,
                    ..Channel::new()
                };
            }
            if self.rate != 0 {
                let l = self.ob.output();
                let r = if self.stereo_en { self.st.output() } else { l };
                let b = self.beeper();
                self.sum[0] += l as i64 + b;
                self.sum[1] += r as i64 + b;
                self.n += 1;
                self.frac += self.rate;
                if self.frac >= FILTER_RATE {
                    self.frac -= FILTER_RATE;
                    let avg = |v: i64| (v / self.n).clamp(-32768, 32767) as i16;
                    self.out.push([avg(self.sum[0]), avg(self.sum[1])]);
                    self.sum = [0; 2];
                    self.n = 0;
                }
            }
        }
    }

    /// Latch a DAC port write from the on-board (`stereo = false`) or the
    /// Slot 0 module's Sound MCU at time `t`.
    pub fn write(&mut self, t: u64, stereo: bool, p1: Option<u8>, p2: Option<u8>) {
        self.run_until(t);
        self.dac_writes += 1;
        let ch = if stereo { &mut self.st } else { &mut self.ob };
        if let Some(v) = p1 {
            ch.wave = v;
        }
        if let Some(v) = p2 {
            ch.vol = v;
        }
    }
}

state::state!(Channel {
    wave, vol, acc, lp, bp, dc,
});
// The output rate and the beeper's pitch belong to the host.
state::state!(Audio {
    ob, st, stereo_en, dac_writes, tick, frac, sum, n, beeper_on, beeper_ph,
    beeper_hi,
} skip {
    rate, out, beeper_hz,
});

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timing::TU_PER_SEC;

    fn tone(freq: u32, secs: f64) -> Vec<[i16; 2]> {
        let mut a = Audio::new();
        a.set_rate(48_000);
        a.ob.vol = 0xFF;
        let half = TU_PER_SEC / (2 * freq as u64);
        let end = (secs * TU_PER_SEC as f64) as u64;
        let mut t = 0;
        let mut hi = false;
        while t < end {
            t += half;
            hi = !hi;
            a.write(t, false, Some(if hi { 0xFF } else { 0x01 }), None);
        }
        a.take_samples()
    }

    fn peak(s: &[[i16; 2]]) -> i32 {
        s[s.len() / 2..]
            .iter()
            .map(|x| (x[0] as i32).abs())
            .max()
            .unwrap()
    }

    #[test]
    fn beeper_square_wave_while_on() {
        let mut a = Audio::new();
        a.set_rate(48_000);
        a.set_beeper(TU_PER_SEC / 10, true);
        a.set_beeper(TU_PER_SEC / 10 * 3, false);
        a.run_until(TU_PER_SEC / 10 * 4);
        let s: Vec<i32> = a.take_samples().iter().map(|x| x[0] as i32).collect();
        let (off1, on, off2) = (&s[..4700], &s[5000..14000], &s[14600..]);
        assert!(off1.iter().chain(off2).all(|v| v.abs() < 50));
        assert!(on.iter().any(|&v| v > 3000) && on.iter().any(|&v| v < -3000));
        let ups = (1..on.len())
            .filter(|&i| on[i - 1] < 0 && on[i] >= 0)
            .count();
        let hz = ups as f64 * 48_000.0 / on.len() as f64;
        assert!((hz - 2400.0).abs() < 30.0, "{hz} Hz");
        // 0 Hz: silent.
        let mut a = Audio::new();
        a.set_rate(48_000);
        a.beeper_hz = 0;
        a.set_beeper(0, true);
        a.run_until(TU_PER_SEC / 10);
        assert!(a.take_samples().iter().all(|x| x[0].abs() < 50));
    }

    #[test]
    fn rate_is_exact() {
        let mut a = Audio::new();
        a.set_rate(48_000);
        a.run_until(TU_PER_SEC);
        assert_eq!(a.take_samples().len(), 48_000);
    }

    #[test]
    fn passband_and_stopband() {
        // 1 kHz square passes near full scale; 12 kHz is strongly cut.
        let lo = peak(&tone(1_000, 0.3));
        let hi = peak(&tone(12_000, 0.3));
        assert!(lo > 25_000, "1 kHz peak {lo}");
        assert!(hi < lo / 100, "12 kHz peak {hi} vs {lo}");
    }

    #[test]
    fn dc_is_blocked() {
        let mut a = Audio::new();
        a.set_rate(48_000);
        a.write(0, false, Some(0xC0), Some(0xFF));
        a.run_until(TU_PER_SEC);
        let s = a.take_samples();
        assert!((s.last().unwrap()[0] as i32).abs() < 200);
    }
}

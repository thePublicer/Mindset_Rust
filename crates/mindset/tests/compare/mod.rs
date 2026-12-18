//! Compare two recordings of the same music: how far apart are the pitch,
//! the notes, the tempo, the loudness and the tone? Used by
//! `tests/sound_reference.rs` and the `sound_compare` example.
#![allow(dead_code)]

use std::f64::consts::{PI, TAU};
use std::fmt;
use std::path::Path;

/// Analysis rate: everything that identifies a note is below 5 kHz.
const RATE: f64 = 12_000.0;
/// Alignment spectra: 171 ms windows every 10 ms, up to 3 kHz.
const WIN: usize = 2048;
const HOP: usize = 120;
const BINS: usize = 512;
/// Pitch spectra: 341 ms windows.
const PITCH_WIN: usize = 4096;
/// Tone balance: bands in Hz, relative to each recording's own level.
pub const BANDS: [(f64, f64); 6] = [
    (125.0, 250.0),
    (250.0, 500.0),
    (500.0, 1000.0),
    (1000.0, 2000.0),
    (2000.0, 4000.0),
    (4000.0, 8000.0),
];

/// A mono recording.
pub struct Clip {
    pub rate: f64,
    pub s: Vec<f32>,
}

impl Clip {
    /// Load a 16-bit PCM WAV, mixed to mono.
    pub fn load(path: &Path) -> Result<Clip, String> {
        let d = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let bad = |m: &str| format!("{}: {m}", path.display());
        if d.len() < 12 || &d[..4] != b"RIFF" || &d[8..12] != b"WAVE" {
            return Err(bad("not a WAV file"));
        }
        let u16_at = |i: usize| u16::from_le_bytes([d[i], d[i + 1]]);
        let (mut pos, mut fmt) = (12, None);
        while pos + 8 <= d.len() {
            let len = u32::from_le_bytes(d[pos + 4..pos + 8].try_into().unwrap()) as usize;
            let body = pos + 8;
            let end = body.saturating_add(len).min(d.len());
            match &d[pos..pos + 4] {
                b"fmt " if end - body >= 16 => {
                    let rate = u32::from_le_bytes(d[body + 4..body + 8].try_into().unwrap());
                    if !matches!(u16_at(body), 1 | 0xFFFE) || u16_at(body + 14) != 16 {
                        return Err(bad("only 16-bit PCM is supported"));
                    }
                    fmt = Some((u16_at(body + 2) as usize, rate));
                }
                b"data" => {
                    let (ch, rate) = fmt.ok_or_else(|| bad("no fmt chunk"))?;
                    if ch == 0 || rate < 8000 {
                        return Err(bad("unsupported format"));
                    }
                    let s = d[body..end]
                        .chunks_exact(2 * ch)
                        .map(|f| {
                            (0..ch)
                                .map(|c| i16::from_le_bytes([f[2 * c], f[2 * c + 1]]) as f32)
                                .sum::<f32>()
                                / ch as f32
                        })
                        .collect();
                    return Ok(Clip {
                        rate: rate as f64,
                        s,
                    });
                }
                _ => {}
            }
            pos = end + (len & 1);
        }
        Err(bad("no data chunk"))
    }

    pub fn secs(&self) -> f64 {
        self.s.len() as f64 / self.rate
    }

    /// Band-limited interpolation: sample `n` is the input at `n * step`
    /// input samples, low-passed at `cut` cycles per input sample.
    pub fn resample(&self, step: f64, cut: f64) -> Vec<f32> {
        let half = (8.0 / cut).ceil();
        (0..(self.s.len() as f64 / step) as usize)
            .map(|n| {
                let c = n as f64 * step;
                let lo = (c - half).ceil().max(0.0) as usize;
                let hi = ((c + half) as usize).min(self.s.len() - 1);
                (lo..=hi)
                    .map(|i| {
                        let x = i as f64 - c;
                        let sinc = if x.abs() < 1e-9 {
                            2.0 * cut
                        } else {
                            (TAU * cut * x).sin() / (PI * x)
                        };
                        self.s[i] as f64 * sinc * (0.5 + 0.5 * (PI * x / half).cos())
                    })
                    .sum::<f64>() as f32
            })
            .collect()
    }

    fn analysis(&self) -> Vec<f32> {
        self.resample(self.rate / RATE, 5200.0 / self.rate)
    }
}

/// Hann-windowed magnitude spectra of size `n` (radix-2 FFT).
struct Fft {
    n: usize,
    win: Vec<f64>,
    tw: Vec<(f64, f64)>,
}

impl Fft {
    fn new(n: usize) -> Self {
        Fft {
            n,
            win: (0..n)
                .map(|i| 0.5 - 0.5 * (TAU * i as f64 / n as f64).cos())
                .collect(),
            tw: (0..n / 2)
                .map(|i| {
                    let a = -TAU * i as f64 / n as f64;
                    (a.cos(), a.sin())
                })
                .collect(),
        }
    }

    /// Magnitudes of bins 0..n/2 of `s[at..at + n]`.
    fn mags(&self, s: &[f32], at: usize) -> Vec<f64> {
        let n = self.n;
        let shift = usize::BITS - n.trailing_zeros();
        let mut v = vec![(0.0, 0.0); n];
        for (i, (&x, w)) in s[at..at + n].iter().zip(&self.win).enumerate() {
            v[i.reverse_bits() >> shift] = (x as f64 * w, 0.0);
        }
        let mut len = 2;
        while len <= n {
            for block in v.chunks_exact_mut(len) {
                let (a, b) = block.split_at_mut(len / 2);
                for (k, (a, b)) in a.iter_mut().zip(b).enumerate() {
                    let w = self.tw[k * (n / len)];
                    let t = (b.0 * w.0 - b.1 * w.1, b.0 * w.1 + b.1 * w.0);
                    *b = (a.0 - t.0, a.1 - t.1);
                    *a = (a.0 + t.0, a.1 + t.1);
                }
            }
            len *= 2;
        }
        v[..n / 2].iter().map(|c| c.0.hypot(c.1)).collect()
    }
}

/// Per-frame log spectra, zero mean and unit length, so that a dot product
/// is a correlation. Silent frames are all zero.
fn features(s: &[f32]) -> Vec<Vec<f32>> {
    let fft = Fft::new(WIN);
    (0..(s.len().saturating_sub(WIN)) / HOP)
        .map(|f| {
            let m = fft.mags(s, f * HOP);
            let max = m[..BINS].iter().cloned().fold(0.0, f64::max);
            if max < 1000.0 {
                return vec![0.0; BINS];
            }
            // 40 dB of range below the loudest partial.
            let v: Vec<f64> = m[..BINS].iter().map(|x| (x / max + 0.01).ln()).collect();
            let mean = v.iter().sum::<f64>() / BINS as f64;
            let len = v.iter().map(|x| (x - mean).powi(2)).sum::<f64>().sqrt();
            v.iter().map(|x| ((x - mean) / len) as f32).collect()
        })
        .collect()
}

/// Mean correlation of `a[at..at + n]` (every `every`th frame) with `b` at
/// frame offset `off`; `None` if it doesn't fit inside `b`.
fn corr(
    a: &[Vec<f32>],
    at: usize,
    n: usize,
    every: usize,
    b: &[Vec<f32>],
    off: i64,
) -> Option<f64> {
    let start = at as i64 + off;
    if start < 0 || start as usize + n > b.len() {
        return None;
    }
    let mut sum = 0.0;
    let mut count = 0;
    for i in (0..n).step_by(every) {
        let (x, y) = (&a[at + i], &b[start as usize + i]);
        sum += x.iter().zip(y).map(|(x, y)| x * y).sum::<f32>() as f64;
        count += 1;
    }
    Some(sum / count as f64)
}

/// Spectral peaks from 150 Hz to 1.5 kHz, loudest first: (Hz, magnitude).
fn peaks(m: &[f64]) -> Vec<(f64, f64)> {
    let hz = RATE / PITCH_WIN as f64;
    let (lo, hi) = ((150.0 / hz) as usize, (1500.0 / hz) as usize);
    let max = m[lo..hi].iter().cloned().fold(0.0, f64::max);
    let mut v: Vec<(f64, f64)> = (lo..hi)
        .filter(|&k| m[k] > max / 10.0 && m[k] > m[k - 1] && m[k] >= m[k + 1])
        .map(|k| {
            let (a, b, c) = (m[k - 1].ln(), m[k].ln(), m[k + 1].ln());
            ((k as f64 + 0.5 * (a - c) / (a - 2.0 * b + c)) * hz, m[k])
        })
        .collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1));
    v.truncate(5);
    v
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    if v.is_empty() {
        f64::NAN
    } else {
        v[v.len() / 2]
    }
}

/// How the test recording differs from the reference.
#[derive(Debug)]
pub struct Report {
    /// Where the reference starts in the test recording, in seconds.
    pub start: f64,
    /// Test tempo / reference tempo (1.01 = plays 1% fast).
    pub tempo: f64,
    /// Largest timing error of a 2 s stretch once the tempo is fitted, ms.
    pub jitter_ms: f64,
    /// Mean spectrum correlation when aligned (1 = identical).
    pub similarity: f64,
    /// Tuning error in cents (100 = a semitone), positive = test is sharp.
    pub cents: f64,
    /// Share of the reference's partials that the test also plays, and the
    /// other way round, within 35 cents (by loudness).
    pub notes: (f64, f64),
    /// Spread of the level difference along the music, dB.
    pub level_db: f64,
    /// Test level / reference level, dB (the capture's gain, informative).
    pub gain_db: f64,
    /// Tone: test minus reference per `BANDS`, dB, with the gain removed.
    pub tone_db: [f64; BANDS.len()],
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        writeln!(f, "  found at        {:.2} s", self.start)?;
        writeln!(f, "  tempo           {:.4}x", self.tempo)?;
        writeln!(f, "  timing error    {:.0} ms at most", self.jitter_ms)?;
        writeln!(f, "  similarity      {:.3}", self.similarity)?;
        writeln!(f, "  tuning          {:+.1} cents", self.cents)?;
        let (a, b) = self.notes;
        writeln!(
            f,
            "  notes           {:.0}% of the reference's, {:.0}% of the test's",
            a * 100.0,
            b * 100.0
        )?;
        writeln!(
            f,
            "  loudness        {:.1} dB spread ({:+.1} dB gain)",
            self.level_db, self.gain_db
        )?;
        write!(f, "  tone           ")?;
        for ((lo, _), db) in BANDS.iter().zip(self.tone_db) {
            write!(f, " {lo:.0}Hz:{db:+.1}")?;
        }
        writeln!(f, " dB")
    }
}

/// Find `reference` inside `test` (which may be longer) and compare them.
pub fn compare(reference: &Clip, test: &Clip) -> Result<Report, String> {
    let (ra, ta) = (reference.analysis(), test.analysis());
    let (rf, tf) = (features(&ra), features(&ta));
    // Frames per second, and the length of a stretch.
    let fps = RATE / HOP as f64;
    let seg = (2.0 * fps) as usize;
    if rf.len() < seg || tf.len() < seg {
        return Err("both recordings must be longer than 2.2 s".into());
    }

    // Whole-clip search first, so that repeated phrases can't mislead the
    // short stretches. The first 10 s are enough, and limit the smearing a
    // wrong tempo causes. The music may loop, so only look where the whole
    // reference (nearly) fits.
    let n = rf.len().min((10.0 * fps) as usize);
    let last = (tf.len() + rf.len() / 50).saturating_sub(rf.len());
    let (off, _) = (0..last as i64 + 1)
        .step_by(2)
        .filter_map(|o| Some((o, corr(&rf, 0, n, 5, &tf, o)?)))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .ok_or("the test recording is shorter than the reference")?;

    // Then each 2 s stretch near where the previous one was, every 0.5 s.
    let (mut at, mut near) = (0, off);
    let mut pts: Vec<(f64, f64, f64)> = Vec::new(); // (time, lag, corr)
    while at + seg <= rf.len() {
        let c: Vec<(i64, f64)> = (near - 60..=near + 60)
            .filter_map(|o| Some((o, corr(&rf, at, seg, 2, &tf, o)?)))
            .collect();
        if let Some(i) = (0..c.len()).max_by(|&a, &b| c[a].1.total_cmp(&c[b].1)) {
            let mut lag = c[i].0 as f64;
            if i > 0 && i + 1 < c.len() {
                let (a, b, d) = (c[i - 1].1, c[i].1, c[i + 1].1);
                if a - 2.0 * b + d < -1e-12 {
                    lag += 0.5 * (a - d) / (a - 2.0 * b + d);
                }
            }
            pts.push(((at + seg / 2) as f64 / fps, lag / fps, c[i].1));
            near = c[i].0;
        }
        at += (fps / 2.0) as usize;
    }
    if pts.is_empty() {
        return Err("no overlap".into());
    }
    // Tempo: the median slope of the lag, which ignores odd stretches.
    let mut slopes = Vec::new();
    for (i, p) in pts.iter().enumerate() {
        for q in &pts[i + 1..] {
            slopes.push((q.1 - p.1) / (q.0 - p.0));
        }
    }
    let slope = if slopes.is_empty() {
        0.0
    } else {
        median(&mut slopes)
    };
    let mut rest: Vec<f64> = pts.iter().map(|p| p.1 - slope * p.0).collect();
    let start = median(&mut rest);
    let jitter_ms = pts
        .iter()
        .map(|p| (p.1 - slope * p.0 - start).abs() * 1e3)
        .fold(0.0, f64::max);
    let similarity = pts.iter().map(|p| p.2).sum::<f64>() / pts.len() as f64;
    let map = |t: f64| t * (1.0 + slope) + start;

    // Notes and levels, window centres lined up.
    let fft = Fft::new(PITCH_WIN);
    let half = PITCH_WIN as f64 / 2.0 / RATE;
    let (mut cents, mut lev) = (Vec::new(), Vec::new());
    let (mut hit, mut all) = ([0.0; 2], [0.0; 2]);
    let mut i = 0;
    while i + PITCH_WIN <= ra.len() {
        let j = ((map(i as f64 / RATE + half) - half) * RATE).round();
        if j >= 0.0 && j as usize + PITCH_WIN <= ta.len() {
            let (a, b) = (fft.mags(&ra, i), fft.mags(&ta, j as usize));
            let rms = |m: &[f64]| m[40..1700].iter().map(|x| x * x).sum::<f64>().sqrt();
            lev.push(20.0 * ((rms(&b) + 1.0) / (rms(&a) + 1.0)).log10());
            let p = [peaks(&a), peaks(&b)];
            for side in 0..2 {
                let max = p[side].first().map_or(1.0, |x| x.1);
                for &(hz, mag) in &p[side] {
                    let d = p[1 - side]
                        .iter()
                        .map(|o| 1200.0 * (o.0 / hz).log2())
                        .min_by(|a, b| a.abs().total_cmp(&b.abs()))
                        .unwrap_or(f64::INFINITY);
                    all[side] += mag / max;
                    if d.abs() <= 35.0 {
                        hit[side] += mag / max;
                        if side == 0 {
                            cents.push(d);
                        }
                    }
                }
            }
        }
        i += RATE as usize / 10;
    }
    let gain_db = lev.iter().sum::<f64>() / lev.len() as f64;
    let level_db =
        (lev.iter().map(|l| (l - gain_db).powi(2)).sum::<f64>() / lev.len() as f64).sqrt();

    // Tone balance over the shared stretch, at the recordings' own rates.
    let a = bands(reference, 0.0, reference.secs());
    let b = bands(test, map(0.0), map(reference.secs()));
    let mut tone_db = [0.0; BANDS.len()];
    let sum = |v: &[f64]| v.iter().sum::<f64>();
    for (k, t) in tone_db.iter_mut().enumerate() {
        *t = 10.0 * ((b[k] / sum(&b)) / (a[k] / sum(&a))).log10();
    }

    Ok(Report {
        start,
        tempo: 1.0 / (1.0 + slope),
        jitter_ms,
        similarity,
        cents: median(&mut cents),
        notes: (hit[0] / all[0], hit[1] / all[1]),
        level_db,
        gain_db,
        tone_db,
    })
}

/// Power per band between two times.
fn bands(c: &Clip, from: f64, to: f64) -> [f64; BANDS.len()] {
    const N: usize = 8192;
    let fft = Fft::new(N);
    let hz = c.rate / N as f64;
    let end = ((to * c.rate) as usize).min(c.s.len());
    let mut at = (from.max(0.0) * c.rate) as usize;
    let mut p = [1e-9; BANDS.len()];
    while at + N <= end {
        let m = fft.mags(&c.s, at);
        for (p, (lo, hi)) in p.iter_mut().zip(BANDS) {
            let hi = ((hi / hz) as usize).min(N / 2);
            *p += m[(lo / hz) as usize..hi].iter().map(|x| x * x).sum::<f64>();
        }
        at += N;
    }
    p
}

/// Write a listening test: the reference on the left, the matching part of
/// the test recording on the right, same level, at the reference's tempo.
pub fn write_ab(path: &Path, reference: &Clip, test: &Clip, r: &Report) -> std::io::Result<()> {
    let rate = reference.rate;
    let gain = 10f64.powf(-r.gain_db / 20.0);
    let mut d = Vec::new();
    for (n, &l) in reference.s.iter().enumerate() {
        let x = (n as f64 / rate / r.tempo + r.start) * test.rate;
        let i = x.max(0.0) as usize;
        let at = |i: usize| test.s.get(i).copied().unwrap_or(0.0) as f64;
        let v = (at(i) + (at(i + 1) - at(i)) * x.fract()) * gain;
        d.extend((l as i16).to_le_bytes());
        d.extend((v.clamp(-32768.0, 32767.0) as i16).to_le_bytes());
    }
    let mut h = Vec::new();
    h.extend(b"RIFF");
    h.extend((36 + d.len() as u32).to_le_bytes());
    h.extend(b"WAVEfmt ");
    h.extend(16u32.to_le_bytes());
    h.extend([1, 0, 2, 0]);
    h.extend((rate as u32).to_le_bytes());
    h.extend((rate as u32 * 4).to_le_bytes());
    h.extend([4, 0, 16, 0]);
    h.extend(b"data");
    h.extend((d.len() as u32).to_le_bytes());
    h.extend(d);
    std::fs::write(path, h)
}

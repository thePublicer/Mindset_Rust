//! Video recording with sound: a QuickTime movie (.mov) that the usual
//! players and editors open, written without any outside program.
//!
//! The picture is H.264, in the simplest form that keeps every pixel's
//! brightness exact: the picture's blocks of 16x16 that changed are stored as
//! they are (`I_PCM`) and the others are skipped. Colour has half the
//! resolution, as in nearly all video. The Mindset's pictures mostly stand
//! still or repeat, so this costs little, and nothing has to be estimated or
//! tuned. The sound is 16-bit stereo PCM.
//!
//! A thread of its own does the work: the machine's thread only hands over
//! the pictures.

use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::thread::JoinHandle;

use mindset::timing::{TU_FRAME, TU_PER_SEC};
use mindset::vdp::{H_VIS, V_VIS};

const MBS_X: usize = H_VIS / 16;
const MBS_Y: usize = V_VIS / 16;
const _: () = assert!(H_VIS.is_multiple_of(16) && V_VIS.is_multiple_of(16));

/// 59.94 pictures a second: each lasts 1001/60000 s, exactly.
const TIMESCALE: u32 = 60_000;
const FRAME_TIME: u32 = 1001;
const _: () = assert!(TU_FRAME * TIMESCALE as u64 == FRAME_TIME as u64 * TU_PER_SEC);

/// A complete picture every 5 s, where players can start after a jump.
const KEY_EVERY: u64 = 300;

/// Pictures that may wait for a slow disk (1.4 MB each).
const QUEUE: usize = 60;

#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    acc: u8,
    n: u32,
}

impl Bits {
    fn put(&mut self, v: u32, bits: u32) {
        for i in (0..bits).rev() {
            self.acc = self.acc << 1 | (v >> i & 1) as u8;
            self.n += 1;
            if self.n == 8 {
                self.out.push(self.acc);
                self.n = 0;
            }
        }
    }

    /// Exp-Golomb code.
    fn ue(&mut self, v: u32) {
        let len = 32 - (v + 1).leading_zeros();
        self.put(0, len - 1);
        self.put(v + 1, len);
    }

    fn align(&mut self) {
        while self.n != 0 {
            self.put(0, 1);
        }
    }

    /// The finished unit, with its header byte and without the patterns that
    /// must not occur in one (00 00 0x gets a 03 in between).
    fn nal(mut self, header: u8) -> Vec<u8> {
        self.put(1, 1);
        self.align();
        let mut v = Vec::with_capacity(self.out.len() + 16);
        v.push(header);
        let mut zeros = 0;
        for b in self.out {
            if zeros == 2 && b <= 3 {
                v.push(3);
                zeros = 0;
            }
            zeros = if b == 0 { zeros + 1 } else { 0 };
            v.push(b);
        }
        v
    }
}

/// Sequence parameters: constrained baseline, level 5.1 (for its bit rate).
fn sps() -> Vec<u8> {
    let mut b = Bits::default();
    b.put(66, 8);
    b.put(0xC0, 8);
    b.put(51, 8);
    b.ue(0);
    b.ue(4); // frame numbers of 8 bits
    b.ue(2); // pictures are shown in the order they are stored
    b.ue(1); // reference pictures
    b.put(0, 1);
    b.ue(MBS_X as u32 - 1);
    b.ue(MBS_Y as u32 - 1);
    b.put(0b1101, 4); // progressive, 8x8 inference, no cropping, VUI follows
    b.put(1, 1);
    b.put(1, 8); // square pixels
    b.put(0, 1);
    b.put(1, 1);
    b.put(5, 3);
    b.put(0, 1); // limited range
    b.put(1, 1);
    b.put(0x01_01_01, 24); // BT.709
    b.put(0, 1);
    b.put(1, 1);
    b.put(FRAME_TIME, 32);
    b.put(2 * TIMESCALE, 32);
    b.put(1, 1);
    b.put(0b000, 3);
    b.put(1, 1); // no reordering, one picture of buffer
    b.put(1, 1);
    for v in [0, 0, 10, 10, 0, 1] {
        b.ue(v);
    }
    b.nal(0x67)
}

/// Picture parameters.
fn pps() -> Vec<u8> {
    let mut b = Bits::default();
    b.ue(0);
    b.ue(0);
    b.put(0b00, 2);
    for _ in 0..3 {
        b.ue(0);
    }
    b.put(0, 3);
    for _ in 0..3 {
        b.ue(0); // quantizers, unused
    }
    b.put(0b100, 3); // each slice says how it is smoothed (not at all)
    b.nal(0x68)
}

/// One 16x16 block in BT.709: brightness, then the two colour planes.
fn block(frame: &[u32], x0: usize, y0: usize, out: &mut Vec<u8>) {
    let rgb = |x: usize, y: usize| {
        let p = frame[y * H_VIS + x];
        [p >> 16 & 255, p >> 8 & 255, p & 255].map(|v| v as i32)
    };
    for y in y0..y0 + 16 {
        for x in x0..x0 + 16 {
            let [r, g, b] = rgb(x, y);
            out.push((16 + ((11966 * r + 40254 * g + 4064 * b + 32768) >> 16)) as u8);
        }
    }
    for k in [[-6596, -22189, 28785], [28784, -26145, -2639]] {
        for y in (y0..y0 + 16).step_by(2) {
            for x in (x0..x0 + 16).step_by(2) {
                let mut sum = 0;
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let c = rgb(x + dx, y + dy);
                    sum += k[0] * c[0] + k[1] * c[1] + k[2] * c[2];
                }
                out.push((128 + ((sum + (1 << 17)) >> 18)) as u8);
            }
        }
    }
}

/// One picture as a unit: complete without `before`, else what changed.
fn picture(frame: &[u32], before: Option<&[u32]>, since_key: u64, key_id: u32) -> Vec<u8> {
    let mut b = Bits::default();
    b.ue(0);
    b.ue(if before.is_some() { 5 } else { 7 });
    b.ue(0);
    b.put(since_key as u32 & 255, 8);
    if before.is_some() {
        b.put(0b000, 3);
    } else {
        b.ue(key_id);
        b.put(0b00, 2);
    }
    b.ue(0);
    b.ue(1); // no smoothing between blocks
    let mut skipped = 0;
    for my in 0..MBS_Y {
        for mx in 0..MBS_X {
            let (x, y) = (mx * 16, my * 16);
            if let Some(old) = before {
                let same = (y..y + 16).all(|y| {
                    let r = y * H_VIS + x..y * H_VIS + x + 16;
                    frame[r.clone()] == old[r]
                });
                if same {
                    skipped += 1;
                    continue;
                }
                b.ue(skipped);
                skipped = 0;
            }
            b.ue(if before.is_some() { 30 } else { 25 }); // I_PCM
            b.align();
            block(frame, x, y, &mut b.out);
        }
    }
    if skipped > 0 {
        b.ue(skipped);
    }
    b.nal(if before.is_some() { 0x61 } else { 0x65 })
}

/// A QuickTime atom around what `f` writes.
fn atom(out: &mut Vec<u8>, kind: &[u8; 4], f: impl FnOnce(&mut Vec<u8>)) {
    let at = out.len();
    out.extend([0; 4]);
    out.extend(kind);
    f(out);
    let n = (out.len() - at) as u32;
    out[at..at + 4].copy_from_slice(&n.to_be_bytes());
}

fn long(out: &mut Vec<u8>, v: &[u32]) {
    out.extend(v.iter().flat_map(|v| v.to_be_bytes()));
}

fn short(out: &mut Vec<u8>, v: &[u16]) {
    out.extend(v.iter().flat_map(|v| v.to_be_bytes()));
}

const MATRIX: [u32; 9] = [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000];

/// The movie file: pictures and sound in turn, and their index at the end.
struct Movie {
    f: BufWriter<File>,
    pos: u64,
    rate: u32,
    /// Place and size of each picture.
    pictures: Vec<(u64, u32)>,
    keys: Vec<u32>,
    /// Place and samples of each piece of sound.
    sound: Vec<(u64, u32)>,
    last: Vec<u32>,
}

/// Where the media data starts: after the file type and its own 16 bytes.
const DATA: u64 = 20 + 16;

impl Movie {
    fn create(path: &Path, rate: u32) -> std::io::Result<Self> {
        let mut f = BufWriter::with_capacity(1 << 20, File::create(path)?);
        let mut h = Vec::new();
        atom(&mut h, b"ftyp", |o| {
            o.extend(b"qt  \0\0\x02\0qt  ");
        });
        long(&mut h, &[1]); // the size is in the next 8 bytes
        h.extend(b"mdat");
        long(&mut h, &[0, 0]);
        f.write_all(&h)?;
        Ok(Movie {
            f,
            pos: DATA,
            rate,
            pictures: Vec::new(),
            keys: Vec::new(),
            sound: Vec::new(),
            last: Vec::new(),
        })
    }

    fn add(&mut self, frame: Vec<u32>, sound: &[[i16; 2]]) -> std::io::Result<()> {
        let n = self.pictures.len() as u64;
        let since = n % KEY_EVERY;
        let before = (since != 0).then_some(&self.last[..]);
        let nal = picture(&frame, before, since, (n / KEY_EVERY % 2) as u32);
        if since == 0 {
            self.keys.push(n as u32 + 1);
        }
        self.f.write_all(&(nal.len() as u32).to_be_bytes())?;
        self.f.write_all(&nal)?;
        let size = nal.len() as u32 + 4;
        self.pictures.push((self.pos, size));
        self.pos += size as u64;
        self.last = frame;
        if !sound.is_empty() {
            self.sound.push((self.pos, sound.len() as u32));
            for s in sound.iter().flatten() {
                self.f.write_all(&s.to_le_bytes())?;
            }
            self.pos += sound.len() as u64 * 4;
        }
        Ok(())
    }

    fn finish(mut self) -> std::io::Result<()> {
        let index = self.index();
        self.f.write_all(&index)?;
        self.f.seek(SeekFrom::Start(DATA - 8))?;
        self.f.write_all(&(self.pos - DATA + 16).to_be_bytes())?;
        self.f.flush()
    }

    fn index(&self) -> Vec<u8> {
        let samples: u32 = self.sound.iter().map(|s| s.1).sum();
        let video_time = self.pictures.len() as u32 * FRAME_TIME;
        let sound_time = (samples as u64 * TIMESCALE as u64 / self.rate.max(1) as u64) as u32;
        let mut out = Vec::new();
        atom(&mut out, b"moov", |o| {
            atom(o, b"mvhd", |o| {
                long(o, &[0, 0, 0, TIMESCALE, video_time, 0x10000]);
                short(o, &[0x100, 0, 0, 0, 0, 0]);
                long(o, &MATRIX);
                long(o, &[0, 0, 0, 0, 0, 0, 3]);
            });
            self.track(o, 1, video_time, (TIMESCALE, video_time), |o| {
                self.picture_tables(o)
            });
            if samples > 0 {
                self.track(o, 2, sound_time, (self.rate, samples), |o| {
                    self.sound_tables(o, samples)
                });
            }
        });
        out
    }

    /// A track, with its length on the movie's and on its own time scale.
    fn track(
        &self,
        o: &mut Vec<u8>,
        id: u32,
        time: u32,
        (scale, len): (u32, u32),
        tables: impl FnOnce(&mut Vec<u8>),
    ) {
        let video = id == 1;
        let (kind, name): (&[u8; 4], &[u8]) = if video {
            (b"vide", b"\x05Video")
        } else {
            (b"soun", b"\x05Sound")
        };
        atom(o, b"trak", |o| {
            atom(o, b"tkhd", |o| {
                long(o, &[7, 0, 0, id, 0, time, 0, 0]);
                short(o, &[0, 0, if video { 0 } else { 0x100 }, 0]);
                long(o, &MATRIX);
                let (w, h) = if video { (H_VIS, V_VIS) } else { (0, 0) };
                long(o, &[(w as u32) << 16, (h as u32) << 16]);
            });
            atom(o, b"mdia", |o| {
                atom(o, b"mdhd", |o| {
                    long(o, &[0, 0, 0, scale, len]);
                    short(o, &[0x7FFF, 0]); // no language
                });
                atom(o, b"hdlr", |o| {
                    long(o, &[0]);
                    o.extend(b"mhlr");
                    o.extend(kind);
                    long(o, &[0, 0, 0]);
                    o.extend(name);
                });
                atom(o, b"minf", |o| {
                    if video {
                        atom(o, b"vmhd", |o| long(o, &[1, 0, 0]));
                    } else {
                        atom(o, b"smhd", |o| long(o, &[0, 0]));
                    }
                    atom(o, b"hdlr", |o| {
                        long(o, &[0]);
                        o.extend(b"dhlrurl ");
                        long(o, &[0, 0, 0]);
                        o.extend(b"\x04Data");
                    });
                    atom(o, b"dinf", |o| {
                        atom(o, b"dref", |o| {
                            long(o, &[0, 1]);
                            atom(o, b"url ", |o| long(o, &[1])); // this file
                        })
                    });
                    atom(o, b"stbl", tables);
                });
            });
        });
    }

    fn picture_tables(&self, o: &mut Vec<u8>) {
        atom(o, b"stsd", |o| {
            long(o, &[0, 1]);
            atom(o, b"avc1", |o| {
                short(o, &[0, 0, 0, 1]);
                long(o, &[0, 0, 0, 0]);
                short(o, &[H_VIS as u16, V_VIS as u16]);
                long(o, &[72 << 16, 72 << 16, 0]);
                short(o, &[1]);
                let mut name = [0; 32];
                name[..6].copy_from_slice(b"\x05H.264");
                o.extend(name);
                short(o, &[24, 0xFFFF]);
                atom(o, b"avcC", |o| {
                    let (s, p) = (sps(), pps());
                    o.extend([1, s[1], s[2], s[3], 0xFF, 0xE1]);
                    short(o, &[s.len() as u16]);
                    o.extend(s);
                    o.push(1);
                    short(o, &[p.len() as u16]);
                    o.extend(p);
                });
                atom(o, b"colr", |o| {
                    o.extend(b"nclc");
                    short(o, &[1, 1, 1]);
                });
            });
        });
        atom(o, b"stts", |o| {
            long(o, &[0, 1, self.pictures.len() as u32, FRAME_TIME])
        });
        atom(o, b"stss", |o| {
            long(o, &[0, self.keys.len() as u32]);
            long(o, &self.keys);
        });
        atom(o, b"stsc", |o| long(o, &[0, 1, 1, 1, 1]));
        atom(o, b"stsz", |o| {
            long(o, &[0, 0, self.pictures.len() as u32]);
            o.extend(self.pictures.iter().flat_map(|p| p.1.to_be_bytes()));
        });
        places(o, &self.pictures);
    }

    fn sound_tables(&self, o: &mut Vec<u8>, samples: u32) {
        atom(o, b"stsd", |o| {
            long(o, &[0, 1]);
            atom(o, b"sowt", |o| {
                short(o, &[0, 0, 0, 1, 0, 0, 0, 0, 2, 16, 0, 0]);
                long(o, &[self.rate << 16]);
            });
        });
        atom(o, b"stts", |o| long(o, &[0, 1, samples, 1]));
        // How many samples the pieces have, where that changes.
        let mut runs: Vec<[u32; 3]> = Vec::new();
        for (i, s) in self.sound.iter().enumerate() {
            if runs.last().is_none_or(|r| r[1] != s.1) {
                runs.push([i as u32 + 1, s.1, 1]);
            }
        }
        atom(o, b"stsc", |o| {
            long(o, &[0, runs.len() as u32]);
            long(o, runs.as_flattened());
        });
        atom(o, b"stsz", |o| long(o, &[0, 4, samples]));
        places(o, &self.sound);
    }
}

fn places(o: &mut Vec<u8>, v: &[(u64, u32)]) {
    atom(o, b"co64", |o| {
        long(o, &[0, v.len() as u32]);
        o.extend(v.iter().flat_map(|p| p.0.to_be_bytes()));
    });
}

type Piece = (Vec<u32>, Vec<[i16; 2]>);

/// A recording in progress.
pub struct Video {
    pub path: PathBuf,
    to: SyncSender<Piece>,
    thread: JoinHandle<std::io::Result<()>>,
}

impl Video {
    /// Start one, for sound at `rate`.
    pub fn start(path: &Path, rate: u32) -> Result<Self, String> {
        if let Some(d) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            let _ = std::fs::create_dir_all(d);
        }
        let mut movie =
            Movie::create(path, rate).map_err(|e| format!("{}: {e}", path.display()))?;
        let (to, from) = sync_channel::<Piece>(QUEUE);
        let thread = std::thread::spawn(move || {
            // After an error (a full disk), what came before it can still be
            // played if the index fits.
            let r = from
                .iter()
                .try_for_each(|(frame, sound)| movie.add(frame, &sound));
            drop(from);
            movie.finish().and(r)
        });
        Ok(Video {
            path: path.to_path_buf(),
            to,
            thread,
        })
    }

    /// Add a picture and the sound that goes with it. `false` when the
    /// recording has stopped by itself: `finish` tells why.
    pub fn add(&self, frame: Vec<u32>, sound: &[[i16; 2]]) -> bool {
        self.to.send((frame, sound.to_vec())).is_ok()
    }

    /// It has stopped by itself: `finish` tells why.
    #[cfg_attr(not(feature = "window"), allow(dead_code))]
    pub fn failed(&self) -> bool {
        self.thread.is_finished()
    }

    /// Finish the file.
    pub fn finish(self) -> Result<PathBuf, String> {
        drop(self.to);
        let r = self.thread.join().expect("video thread");
        r.map_err(|e| format!("{}: {e}", self.path.display()))?;
        Ok(self.path)
    }
}

/// A new file name for a recording started in the window.
#[cfg_attr(not(feature = "window"), allow(dead_code))]
pub fn new_path() -> PathBuf {
    let name = chrono::Local::now().format("mindset-%Y%m%d-%H%M%S.mov");
    crate::settings::movie_dir().join(name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes() {
        let mut b = Bits::default();
        for v in [0, 1, 2, 3, 30] {
            b.ue(v);
        }
        b.align();
        // 1 010 011 00100 000011111
        assert_eq!(b.out, [0b1010_0110, 0b0100_0000, 0b1111_1000]);
        let b = Bits {
            out: vec![0, 0, 1, 0, 0, 0, 5],
            ..Bits::default()
        };
        assert_eq!(b.nal(9), [9, 0, 0, 3, 1, 0, 0, 3, 0, 5, 0x80]);
    }

    #[test]
    fn colours() {
        let of = |rgb: u32| {
            let mut v = Vec::new();
            block(&vec![rgb; H_VIS * 16], 0, 0, &mut v);
            assert_eq!(v.len(), 384);
            (v[0], v[256], v[320])
        };
        assert_eq!(of(0), (16, 128, 128));
        assert_eq!(of(0xFFFFFF), (235, 128, 128));
        assert_eq!(of(0xFF0000), (63, 102, 240));
        assert_eq!(of(0x0000FF), (32, 240, 118));
    }

    #[test]
    fn only_changes_are_stored() {
        let a = vec![0x123456; H_VIS * V_VIS];
        let mut b = a.clone();
        let key = picture(&a, None, 0, 0).len();
        assert!((MBS_X * MBS_Y * 384..MBS_X * MBS_Y * 390).contains(&key));
        assert!(picture(&b, Some(&a), 1, 0).len() < 12);
        b[20 * H_VIS + 20] = 0;
        assert!((384..404).contains(&picture(&b, Some(&a), 1, 0).len()));
    }

    /// The atoms in `b`, one level deep.
    fn atoms(b: &[u8]) -> Vec<(String, &[u8])> {
        let (mut v, mut at) = (Vec::new(), 0);
        while at < b.len() {
            let word = |i: usize| u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) as usize;
            let (mut n, mut head) = (word(at), 8);
            if n == 1 {
                (n, head) = (word(at + 12), 16);
            }
            let kind = String::from_utf8_lossy(&b[at + 4..at + 8]).into_owned();
            v.push((kind, &b[at + head..at + n]));
            at += n;
        }
        v
    }

    #[test]
    fn a_movie_has_its_parts() {
        let path = std::env::temp_dir().join(format!("mindset-video-{}.mov", std::process::id()));
        let v = Video::start(&path, 48_000).unwrap();
        for i in 0..5u32 {
            assert!(v.add(vec![i; H_VIS * V_VIS], &vec![[1, -1]; 800 + i as usize % 2]));
        }
        v.finish().unwrap();
        let f = std::fs::read(&path).unwrap();
        let top = atoms(&f);
        let names: Vec<&str> = top.iter().map(|a| a.0.as_str()).collect();
        assert_eq!(names, ["ftyp", "mdat", "moov"]);
        let moov = atoms(top[2].1);
        assert_eq!(moov.iter().filter(|a| a.0 == "trak").count(), 2);
        std::fs::remove_file(&path).unwrap();
        // A folder that isn't there and can't be made.
        assert!(Video::start(&path.join("\0/x.mov"), 48_000).is_err());
    }
}

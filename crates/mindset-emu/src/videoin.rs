//! External video input for genlock (`--genlock`).
//!
//! The Mindset's genlock slaves its sync to a camera or VCR and lets that
//! picture show through every palette colour whose key bit is clear. The
//! emulator has no video capture, so the source is either a still PNG or a
//! raw RGB24 stream of 752x480 frames (one per emulated frame, the same
//! raster as the screenshot), read from a file (looped) or stdin (`-`), e.g.
//! `ffmpeg -i clip.mp4 -vf scale=752:480 -r 60 -f rawvideo -pix_fmt rgb24 -`.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use mindset::vdp::{H_VIS, V_VIS};

const FRAME_BYTES: usize = H_VIS * V_VIS * 3;

enum Source {
    Still,
    File(File),
    Stdin(io::Stdin),
}

pub struct VideoIn {
    src: Source,
    buf: Vec<u8>,
    frame: Vec<u32>,
    /// Set once a stream has run dry: the last frame is held.
    ended: bool,
}

impl VideoIn {
    pub fn open(spec: &str) -> Result<VideoIn, String> {
        let err = |e: io::Error| format!("--genlock {spec}: {e}");
        let mut v = VideoIn {
            src: Source::Still,
            buf: vec![0; FRAME_BYTES],
            frame: vec![0; H_VIS * V_VIS],
            ended: false,
        };
        if spec == "-" {
            v.src = Source::Stdin(io::stdin());
        } else if spec.to_ascii_lowercase().ends_with(".png") {
            v.frame = load_png(Path::new(spec)).map_err(|e| format!("--genlock {spec}: {e}"))?;
        } else {
            let f = File::open(spec).map_err(err)?;
            let len = f.metadata().map_err(err)?.len();
            if len < FRAME_BYTES as u64 {
                return Err(format!(
                    "--genlock {spec}: {len} bytes, less than one {H_VIS}x{V_VIS} RGB24 frame \
                     ({FRAME_BYTES}); use a .png for a still picture"
                ));
            }
            v.src = Source::File(f);
        }
        Ok(v)
    }

    /// Advance to the next source frame (once per emulated frame) and return
    /// the picture as 0x00RRGGBB.
    pub fn next(&mut self) -> &[u32] {
        if !self.ended {
            let got = match &mut self.src {
                Source::Still => None,
                Source::File(f) => Some(read_looped(f, &mut self.buf)),
                Source::Stdin(s) => Some(read_frame(&mut s.lock(), &mut self.buf)),
            };
            match got {
                Some(Ok(true)) => {
                    for (px, c) in self.frame.iter_mut().zip(self.buf.as_chunks::<3>().0) {
                        *px = (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32;
                    }
                }
                Some(Ok(false)) => self.ended = true,
                Some(Err(e)) => {
                    eprintln!("genlock: {e}; holding the last frame");
                    self.ended = true;
                }
                None => {}
            }
        }
        &self.frame
    }

    /// Hand the next frame to the machine's genlock input.
    pub fn feed(&mut self, m: &mut mindset::Machine) {
        self.next();
        self.store(m);
    }

    /// Put the current frame on the machine's genlock input.
    pub fn store(&self, m: &mut mindset::Machine) {
        let ext = m.board.vdp.ext_video.get_or_insert_with(|| vec![0; H_VIS * V_VIS]);
        ext.copy_from_slice(&self.frame);
    }
}

/// Read one whole frame; false at the end of the stream.
fn read_frame<R: Read>(r: &mut R, buf: &mut [u8]) -> io::Result<bool> {
    match r.read_exact(buf) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
    }
}

/// A file loops: at its end (a partial last frame is dropped) rewind.
fn read_looped(f: &mut File, buf: &mut [u8]) -> io::Result<bool> {
    if read_frame(f, buf)? {
        return Ok(true);
    }
    f.seek(SeekFrom::Start(0))?;
    read_frame(f, buf)
}

/// Decode a PNG and scale it (nearest pixel) to fill the 752x480 raster.
fn load_png(path: &Path) -> Result<Vec<u32>, String> {
    let f = File::open(path).map_err(|e| e.to_string())?;
    let mut dec = png::Decoder::new(io::BufReader::new(f));
    dec.set_transformations(png::Transformations::normalize_to_color8());
    let mut rd = dec.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0; rd.output_buffer_size()];
    let info = rd.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let (w, h) = (info.width as usize, info.height as usize);
    let ch = info.color_type.samples();
    let mut out = vec![0; H_VIS * V_VIS];
    for (y, row) in out.as_chunks_mut::<H_VIS>().0.iter_mut().enumerate() {
        let sy = y * h / V_VIS;
        for (x, px) in row.iter_mut().enumerate() {
            let sx = x * w / H_VIS;
            let p = &buf[sy * info.line_size + sx * ch..];
            let (r, g, b) = if ch >= 3 {
                (p[0], p[1], p[2])
            } else {
                (p[0], p[0], p[0])
            };
            *px = (r as u32) << 16 | (g as u32) << 8 | b as u32;
        }
    }
    Ok(out)
}

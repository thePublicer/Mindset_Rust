//! Composite (NTSC) view of the picture, for `Vdp::composite`.
//!
//! The Mindset's TV and composite outputs carry colour on a 3.579545 MHz
//! subcarrier. A raster line of the emulator's doubled picture is half a
//! scan line, so each of its 910 positions is one 14.318 MHz pixel clock
//! of the real line: 4 per subcarrier cycle. A 640-wide pixel is a
//! quarter cycle and a 320-wide pixel half a cycle. Each line is encoded
//! as Y + I cos(θ) + Q sin(θ), with θ advancing 90° per position, and
//! decoded the way a plain 1980s TV does it: luma through a one-cycle box
//! filter (a notch at the subcarrier), chroma demodulated against the
//! burst and low-passed over two cycles. Fine detail near the subcarrier
//! frequency therefore turns into artifact colour, whose hue follows the
//! line's phase: with the standard NTSC phase it alternates every line and
//! moves every frame (the "flashing" the Developer's Guide mentions), with
//! fixed phase it stands still. Flat colour areas come through unchanged
//! apart from chroma blur at their edges.
//!
//! θ is counted from the left edge of the picture, not of the raster line:
//! a composite capture of a real Mindset keeps Vyper's artifact colours
//! while the game shakes the screen position (see docs/ACCURACY.md).

const LUMA_TAPS: usize = 4;
const CHROMA_TAPS: usize = 8;

/// cos/sin of θ over one cycle from the picture's left edge. θ there is
/// 248°, fitted to that capture (245-250° from two separate palettes).
const EDGE_COS: f32 = -0.374_607;
const EDGE_SIN: f32 = -0.927_184;
const COS4: [f32; 4] = [EDGE_COS, -EDGE_SIN, -EDGE_COS, EDGE_SIN];
const SIN4: [f32; 4] = [EDGE_SIN, EDGE_COS, -EDGE_SIN, -EDGE_COS];

/// Running box average of `src` over `taps` samples centred on each one
/// (edge samples repeated).
fn box_filter(src: &[f32], taps: usize, out: &mut [f32]) {
    let n = src.len() as isize;
    let half = (taps / 2) as isize;
    let at = |i: isize| src[i.clamp(0, n - 1) as usize];
    let mut sum: f32 = (-half..taps as isize - half).map(at).sum();
    for (i, o) in out.iter_mut().enumerate() {
        *o = sum / taps as f32;
        let i = i as isize;
        sum += at(i + taps as isize - half) - at(i - half);
    }
}

/// Working buffers for `ntsc_line`, kept between lines.
#[derive(Default)]
pub struct Scratch {
    sig: Vec<f32>,
    y: Vec<f32>,
    ci: Vec<f32>,
    cq: Vec<f32>,
    i: Vec<f32>,
    q: Vec<f32>,
}

/// Encode one 0x00RRGGBB line to composite and decode it in place.
/// `left` is the position of the picture's left edge and `phase` the line's
/// subcarrier phase in quarter cycles (0 on every line with fixed phase).
pub fn ntsc_line(line: &mut [u32], left: usize, phase: u8, sc: &mut Scratch) {
    let n = line.len();
    // -left modulo 4.
    let p0 = phase as usize + left * 3;
    for v in [&mut sc.sig, &mut sc.y, &mut sc.ci, &mut sc.cq, &mut sc.i, &mut sc.q] {
        v.resize(n, 0.0);
    }
    let Scratch { sig, y, ci, cq, i, q } = sc;
    for (h, (&px, s)) in line.iter().zip(sig.iter_mut()).enumerate() {
        let r = (px >> 16 & 0xFF) as f32 / 255.0;
        let g = (px >> 8 & 0xFF) as f32 / 255.0;
        let b = (px & 0xFF) as f32 / 255.0;
        let y = 0.299 * r + 0.587 * g + 0.114 * b;
        let i = 0.596 * r - 0.274 * g - 0.322 * b;
        let q = 0.211 * r - 0.523 * g + 0.312 * b;
        let k = (p0 + h) & 3;
        *s = y + i * COS4[k] + q * SIN4[k];
    }
    box_filter(sig, LUMA_TAPS, y);
    for h in 0..n {
        let c = sig[h] - y[h];
        let k = (p0 + h) & 3;
        ci[h] = 2.0 * c * COS4[k];
        cq[h] = 2.0 * c * SIN4[k];
    }
    box_filter(ci, CHROMA_TAPS, i);
    box_filter(cq, CHROMA_TAPS, q);
    let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    for h in 0..n {
        let (y, i, q) = (y[h], i[h], q[h]);
        let r = y + 0.956 * i + 0.621 * q;
        let g = y - 0.272 * i - 0.647 * q;
        let b = y - 1.106 * i + 1.703 * q;
        line[h] = to8(r) << 16 | to8(g) << 8 | to8(b);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_colour_survives() {
        for &c in &[0xFF0000u32, 0x00FF00, 0x2040C0, 0xFFFFFF, 0] {
            for phase in 0..4 {
                let mut line = vec![c; 752];
                ntsc_line(&mut line, 0, phase, &mut Scratch::default());
                let px = line[376];
                for sh in [16, 8, 0] {
                    let (a, b) = ((px >> sh & 0xFF) as i32, (c >> sh & 0xFF) as i32);
                    assert!((a - b).abs() <= 3, "{c:06x} phase {phase}: {px:06x}");
                }
            }
        }
    }

    /// 640-wide pixels in a 1100 pattern (one subcarrier cycle) decode as
    /// an artifact colour whose hue turns with the line phase.
    #[test]
    fn artifact_colour_follows_phase() {
        let pattern: Vec<u32> = (0..752)
            .map(|h| if (h / 2) % 2 == 0 { 0xFFFFFF } else { 0 })
            .collect();
        let hue = |phase| {
            let mut l = pattern.clone();
            ntsc_line(&mut l, 0, phase, &mut Scratch::default());
            l[376]
        };
        let (a, b) = (hue(0), hue(2));
        assert_ne!(a, b);
        // Half a cycle apart: complementary colours around mid-grey.
        for sh in [16, 8, 0] {
            let s = (a >> sh & 0xFF) + (b >> sh & 0xFF);
            assert!((s as i32 - 255).abs() <= 8, "{a:06x} + {b:06x}");
        }
    }
    /// Vyper's striped walls against a composite capture of a real Mindset
    /// (hues only: the capture's black level and gain are its own), with
    /// the picture at every place the screen position can put it.
    #[test]
    fn vyper_walls_match_the_real_machine() {
        let hue = |px: u32| {
            let c = |sh: u32| (px >> sh & 0xFF) as f32;
            let (r, g, b) = (c(16), c(8), c(0));
            (3f32.sqrt() * (g - b)).atan2(2.0 * r - g - b).to_degrees()
        };
        // Left and right pixel of the pair, and the capture's colour.
        for (a, b, real) in [
            (0xDB4992, 0x494924, 0x321E02), // gate walls: brown
            (0xDB4992, 0xFFDBFF, 0xFF58E6), // buildings: pink
            (0xFFDBFF, 0x494924, 0x224C03), // outer walls: green
        ] {
            for left in 0..112 {
                let mut l: Vec<u32> = (0..752)
                    .map(|h| if (h + 112 - left) & 2 == 0 { a } else { b })
                    .collect();
                ntsc_line(&mut l, left, 0, &mut Scratch::default());
                let d = (hue(l[376]) - hue(real) + 540.0).rem_euclid(360.0) - 180.0;
                assert!(d.abs() < 20.0, "{:06x} for {real:06x}: {d}°", l[376]);
            }
        }
    }
}

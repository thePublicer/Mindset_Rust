//! A 9-pin dot-matrix printer that understands Epson's FX-80 codes and draws
//! on pages of 8.5 x 11 inches, for the [printer module](crate::printer).
//!
//! The letters are the ones in the machine's own BIOS (8 x 8 dots, all 256 of
//! the PC's set). Not modelled: letters sent by a program (`ESC &` is read
//! and dropped), proportional spacing, and the printer's own italic set at
//! 128-255, where PC software of the time expects the PC's characters.
//!
//! Some programs (GEM) send CR without LF and count on a printer whose
//! switches make it feed the paper by itself; most send both. The printer
//! draws each page both ways until it knows: a line feed settles it for
//! printers that don't, a page that ends without one for those that do.

/// Units an inch: these hold every dot spacing and letter width, and the
/// smallest paper feed.
const X: u32 = 720;
const Y: u32 = 216;
/// The printable width, and its place on the paper.
const LINE: u32 = 8 * X;
const LEFT: u32 = X / 4;
const TOP: u32 = 8;
const PAGE: u32 = 11 * Y;
/// Between two wires of the print head.
const WIRE: u32 = Y / 72;

/// Dots an inch of a page's picture, both ways.
pub const DPI: usize = 240;
pub const WIDTH: usize = DPI * 17 / 2;
pub const HEIGHT: usize = DPI * 11;

pub type Font = [[u8; 8]; 256];

/// The BIOS's letters: 0-127 where the PC has them, 128-255 before that.
pub fn font(peek: impl Fn(u32) -> u8) -> Font {
    std::array::from_fn(|c| {
        let at = 0xFF66E + (c as u32 ^ 0x80) * 8;
        std::array::from_fn(|r| peek(at + r as u32))
    })
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Dot {
    x: u16,
    y: u16,
    w: u16,
}

/// A sheet of paper, as the dots on it.
#[derive(Clone, Default)]
pub struct Page {
    dots: Vec<Dot>,
}

impl Page {
    pub fn is_blank(&self) -> bool {
        self.dots.is_empty()
    }

    /// The page in grey, 0 = black: `WIDTH` x `HEIGHT`.
    pub fn draw(&self) -> Vec<u8> {
        // Every wire's dot in full detail, then the average over a pixel.
        let row = (LEFT + LINE + LEFT) as usize;
        let mut ink = vec![0u64; row.div_ceil(64) * PAGE as usize];
        let words = row.div_ceil(64);
        for d in &self.dots {
            let x0 = LEFT as usize + d.x as usize;
            let x1 = (x0 + d.w as usize).min(row);
            for y in d.y as usize..(d.y as usize + WIRE as usize).min(PAGE as usize) {
                for x in x0..x1 {
                    ink[y * words + x / 64] |= 1 << (x % 64);
                }
            }
        }
        let step = row / WIDTH;
        let at = |x: usize, y: usize| (ink[y * words + x / 64] >> (x % 64)) & 1;
        let mut px = vec![255u8; WIDTH * HEIGHT];
        for (y, line) in px.chunks_exact_mut(WIDTH).enumerate() {
            // Picture line y covers 0.9 lines of the paper: in tenths.
            let (from, to) = (y * 9, y * 9 + 9);
            let mut sums = [0u32; WIDTH];
            for r in from / 10..=(to - 1) / 10 {
                let part = to.min(r * 10 + 10) - from.max(r * 10);
                if ink[r * words..(r + 1) * words].iter().all(|w| *w == 0) {
                    continue;
                }
                for (x, s) in sums.iter_mut().enumerate() {
                    let n: u64 = (0..step).map(|i| at(x * step + i, r)).sum();
                    *s += n as u32 * part as u32;
                }
            }
            for (p, s) in line.iter_mut().zip(sums) {
                *p = 255 - (s * 255 / (9 * step as u32)) as u8;
            }
        }
        px
    }
}

/// What the next bytes are.
#[derive(Clone, PartialEq, Debug)]
enum State {
    Text,
    Esc,
    /// Collecting this many parameters of an ESC code.
    Args(u8, usize, Vec<u8>),
    /// A list that ends with a zero (tab stops).
    List(u8, Vec<u8>),
    Graphics {
        /// Dot spacing, and a second byte for the ninth wire?
        step: u32,
        nine: bool,
        left: usize,
        first: Option<u8>,
    },
    Skip(usize),
}

/// The print head, the paper in the printer, and the settings.
#[derive(Clone)]
struct Head {
    /// Feed the paper after a CR.
    feeds: bool,
    page: Page,
    done: Vec<Page>,
    x: u32,
    y: u32,
    state: State,
    /// A line feed came, or a CR.
    lf: bool,
    cr: bool,
    ff: bool,
    spacing: u32,
    set: Settings,
    tabs: Vec<u8>,
    form: u32,
    margin: (u8, u8),
    /// Density behind `ESC K`, `L`, `Y` and `Z`.
    modes: [u8; 4],
}

#[derive(Clone, Copy, Default)]
struct Settings {
    elite: bool,
    small: bool,
    wide: bool,
    wide_line: bool,
    bold: bool,
    double: bool,
    italic: bool,
    under: bool,
    /// 1 = raised, 2 = lowered.
    script: u8,
}

/// Dot spacing of `ESC *` modes.
fn density(mode: u8) -> u32 {
    X / [60, 120, 120, 240, 80, 72, 90, 144][usize::from(mode & 7)]
}

impl Head {
    fn new(feeds: bool) -> Self {
        Head {
            feeds,
            page: Page::default(),
            done: Vec::new(),
            x: 0,
            y: 0,
            state: State::Text,
            lf: false,
            cr: false,
            ff: false,
            spacing: Y / 6,
            set: Settings::default(),
            tabs: (1..32).map(|n| n * 8).collect(),
            form: PAGE,
            margin: (0, 0),
            modes: [0, 1, 2, 3],
        }
    }

    /// `ESC @` and the reset line: the paper stays where it is.
    fn init(&mut self) {
        let old = std::mem::replace(self, Head::new(self.feeds));
        self.page = old.page;
        self.done = old.done;
        self.y = old.y;
        (self.lf, self.cr, self.ff) = (old.lf, old.cr, old.ff);
    }

    /// Width of a letter.
    fn pitch(&self) -> u32 {
        let s = &self.set;
        let cpi = match (s.elite, s.small) {
            (true, _) => X / 12,
            (_, true) => 42, // 17.1 an inch
            _ => X / 10,
        };
        cpi * if s.wide || s.wide_line { 2 } else { 1 }
    }

    fn start(&self) -> u32 {
        u32::from(self.margin.0) * X / 10
    }

    fn end(&self) -> u32 {
        match self.margin.1 {
            0 => LINE,
            n => (u32::from(n) * X / 10).min(LINE),
        }
    }

    fn dot(&mut self, x: u32, y: u32, w: u32) {
        if x + w <= LINE + WIRE && y < PAGE {
            self.page.dots.push(Dot {
                x: x as u16,
                y: (TOP + y) as u16,
                w: w as u16,
            });
        }
    }

    fn feed(&mut self, n: u32) {
        self.y += n;
        while self.y >= self.form {
            self.y -= self.form;
            self.done.push(std::mem::take(&mut self.page));
        }
    }

    fn form_feed(&mut self) {
        self.done.push(std::mem::take(&mut self.page));
        (self.x, self.y) = (self.start(), 0);
        self.set.wide_line = false;
        self.ff = true;
    }

    fn line_feed(&mut self) {
        self.feed(self.spacing);
        self.x = self.start();
        self.set.wide_line = false;
    }

    fn letter(&mut self, c: u8, font: &Font) {
        let p = self.pitch();
        if self.x + p > self.end() {
            self.line_feed();
        }
        let s = self.set;
        let w = p.div_ceil(8);
        for (r, bits) in font[usize::from(c)].iter().enumerate() {
            let r = r as u32;
            let y = match s.script {
                0 => r * WIRE,
                1 => r * WIRE / 2,
                _ => 4 * WIRE + r * WIRE / 2,
            };
            let lean = if s.italic { (7 - r) * p / 32 } else { 0 };
            for col in (0..8).filter(|c| bits >> (7 - c) & 1 != 0) {
                let x = self.x + col * p / 8 + lean;
                for (dx, on) in [(0, true), (X / 240, s.bold)] {
                    for (dy, on2) in [(0, true), (1, s.double)] {
                        if on && on2 {
                            self.dot(x + dx, self.y + y + dy, w);
                        }
                    }
                }
            }
        }
        if s.under {
            self.dot(self.x, self.y + 8 * WIRE, p);
        }
        self.x += p;
    }

    fn byte(&mut self, b: u8, font: &Font) {
        match std::mem::replace(&mut self.state, State::Text) {
            State::Text => self.text(b, font),
            State::Esc => self.escape(b),
            State::Args(cmd, n, mut v) => {
                v.push(b);
                if v.len() < n {
                    self.state = State::Args(cmd, n, v);
                } else {
                    self.command(cmd, &v);
                }
            }
            State::List(cmd, mut v) => {
                if b == 0 {
                    if cmd == b'D' {
                        self.tabs = v;
                    }
                } else if v.len() < 32 {
                    v.push(b);
                    self.state = State::List(cmd, v);
                }
            }
            State::Skip(n) if n > 1 => self.state = State::Skip(n - 1),
            State::Skip(_) => {}
            State::Graphics {
                step,
                nine: true,
                left,
                first: None,
            } => {
                self.state = State::Graphics {
                    step,
                    nine: true,
                    left,
                    first: Some(b),
                }
            }
            State::Graphics {
                step,
                nine,
                left,
                first,
            } => {
                let wires = match first {
                    Some(f) => u16::from(f) << 1 | u16::from(b >> 7),
                    None => u16::from(b) << 1,
                };
                let w = step.max(X / 240);
                for r in (0..9).filter(|r| wires >> (8 - r) & 1 != 0) {
                    self.dot(self.x, self.y + r * WIRE, w);
                }
                self.x += step;
                if left > 1 {
                    self.state = State::Graphics {
                        step,
                        nine,
                        left: left - 1,
                        first: None,
                    };
                }
            }
        }
    }

    fn text(&mut self, b: u8, font: &Font) {
        match b {
            0x07 | 0x00 | 0x11 | 0x13 | 0x18 | 0x7F => {}
            0x08 => self.x = self.x.saturating_sub(self.pitch()).max(self.start()),
            0x09 => {
                let unit = self.pitch();
                let stop = self
                    .tabs
                    .iter()
                    .map(|t| self.start() + u32::from(*t) * unit);
                if let Some(x) = stop.filter(|x| *x > self.x && *x < self.end()).min() {
                    self.x = x;
                }
            }
            0x0A | 0x0B => {
                self.lf = true;
                self.line_feed();
            }
            0x0C => self.form_feed(),
            0x0D => {
                self.cr = true;
                self.x = self.start();
                if self.feeds {
                    self.line_feed();
                }
            }
            0x0E => self.set.wide_line = true,
            0x0F => self.set.small = true,
            0x12 => self.set.small = false,
            0x14 => self.set.wide_line = false,
            0x1B => self.state = State::Esc,
            _ => self.letter(b, font),
        }
    }

    fn escape(&mut self, b: u8) {
        let args = match b {
            b'!' | b'-' | b'/' | b'3' | b'A' | b'J' | b'j' | b'N' | b'Q' | b'R' | b'S' | b'U'
            | b'W' | b'l' | b'p' | b's' | b'x' | b'k' | b't' | b'a' | b'i' | b' ' | b'I' | b'm' => {
                1
            }
            b'C' => 1,
            b'?' | b'K' | b'L' | b'Y' | b'Z' | b'e' | b'f' | b'%' | b'$' | b'\\' => 2,
            b'*' | b'^' | b':' | b'&' => 3,
            b'B' | b'D' => {
                self.state = State::List(b, Vec::new());
                return;
            }
            b'b' => {
                self.state = State::Args(b, 1, Vec::new());
                return;
            }
            _ => 0,
        };
        if args > 0 {
            self.state = State::Args(b, args, Vec::new());
            return;
        }
        match b {
            b'@' => self.init(),
            b'0' => self.spacing = Y / 8,
            b'1' => self.spacing = Y * 7 / 72,
            b'2' => self.spacing = Y / 6,
            b'4' => self.set.italic = true,
            b'5' => self.set.italic = false,
            b'E' => self.set.bold = true,
            b'F' => self.set.bold = false,
            b'G' => self.set.double = true,
            b'H' => (self.set.double, self.set.script) = (false, 0),
            b'M' => self.set.elite = true,
            b'P' => self.set.elite = false,
            b'T' => self.set.script = 0,
            0x0E => self.set.wide_line = true,
            0x0F => self.set.small = true,
            _ => {}
        }
    }

    fn graphics(&mut self, mode: u8, nine: bool, lo: u8, hi: u8) {
        let left = usize::from(lo) + 256 * usize::from(hi);
        if left > 0 {
            self.state = State::Graphics {
                step: density(mode),
                nine,
                left,
                first: None,
            };
        }
    }

    fn command(&mut self, cmd: u8, v: &[u8]) {
        let n = v[0];
        // Switches take 1 or "1", 0 or "0".
        let on = n & 1 != 0;
        match cmd {
            b'!' => {
                self.set = Settings {
                    elite: n & 1 != 0,
                    small: n & 4 != 0,
                    bold: n & 8 != 0,
                    double: n & 16 != 0,
                    wide: n & 32 != 0,
                    italic: n & 64 != 0,
                    under: n & 128 != 0,
                    ..self.set
                }
            }
            b'-' => self.set.under = on,
            b'W' => self.set.wide = on,
            b'S' => self.set.script = if on { 2 } else { 1 },
            b'3' => self.spacing = u32::from(n),
            b'A' => self.spacing = u32::from(n & 0x7F) * Y / 72,
            b'J' => {
                self.lf = true;
                self.feed(u32::from(n));
            }
            b'j' => self.y = self.y.saturating_sub(u32::from(n)),
            b'C' if n == 0 => self.state = State::Args(b'c', 1, Vec::new()),
            // The page as a number of lines, or (after a zero) inches. The
            // paper itself stays 11 inches long.
            b'C' => self.form = (u32::from(n) * self.spacing).clamp(Y, PAGE),
            b'c' => self.form = (u32::from(n) * Y).clamp(Y, PAGE),
            b'l' => {
                self.margin.0 = n.min(78);
                self.x = self.x.max(self.start());
            }
            b'Q' => {
                self.margin.1 = if u32::from(n) * X / 10 > self.start() {
                    n
                } else {
                    0
                }
            }
            b'*' => self.graphics(n, false, v[1], v[2]),
            b'^' => self.graphics(n, true, v[1], v[2]),
            b'K' | b'L' | b'Y' | b'Z' => {
                let i = b"KLYZ".iter().position(|c| *c == cmd).unwrap();
                self.graphics(self.modes[i], false, v[0], v[1]);
            }
            b'?' => {
                if let Some(i) = b"KLYZ".iter().position(|c| *c == n) {
                    self.modes[i] = v[1] & 7;
                }
            }
            b'$' => {
                self.x = (self.start() + (u32::from(n) + 256 * u32::from(v[1])) * X / 60).min(LINE)
            }
            b'f' => {
                if n & 1 == 0 {
                    self.x = (self.x + u32::from(v[1]) * self.pitch()).min(self.end());
                } else {
                    self.lf = true;
                    self.feed(u32::from(v[1]) * self.spacing);
                }
            }
            b'b' => self.state = State::List(b'b', Vec::new()),
            // Letters from the program: attribute and 11 columns for each.
            b'&' if v[2] >= v[1] => {
                self.state = State::Skip(12 * (usize::from(v[2] - v[1]) + 1));
            }
            _ => {}
        }
    }
}

pub struct Epson {
    font: Font,
    /// The printer that doesn't feed the paper after a CR, and (while it may
    /// still turn out to be the right one) the one that does.
    head: Head,
    other: Option<Head>,
}

impl Epson {
    pub fn new(font: Font) -> Self {
        Epson {
            font,
            head: Head::new(false),
            other: Some(Head::new(true)),
        }
    }

    /// Another machine's letters, from here on.
    pub fn set_font(&mut self, font: Font) {
        self.font = font;
    }

    /// The reset line.
    pub fn init(&mut self) {
        self.head.init();
        if let Some(o) = &mut self.other {
            o.init();
        }
    }

    pub fn byte(&mut self, b: u8) {
        self.head.byte(b, &self.font);
        let Some(o) = &mut self.other else {
            if std::mem::take(&mut self.head.ff) {
                self.new_page();
            }
            return;
        };
        o.byte(b, &self.font);
        if self.head.lf {
            self.other = None;
        } else if !o.done.is_empty() && self.head.cr {
            self.head = self.other.take().unwrap();
        } else {
            o.done.clear(); // the same as the other's
        }
        if std::mem::take(&mut self.head.ff) {
            self.new_page();
        }
    }

    /// Nothing is known about the next page.
    fn new_page(&mut self) {
        let h = &mut self.head;
        (h.lf, h.cr, h.feeds) = (false, false, false);
        let mut o = h.clone();
        o.feeds = true;
        o.done.clear();
        self.other = Some(o);
    }

    /// The finished pages, without the blank ones.
    pub fn take_pages(&mut self) -> Vec<Page> {
        let mut v = std::mem::take(&mut self.head.done);
        v.retain(|p| !p.is_blank());
        v
    }

    /// The page in the printer, as far as it is printed.
    pub fn current(&self) -> &Page {
        match &self.other {
            Some(o) if self.head.cr => &o.page,
            _ => &self.head.page,
        }
    }

    /// Push the page out, as the printer's own button does.
    pub fn eject(&mut self) {
        if self.other.is_some() && self.head.cr {
            self.head = self.other.take().unwrap();
        }
        self.head.state = State::Text;
        self.head.form_feed();
        self.head.ff = false;
        self.new_page();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn printer() -> Epson {
        // A letter is its own code in the top row, and a full bottom row.
        let mut f = [[0; 8]; 256];
        for (c, g) in f.iter_mut().enumerate() {
            if c != 0x20 {
                (g[0], g[7]) = (c as u8, 0xFF);
            }
        }
        Epson::new(f)
    }

    fn print(p: &mut Epson, b: &[u8]) -> Vec<Page> {
        b.iter().for_each(|b| p.byte(*b));
        p.take_pages()
    }

    fn lines(p: &Page) -> Vec<u32> {
        let mut v: Vec<u32> = p.dots.iter().map(|d| u32::from(d.y) - TOP).collect();
        v.sort();
        v.dedup();
        v
    }

    fn columns(p: &Page) -> Vec<u16> {
        let mut v: Vec<u16> = p.dots.iter().map(|d| d.x).collect();
        v.sort();
        v.dedup();
        v
    }

    #[test]
    fn cr_with_and_without_lf() {
        // Both: one feed a line. CR alone: this printer feeds by itself.
        let mut p = printer();
        assert_eq!(lines(&print(&mut p, b"A\r\nB\r\n\x0c")[0]), [0, 21, 36, 57]);
        assert_eq!(lines(&print(&mut p, b"A\rB\r\x0c")[0]), [0, 21, 36, 57]);
        // Printed over the same line, then a line feed.
        assert_eq!(lines(&print(&mut p, b"A\rB\r\n\x0c")[0]), [0, 21]);
        // The next page is judged by itself, and before its end.
        print(&mut p, b"A\rB");
        assert_eq!(lines(p.current()), [0, 21, 36, 57]);
        print(&mut p, b"\n");
        assert_eq!(lines(p.current()), [0, 21]);
    }

    #[test]
    fn pages() {
        let mut p = printer();
        assert!(print(&mut p, b"\x0c\x0c").is_empty(), "blank pages");
        let v = print(&mut p, &b"A\r\n".repeat(66 + 2));
        assert_eq!(v.len(), 1);
        assert_eq!(lines(p.current()), [0, 21, 36, 57]);
        // 70 lines with CR alone: more than a page.
        print(&mut p, b"\x0c");
        assert_eq!(print(&mut p, &b"A\r".repeat(70)).len(), 1);
        p.eject();
        assert_eq!(p.take_pages().len(), 1);
        assert!(p.current().is_blank());
        // Long lines go on in the next one.
        print(&mut p, &[b'A'; 81]);
        assert_eq!(lines(p.current()), [0, 21, 36, 57]);
    }

    #[test]
    fn graphics() {
        let mut p = printer();
        // 120 dots an inch: 3 columns, wires 1 and 8. LF inside is a dot.
        print(&mut p, b"\x1bL\x03\x00\x81\x0a\x0c\r\n");
        assert_eq!(columns(p.current()), [0, 6, 12]);
        assert_eq!(lines(p.current()), [0, 12, 15, 18, 21]);
        let v = print(
            &mut p,
            b"\x0c\x1b*\x05\x02\x00\x80\x80\x1b^\x00\x01\x00\x80\x80\x0c",
        );
        assert_eq!(columns(&v[1]), [0, 10, 20]);
        assert_eq!(lines(&v[1]), [0, 24]);
    }

    #[test]
    fn styles_and_unknown_codes() {
        let mut p = printer();
        print(&mut p, b"\x1bt\x01\x1bE\x1b-\x01\x80\x1bF\x1b-0\x80\r\n");
        // Bold is printed twice; the underline is wire 9.
        assert!(p.current().dots.contains(&Dot { x: 3, y: 8, w: 9 }));
        assert!(!p.current().dots.contains(&Dot { x: 75, y: 8, w: 9 }));
        assert_eq!(lines(p.current()), [0, 21, 24]);
        let x = |p: &mut Epson, b: &[u8]| {
            p.eject();
            p.take_pages();
            print(p, b);
            p.current().dots.iter().map(|d| d.x).max().unwrap()
        };
        assert_eq!(x(&mut p, b" \x80"), 72 + 63);
        assert_eq!(x(&mut p, b"\x0f \x80"), 42 + 36);
        assert_eq!(x(&mut p, b"\x1b@\x1bM \x80"), 60 + 52);
        assert_eq!(x(&mut p, b"\x1b@\x0e \x80"), 144 + 126);
        assert_eq!(x(&mut p, b"\t\x80"), 576 + 63);
        // A downloaded letter is dropped, whatever is in it.
        let mut b = b"\x1b&\x00AA".to_vec();
        b.extend([0x0C; 12]);
        b.push(0x80);
        assert_eq!(x(&mut p, &b), 63);
    }

    #[test]
    fn picture() {
        let mut p = printer();
        print(&mut p, b"\x1b*\x00\x01\x00\xff");
        let px = p.current().draw();
        let at = |x: usize, y: usize| px[y * WIDTH + x];
        // 1/60 x 8/72 inch, a quarter inch from the paper's edge.
        assert_eq!(
            (at(59, 20), at(60, 20), at(63, 20), at(64, 20)),
            (255, 0, 0, 255)
        );
        assert_eq!(
            (at(61, 7), at(61, 10), at(61, 34), at(61, 37)),
            (255, 0, 0, 255)
        );
        assert_eq!(px.len(), WIDTH * HEIGHT);
    }
}

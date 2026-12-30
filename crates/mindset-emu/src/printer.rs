//! The printer at the module's cable: writes the pages as pictures, or the
//! bytes it gets to a file (`--printer`).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread::JoinHandle;

use mindset::epson::{self, Epson, Page};
use mindset::printer::Sent;
use mindset::timing::TU_PER_SEC;
use mindset::Machine;

/// A page that isn't full yet is written when the printer has been quiet
/// for this long, and again when more comes.
const QUIET: u64 = 2 * TU_PER_SEC;

/// Is this a file for the bytes, rather than a folder for pages?
fn is_file(p: &Path) -> bool {
    !p.is_dir()
        && p.extension().is_some_and(|e| {
            ["prn", "bin", "txt"]
                .iter()
                .any(|x| e.eq_ignore_ascii_case(x))
        })
}

fn save(path: &Path, page: &Page) -> Result<(), String> {
    let f = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let (w, h) = (epson::WIDTH as u32, epson::HEIGHT as u32);
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), w, h);
    enc.set_color(png::ColorType::Grayscale);
    enc.set_depth(png::BitDepth::Eight);
    let per_metre = (epson::DPI as f64 / 0.0254).round() as u32;
    enc.set_pixel_dims(Some(png::PixelDimensions {
        xppu: per_metre,
        yppu: per_metre,
        unit: png::Unit::Meter,
    }));
    let mut w = enc.write_header().map_err(|e| e.to_string())?;
    w.write_image_data(&page.draw())
        .map_err(|e| e.to_string())?;
    w.finish().map_err(|e| e.to_string())
}

/// Draws and packs the pages without holding up the machine.
struct Writer {
    pages: mpsc::Sender<(PathBuf, Page)>,
    said: mpsc::Receiver<String>,
    thread: JoinHandle<()>,
}

impl Writer {
    fn start() -> Self {
        let (pages, jobs) = mpsc::channel::<(PathBuf, Page)>();
        let (tell, said) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            for (path, page) in jobs {
                let s = match save(&path, &page) {
                    Ok(()) => format!("Printed {}", path.display()),
                    Err(e) => format!("Printing to {}: {e}", path.display()),
                };
                eprintln!("{s}");
                let _ = tell.send(s);
            }
        });
        Writer {
            pages,
            said,
            thread,
        }
    }
}

enum Target {
    Pages {
        dir: PathBuf,
        printer: Box<Epson>,
        writer: Writer,
        /// The file of the page in the printer, once it has one.
        file: Option<PathBuf>,
        number: u32,
    },
    Bytes(PathBuf, std::fs::File),
}

pub struct Printer {
    path: PathBuf,
    target: Target,
    /// When the last byte came, while it isn't in a picture yet.
    waiting: Option<u64>,
}

impl Printer {
    pub fn new(path: &Path, m: &Machine) -> Result<Self, String> {
        let bad = |e: std::io::Error| format!("--printer {}: {e}", path.display());
        let target = if is_file(path) {
            Target::Bytes(path.into(), std::fs::File::create(path).map_err(bad)?)
        } else {
            std::fs::create_dir_all(path).map_err(bad)?;
            Target::Pages {
                dir: path.into(),
                printer: Box::new(Epson::new(epson::font(|a| m.board.peek(a)))),
                writer: Writer::start(),
                file: None,
                number: 0,
            }
        };
        Ok(Printer {
            path: path.into(),
            target,
            waiting: None,
        })
    }

    /// The printer the options ask for, if any.
    pub fn plug(path: &Option<PathBuf>, m: &Machine) -> Result<Option<Self>, String> {
        path.as_deref().map(|p| Printer::new(p, m)).transpose()
    }

    /// After a restart of the machine: the printer the options now ask for.
    /// The same one keeps its paper.
    pub fn change(
        old: &mut Option<Self>,
        path: &Option<PathBuf>,
        m: &mut Machine,
    ) -> Result<(), String> {
        if let Some(p) = old.as_mut().filter(|p| Some(&p.path) == path.as_ref()) {
            if let Target::Pages { printer, .. } = &mut p.target {
                printer.set_font(epson::font(|a| m.board.peek(a)));
            }
            return Ok(());
        }
        if let Some(p) = old.take() {
            p.finish(m);
        }
        *old = Printer::plug(path, m).inspect_err(|_| m.board.printer.enabled = false)?;
        Ok(())
    }

    /// Take what the machine sent; what there is to tell about it.
    pub fn pump(&mut self, m: &mut Machine) -> Option<String> {
        let now = m.now();
        let sent = std::mem::take(&mut m.board.printer.out);
        if !sent.is_empty() {
            self.waiting = Some(now);
        }
        match &mut self.target {
            Target::Bytes(path, f) => {
                let bytes = sent.iter().filter_map(|s| match s {
                    Sent::Byte(b) => Some(*b),
                    Sent::Init => None,
                });
                if let Err(e) = f.write_all(&bytes.collect::<Vec<u8>>()) {
                    return Some(format!("Printing to {}: {e}", path.display()));
                }
                None
            }
            Target::Pages {
                printer, writer, ..
            } => {
                for s in sent {
                    match s {
                        Sent::Byte(b) => printer.byte(b),
                        Sent::Init => printer.init(),
                    }
                }
                let said = writer.said.try_iter().last();
                self.finished();
                if self.waiting.is_some_and(|t| now.saturating_sub(t) >= QUIET) {
                    self.current();
                }
                said
            }
        }
    }

    /// Write the pages that are out of the printer.
    fn finished(&mut self) {
        let Target::Pages { printer, .. } = &mut self.target else {
            return;
        };
        for p in printer.take_pages() {
            self.write(p);
            if let Target::Pages { file, .. } = &mut self.target {
                *file = None;
            }
        }
    }

    /// Write the page that is still in the printer.
    fn current(&mut self) {
        self.waiting = None;
        if let Target::Pages { printer, .. } = &self.target {
            if !printer.current().is_blank() {
                let p = printer.current().clone();
                self.write(p);
            }
        }
    }

    fn write(&mut self, page: Page) {
        if let Target::Pages {
            dir,
            writer,
            file,
            number,
            ..
        } = &mut self.target
        {
            let path = file.get_or_insert_with(|| loop {
                *number += 1;
                let p = dir.join(format!("page-{number:03}.png"));
                if !p.exists() {
                    break p;
                }
            });
            let _ = writer.pages.send((path.clone(), page));
        }
    }

    /// The printer's form feed button.
    pub fn eject(&mut self) {
        if let Target::Pages { printer, .. } = &mut self.target {
            printer.eject();
        }
        self.finished();
        self.waiting = None;
    }

    /// Write what is left, and wait for it.
    pub fn finish(mut self, m: &mut Machine) {
        self.pump(m);
        if self.waiting.is_some() {
            self.current();
        }
        if let Target::Pages { writer, .. } = self.target {
            drop(writer.pages);
            let _ = writer.thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_get_new_names() {
        let dir = std::env::temp_dir().join(format!("mindset-print-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("page-001.png"), "mine").unwrap();
        let mut p = Printer {
            path: dir.clone(),
            target: Target::Pages {
                dir: dir.clone(),
                printer: Box::new(Epson::new([[0xFF; 8]; 256])),
                writer: Writer::start(),
                file: None,
                number: 0,
            },
            waiting: None,
        };
        let print = |p: &mut Printer, b: &[u8]| {
            if let Target::Pages { printer, .. } = &mut p.target {
                b.iter().for_each(|b| printer.byte(*b));
            }
            p.finished();
        };
        // The page is written while it is in the printer, then again.
        print(&mut p, b"A\r\n");
        p.current();
        print(&mut p, b"B\r\n\x0cC");
        p.eject();
        let Target::Pages { writer, .. } = p.target else {
            unreachable!()
        };
        drop(writer.pages);
        writer.thread.join().unwrap();
        assert_eq!(writer.said.iter().count(), 3);
        let mut names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["page-001.png", "page-002.png", "page-003.png"]);
        assert_eq!(std::fs::read(dir.join("page-001.png")).unwrap(), b"mine");
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(is_file(Path::new("/x/out.PRN")) && !is_file(Path::new("/x/pages")));
    }
}

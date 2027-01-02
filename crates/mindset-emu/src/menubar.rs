//! The system's own menu bar (macOS, Windows), next to the settings menu
//! drawn over the picture: both edit the same [`Menu`] options. What the bar
//! shows is described by [`layout`]; the native menus are rebuilt whenever
//! that description changes. minifb's own menus have no check marks, so this
//! goes to AppKit and user32 directly. Elsewhere there is no bar.

use crate::menu::{Item, Menu, Pick};
use crate::{card, serial};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Cmd {
    /// Choose a file with the system's dialog, or empty the slot.
    Pick(Pick),
    Clear(Pick),
    /// Step a two-way setting.
    Toggle(Item),
    Scale(usize),
    Volume(u32),
    Beeper(u32),
    Ram(Option<u32>),
    HdType(Option<u8>),
    CfSlot(u8),
    /// Make a blank CompactFlash card of this many MB.
    NewCard(u32),
    Cable(Cable),
    Baud(u32),
    Pause,
    Reset,
    Restart,
    Screenshot,
    EjectPage,
    Save,
    /// Open the debug window on this page.
    Debug(crate::debug::Page),
    /// Save the machine's memory and state to files.
    Dump,
    SaveState(usize),
    LoadState(usize),
    UndoLoad,
    Record,
    /// Open the settings menu in the window.
    Settings,
    Keys,
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Quit,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Cable {
    NotFitted,
    Nothing,
    Loopback,
    Tcp,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Node {
    Line,
    Sub(String, Vec<Node>),
    Item {
        label: String,
        cmd: Cmd,
        checked: bool,
        enabled: bool,
        /// Command-key shortcut on macOS (upper case: with Shift). Windows
        /// gets none: the Mindset's software uses Ctrl and Alt itself.
        key: Option<char>,
    },
}

pub const KEYS: &str = "\
Click in the window: give the mouse to the Mindset
Ctrl+Shift+G: take it back
Ctrl+Shift+M or right-click: settings in the window
Ctrl+Shift+R: reset the machine
Ctrl+Shift+D: debug window
Ctrl+Shift+S: save the state in slot 1 (Ctrl+Shift+L: load it)
Ctrl+Shift+V: start or stop a video

F11: the Mindset's System Configuration key (Alt+F11: its menu)
F12: the Mindset's Reset key (Alt+F12: soft reset)";

fn item(label: impl Into<String>, cmd: Cmd) -> Node {
    Node::Item {
        label: label.into(),
        cmd,
        checked: false,
        enabled: true,
        key: None,
    }
}

impl Node {
    fn check(mut self, on: bool) -> Self {
        if let Node::Item { checked, .. } = &mut self {
            *checked = on;
        }
        self
    }
    fn enable(mut self, on: bool) -> Self {
        if let Node::Item { enabled, .. } = &mut self {
            *enabled = on;
        }
        self
    }
    fn key(mut self, c: char) -> Self {
        if let Node::Item { key, .. } = &mut self {
            *key = Some(c);
        }
        self
    }
}

/// The bar's menus for the options as edited.
pub fn layout(menu: &Menu, paused: bool) -> Vec<(&'static str, Vec<Node>)> {
    let a = &menu.args;
    let runs = !menu.waiting();
    let named = |what: &str, pick| match menu.current(pick) {
        Some(n) => format!("{what}: {n}…"),
        None => format!("{what}…"),
    };
    let choose = |what: &str, pick| item(named(what, pick), Cmd::Pick(pick));
    let clear =
        |what: &str, pick| item(what, Cmd::Clear(pick)).enable(menu.current(pick).is_some());

    let mut file = vec![
        choose("Floppy A", Pick::Floppy(0)).key('o'),
        choose("Floppy B", Pick::Floppy(1)).key('O'),
        clear("Eject Floppy A", Pick::Floppy(0)).key('e'),
        clear("Eject Floppy B", Pick::Floppy(1)).key('E'),
        item(
            "Save Changes to Floppy Images",
            Cmd::Toggle(Item::KeepFloppies),
        )
        .check(a.save_disks),
        Node::Line,
        item("Take a Screenshot", Cmd::Screenshot)
            .key('S')
            .enable(runs),
        item(
            if menu.recording {
                "Stop the Video"
            } else {
                "Record a Video"
            },
            Cmd::Record,
        )
        .check(menu.recording)
        .enable(runs),
        item("Eject the Printed Page", Cmd::EjectPage).enable(runs && menu.prints()),
        Node::Line,
        item("Save Settings", Cmd::Save).key('s'),
    ];
    if !cfg!(target_os = "macos") {
        // macOS has Quit in the application's own menu.
        file.extend([Node::Line, item("Exit", Cmd::Quit)]);
    }

    let ram = [
        (None, "Standard"),
        (Some(256), "256 KB"),
        (Some(384), "384 KB"),
        (Some(512), "512 KB"),
    ];
    let types = [
        (None, "From Image Size"),
        (Some(0), "Type 0"),
        (Some(1), "Type 1"),
        (Some(2), "Type 2"),
        (Some(3), "Type 3"),
    ];
    let hd = vec![
        choose("Image", Pick::Hd),
        clear("Remove", Pick::Hd),
        item("Write-Protected", Cmd::Toggle(Item::HdReadonly)).check(a.hd_readonly),
        Node::Sub(
            "Drive Type".into(),
            types
                .iter()
                .map(|(t, l)| item(*l, Cmd::HdType(*t)).check(a.hd_type == *t))
                .collect(),
        ),
        Node::Line,
        item("RAM Disk", Cmd::Toggle(Item::HdRam)).check(a.hd_ram),
    ];
    let taken = a.taken_slots();
    let cf = vec![
        choose("Image", Pick::Cf),
        clear("Remove", Pick::Cf),
        Node::Sub(
            "New Blank Card".into(),
            card::SIZES
                .iter()
                .map(|mb| item(format!("{mb} MB…"), Cmd::NewCard(*mb)))
                .collect(),
        ),
        Node::Sub(
            "Rear Slot".into(),
            (0..6)
                .map(|s| {
                    item(format!("Slot {s}"), Cmd::CfSlot(s))
                        .check(a.cf_slot == s)
                        .enable(!taken[s as usize])
                })
                .collect(),
        ),
    ];
    let cart = |i: usize| {
        Node::Sub(
            format!("Cartridge {}", i + 1),
            vec![
                choose("ROM", Pick::Cart(i)),
                choose("Even EPROM (LO)", Pick::CartLo(i)),
                choose("Odd EPROM (HI)", Pick::CartHi(i)),
                item("Remove", Cmd::Clear(Pick::Cart(i))).enable(
                    [Pick::Cart(i), Pick::CartLo(i), Pick::CartHi(i)]
                        .iter()
                        .any(|p| menu.current(*p).is_some()),
                ),
                Node::Line,
                item("Battery-Backed RAM", Cmd::Toggle(Item::CartNvram(i))).check(a.cart[i].nvram),
            ],
        )
    };
    let tcp = serial::port(a).is_some();
    let link = a.rs232.as_deref();
    let mut rs232 = vec![
        item("Not Fitted", Cmd::Cable(Cable::NotFitted)).check(link.is_none()),
        item("Nothing Connected", Cmd::Cable(Cable::Nothing)).check(link == Some("none")),
        item("Loopback Plug", Cmd::Cable(Cable::Loopback)).check(link == Some("loopback")),
        item(
            format!("TCP Port {}", menu.tcp_port()),
            Cmd::Cable(Cable::Tcp),
        )
        .check(tcp),
        Node::Line,
    ];
    rs232.extend([1200, 2400, 4800, 9375, 9600, 19200].map(|b| {
        item(format!("{b} Baud"), Cmd::Baud(b))
            .check(a.rs232_baud == b)
            .enable(tcp)
    }));
    let machine = vec![
        item("Pause", Cmd::Pause)
            .key('p')
            .check(paused)
            .enable(runs),
        item("Reset", Cmd::Reset).enable(runs),
        item("Restart to Apply Changes", Cmd::Restart).enable(menu.pending()),
        Node::Line,
        choose("System ROM", Pick::Bios),
        Node::Sub(
            "Memory".into(),
            ram.iter()
                .map(|(k, l)| item(*l, Cmd::Ram(*k)).check(a.ram_kb == *k))
                .collect(),
        ),
        item("Stereo Sound Module", Cmd::Toggle(Item::Stereo)).check(a.stereo),
        Node::Sub("Hard Disk".into(), hd),
        Node::Sub("CompactFlash Card".into(), cf),
        Node::Sub("RS-232 Module".into(), rs232),
        item("Printer", Cmd::Toggle(Item::Printer)).check(a.printer.is_some()),
        cart(0),
        cart(1),
    ];

    let slots = |load: bool| {
        let slot = |(i, held): (usize, &Option<String>)| {
            let label = format!("{}: {}", i + 1, held.as_deref().unwrap_or("empty"));
            if load {
                item(label, Cmd::LoadState(i)).enable(runs && held.is_some())
            } else {
                item(label, Cmd::SaveState(i)).enable(runs)
            }
        };
        menu.slots.iter().enumerate().map(slot).collect()
    };
    let state = vec![
        Node::Sub("Save State".into(), slots(false)),
        Node::Sub("Load State".into(), slots(true)),
        item("Undo Load State", Cmd::UndoLoad).enable(runs && menu.can_undo),
    ];

    let view = vec![
        item("Actual Size", Cmd::Scale(1))
            .key('1')
            .check(a.scale <= 1),
        item("Double Size", Cmd::Scale(2))
            .key('2')
            .check(a.scale == 2),
        item("Four Times", Cmd::Scale(4))
            .key('4')
            .check(a.scale > 2),
        Node::Line,
        item("RGB Monitor", Cmd::Toggle(Item::Composite))
            .check(!a.composite)
            .enable(a.composite),
        item("Composite (TV)", Cmd::Toggle(Item::Composite))
            .check(a.composite)
            .enable(!a.composite),
        Node::Line,
        choose("Genlock Picture or Video", Pick::Genlock),
        clear("Remove Genlock Source", Pick::Genlock),
    ];

    let volume = [
        (100, "100%"),
        (75, "75%"),
        (50, "50%"),
        (25, "25%"),
        (0, "Off"),
    ];
    let beeper = [0, 1200, 1600, 2000, 2400, 2800, 3200, 4000];
    let sound = vec![
        Node::Sub(
            "Volume".into(),
            volume
                .iter()
                .map(|(v, l)| item(*l, Cmd::Volume(*v)).check(a.volume == *v))
                .collect(),
        ),
        Node::Sub(
            "Beeper Pitch".into(),
            beeper
                .iter()
                .map(|&hz| {
                    let l = match hz {
                        0 => "Silent".into(),
                        hz => format!("{hz} Hz"),
                    };
                    item(l, Cmd::Beeper(hz)).check(a.beeper_hz == hz)
                })
                .collect(),
        ),
    ];

    let input = vec![
        item(
            "Joystick in Port A, Mouse in B",
            Cmd::Toggle(Item::MousePort),
        )
        .check(!a.mouse_on_a)
        .enable(a.mouse_on_a),
        item(
            "Mouse in Port A, Joystick in B",
            Cmd::Toggle(Item::MousePort),
        )
        .check(a.mouse_on_a)
        .enable(!a.mouse_on_a),
        Node::Line,
        item("Keyboard Ghost Keys", Cmd::Toggle(Item::Ghosting)).check(!a.no_ghosting),
    ];

    let debug = vec![
        item("Memory", Cmd::Debug(crate::debug::Page::Memory))
            .key('d')
            .enable(runs),
        item("Graphics", Cmd::Debug(crate::debug::Page::Graphics))
            .key('g')
            .enable(runs),
        Node::Line,
        item("Save Memory and State to Files", Cmd::Dump).enable(runs),
    ];

    vec![
        ("File", file),
        ("Machine", machine),
        ("State", state),
        ("View", view),
        ("Sound", sound),
        ("Input", input),
        ("Debug", debug),
        (
            "Help",
            vec![
                item("Keys in the Window", Cmd::Keys),
                item("Settings in the Window", Cmd::Settings).key(','),
            ],
        ),
    ]
}

/// The bar as last built, and the command behind each native item: item
/// number n (from 1) is `cmds[n - 1]`.
pub struct Bar {
    shown: Vec<(&'static str, Vec<Node>)>,
    cmds: Vec<Cmd>,
    native: imp::Native,
}

impl Bar {
    pub fn new() -> Self {
        Bar {
            shown: Vec::new(),
            cmds: Vec::new(),
            native: imp::Native::new(),
        }
    }

    /// Bring the bar up to date. Call it after the window's first update:
    /// on Windows, minifb does not notice size changes before that.
    pub fn sync(&mut self, win: &mut minifb::Window, menu: &Menu, paused: bool) {
        if !SUPPORTED {
            return;
        }
        let new = layout(menu, paused);
        if new != self.shown || !self.native.attached(win) {
            self.cmds.clear();
            self.native.build(win, &new, &mut self.cmds);
            self.shown = new;
        }
    }

    /// The command chosen since the last call.
    pub fn poll(&mut self, win: &mut minifb::Window) -> Option<Cmd> {
        let n = self.native.chosen(win)?;
        self.cmds.get(n.checked_sub(1)?).copied()
    }

    /// Whether a menu was closed since the last call: the click that did it
    /// must not count as one in the window.
    pub fn closed(&mut self) -> bool {
        self.native.closed()
    }
}

/// Whether this system has a menu bar and dialogs here.
pub const SUPPORTED: bool = cfg!(any(target_os = "macos", windows));

pub use imp::{alert, ask, open_file, save_file};

#[cfg(target_os = "macos")]
mod imp {
    use super::{Cmd, Node};
    use objc2::rc::{autoreleasepool, Retained};
    use objc2::runtime::{AnyClass, AnyObject, Bool, NSObject};
    use objc2::{define_class, msg_send, sel, ClassType};
    use std::ffi::{CStr, CString, OsStr};
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

    static CHOSEN: AtomicIsize = AtomicIsize::new(0);
    static CLOSED: AtomicBool = AtomicBool::new(false);

    define_class!(
        // SAFETY: NSObject has no subclassing requirements, and the class
        // has no Drop or instance variables.
        #[unsafe(super(NSObject))]
        #[name = "MindsetMenuTarget"]
        struct Target;

        impl Target {
            #[unsafe(method(choose:))]
            fn choose(&self, sender: *mut AnyObject) {
                // SAFETY: only NSMenuItems send this.
                let tag: isize = unsafe { msg_send![sender, tag] };
                CHOSEN.store(tag, Ordering::Release);
            }

            #[unsafe(method(menuDidClose:))]
            fn menu_did_close(&self, _menu: *mut AnyObject) {
                CLOSED.store(true, Ordering::Release);
            }
        }
    );

    type Obj = Option<Retained<AnyObject>>;

    fn class(name: &CStr) -> &'static AnyClass {
        AnyClass::get(name).expect("AppKit class")
    }

    fn string(s: &OsStr) -> Obj {
        // A name cannot hold a NUL; anything else that does is cut there.
        let bytes = s.as_bytes().split(|b| *b == 0).next().unwrap_or(b"");
        let c = CString::new(bytes).ok()?;
        // SAFETY: a NUL-terminated string; nil if it is not UTF-8.
        unsafe { msg_send![class(c"NSString"), stringWithUTF8String: c.as_ptr()] }
    }

    fn text(s: &str) -> Obj {
        string(OsStr::new(s))
    }

    fn app() -> Obj {
        // SAFETY: called on the main thread (the window loop's).
        unsafe { msg_send![class(c"NSApplication"), sharedApplication] }
    }

    pub struct Native {
        target: Option<Retained<Target>>,
        /// Our items in the application's main menu.
        tops: Vec<Retained<AnyObject>>,
    }

    impl Native {
        pub fn new() -> Self {
            Native {
                // SAFETY: plain NSObject creation.
                target: unsafe { msg_send![Target::class(), new] },
                tops: Vec::new(),
            }
        }

        /// The bar belongs to the application, not to a window.
        pub fn attached(&self, _win: &mut minifb::Window) -> bool {
            !self.tops.is_empty()
        }

        pub fn build(
            &mut self,
            _win: &mut minifb::Window,
            menus: &[(&'static str, Vec<Node>)],
            cmds: &mut Vec<Cmd>,
        ) {
            autoreleasepool(|_| {
                // SAFETY: documented AppKit calls on the main thread. Items do
                // not retain their target and menus not their delegate, but
                // `self.target` lives as long as the window loop.
                unsafe {
                    let Some(app) = app() else { return };
                    let bar: Obj = msg_send![&*app, mainMenu];
                    let Some(bar) = bar else { return };
                    for t in self.tops.drain(..) {
                        let _: () = msg_send![&*bar, removeItem: &*t];
                    }
                    for (title, nodes) in menus {
                        let Some(menu) = self.menu(title, nodes, cmds) else {
                            continue;
                        };
                        let _: () = msg_send![&*menu, setDelegate: self.target.as_deref()];
                        let top: Obj = msg_send![class(c"NSMenuItem"), new];
                        let Some(top) = top else { continue };
                        let _: () = msg_send![&*top, setSubmenu: &*menu];
                        let _: () = msg_send![&*bar, addItem: &*top];
                        self.tops.push(top);
                    }
                }
            });
        }

        unsafe fn menu(&self, title: &str, nodes: &[Node], cmds: &mut Vec<Cmd>) -> Obj {
            let menu: Obj = msg_send![class(c"NSMenu"), new];
            let menu = menu?;
            let _: () = msg_send![&*menu, setTitle: text(title).as_deref()];
            let _: () = msg_send![&*menu, setAutoenablesItems: Bool::NO];
            for n in nodes {
                let it: Obj = match n {
                    Node::Line => msg_send![class(c"NSMenuItem"), separatorItem],
                    _ => msg_send![class(c"NSMenuItem"), new],
                };
                let it = it?;
                match n {
                    Node::Line => {}
                    Node::Sub(label, nodes) => {
                        let sub = self.menu(label, nodes, cmds)?;
                        let _: () = msg_send![&*it, setTitle: text(label).as_deref()];
                        let _: () = msg_send![&*it, setSubmenu: &*sub];
                    }
                    Node::Item {
                        label,
                        cmd,
                        checked,
                        enabled,
                        key,
                    } => {
                        cmds.push(*cmd);
                        let _: () = msg_send![&*it, setTitle: text(label).as_deref()];
                        let _: () = msg_send![&*it, setTag: cmds.len() as isize];
                        let _: () = msg_send![&*it, setTarget: self.target.as_deref()];
                        let _: () = msg_send![&*it, setAction: sel!(choose:)];
                        let _: () = msg_send![&*it, setState: isize::from(*checked)];
                        let _: () = msg_send![&*it, setEnabled: Bool::new(*enabled)];
                        if let Some(k) = key {
                            let k = text(&k.to_string());
                            let _: () = msg_send![&*it, setKeyEquivalent: k.as_deref()];
                        }
                    }
                }
                let _: () = msg_send![&*menu, addItem: &*it];
            }
            Some(menu)
        }

        pub fn chosen(&mut self, _win: &mut minifb::Window) -> Option<usize> {
            usize::try_from(CHOSEN.swap(0, Ordering::AcqRel))
                .ok()
                .filter(|n| *n != 0)
        }

        pub fn closed(&mut self) -> bool {
            CLOSED.swap(false, Ordering::AcqRel)
        }
    }

    /// Give the window the keyboard back: AppKit leaves the application
    /// without a key window after a dialog.
    fn refocus(win: &mut minifb::Window) {
        let w: *mut AnyObject = win.get_window_handle().cast();
        if !w.is_null() {
            // SAFETY: minifb's handle is its live NSWindow.
            let _: () = unsafe { msg_send![w, makeKeyAndOrderFront: None::<&AnyObject>] };
        }
    }

    /// The system's file dialog, starting in `dir`.
    pub fn open_file(
        win: &mut minifb::Window,
        what: &str,
        dir: &Path,
        ext: &[&str],
    ) -> Option<PathBuf> {
        autoreleasepool(|_| {
            // Any file can be chosen (dumps have all sorts of names): the
            // usual types are only mentioned.
            let what = format!("{what} (.{})", ext.join(", ."));
            // SAFETY: documented AppKit calls on the main thread; the path's
            // bytes are copied before the string can go away.
            unsafe {
                let panel: Obj = msg_send![class(c"NSOpenPanel"), openPanel];
                let panel = panel?;
                let _: () = msg_send![&*panel, setMessage: text(&what).as_deref()];
                if let Some(d) = string(dir.as_os_str()) {
                    let url: Obj = msg_send![class(c"NSURL"), fileURLWithPath: &*d];
                    let _: () = msg_send![&*panel, setDirectoryURL: url.as_deref()];
                }
                let r: isize = msg_send![&*panel, runModal];
                refocus(win);
                if r != 1 {
                    return None;
                }
                chosen_path(&panel)
            }
        })
    }

    /// The system's dialog to name a new `.img` file, starting with `path`.
    pub fn save_file(win: &mut minifb::Window, what: &str, path: &Path) -> Option<PathBuf> {
        autoreleasepool(|_| {
            // SAFETY: as in `open_file`; an NSOpenPanel is an NSSavePanel.
            unsafe {
                let panel: Obj = msg_send![class(c"NSSavePanel"), savePanel];
                let panel = panel?;
                let _: () = msg_send![&*panel, setMessage: text(what).as_deref()];
                if let Some(d) = path.parent().and_then(|d| string(d.as_os_str())) {
                    let url: Obj = msg_send![class(c"NSURL"), fileURLWithPath: &*d];
                    let _: () = msg_send![&*panel, setDirectoryURL: url.as_deref()];
                }
                if let Some(n) = path.file_name().and_then(string) {
                    let _: () = msg_send![&*panel, setNameFieldStringValue: &*n];
                }
                let r: isize = msg_send![&*panel, runModal];
                refocus(win);
                if r != 1 {
                    return None;
                }
                chosen_path(&panel)
            }
        })
    }

    /// The file chosen in an open or save panel.
    ///
    /// # Safety
    /// `panel` must be an NSSavePanel, on the main thread.
    unsafe fn chosen_path(panel: &AnyObject) -> Option<PathBuf> {
        let url: Obj = msg_send![panel, URL];
        let path: Obj = msg_send![&*url?, path];
        let path = path?;
        let c: *const std::ffi::c_char = msg_send![&*path, fileSystemRepresentation];
        if c.is_null() {
            return None;
        }
        let bytes = CStr::from_ptr(c).to_bytes().to_vec();
        Some(PathBuf::from(std::ffi::OsString::from_vec(bytes)))
    }

    fn message(win: &mut minifb::Window, title: &str, body: &str, buttons: &[&str]) -> isize {
        autoreleasepool(|_| {
            // SAFETY: documented AppKit calls on the main thread.
            unsafe {
                let a: Obj = msg_send![class(c"NSAlert"), new];
                let Some(a) = a else { return 0 };
                let _: () = msg_send![&*a, setMessageText: text(title).as_deref()];
                let _: () = msg_send![&*a, setInformativeText: text(body).as_deref()];
                for b in buttons {
                    let _: Obj = msg_send![&*a, addButtonWithTitle: text(b).as_deref()];
                }
                let r: isize = msg_send![&*a, runModal];
                refocus(win);
                r
            }
        })
    }

    pub fn alert(win: &mut minifb::Window, title: &str, body: &str) {
        message(win, title, body, &["OK"]);
    }

    /// Ask a question; `yes` names the button that agrees.
    pub fn ask(win: &mut minifb::Window, title: &str, body: &str, yes: &str, no: &str) -> bool {
        message(win, title, body, &[yes, no]) == 1000 // NSAlertFirstButtonReturn
    }
}

#[cfg(windows)]
mod imp {
    use super::{Cmd, Node};
    use std::ffi::{c_void, OsStr, OsString};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};
    use std::ptr::{null, null_mut};

    type Handle = *mut c_void;

    #[repr(C)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    /// OPENFILENAMEW
    #[repr(C)]
    struct OpenFileName {
        size: u32,
        owner: Handle,
        instance: Handle,
        filter: *const u16,
        custom_filter: *mut u16,
        max_custom: u32,
        filter_index: u32,
        file: *mut u16,
        max_file: u32,
        file_title: *mut u16,
        max_title: u32,
        initial_dir: *const u16,
        title: *const u16,
        flags: u32,
        file_offset: u16,
        file_extension: u16,
        def_ext: *const u16,
        cust_data: isize,
        hook: *const c_void,
        template: *const u16,
        reserved: *mut c_void,
        reserved2: u32,
        flags_ex: u32,
    }
    #[cfg(target_pointer_width = "64")]
    const _: () = assert!(std::mem::size_of::<OpenFileName>() == 152);

    #[link(name = "user32")]
    extern "system" {
        fn CreateMenu() -> Handle;
        fn CreatePopupMenu() -> Handle;
        fn AppendMenuW(menu: Handle, flags: u32, id: usize, text: *const u16) -> i32;
        fn GetMenu(win: Handle) -> Handle;
        fn SetMenu(win: Handle, menu: Handle) -> i32;
        fn DestroyMenu(menu: Handle) -> i32;
        fn GetClientRect(win: Handle, r: *mut Rect) -> i32;
        fn GetWindowRect(win: Handle, r: *mut Rect) -> i32;
        fn MoveWindow(win: Handle, x: i32, y: i32, w: i32, h: i32, repaint: i32) -> i32;
        fn MessageBoxW(win: Handle, text: *const u16, title: *const u16, kind: u32) -> i32;
    }
    #[link(name = "comdlg32")]
    extern "system" {
        fn GetOpenFileNameW(o: *mut OpenFileName) -> i32;
        fn GetSaveFileNameW(o: *mut OpenFileName) -> i32;
    }

    fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
        s.as_ref().encode_wide().chain([0]).collect()
    }

    pub struct Native;

    impl Native {
        pub fn new() -> Self {
            Native
        }

        /// A window opened at another size starts without a bar.
        pub fn attached(&self, win: &mut minifb::Window) -> bool {
            // SAFETY: the handle of a live window.
            unsafe { !GetMenu(win.get_window_handle()).is_null() }
        }

        pub fn build(
            &mut self,
            win: &mut minifb::Window,
            menus: &[(&'static str, Vec<Node>)],
            cmds: &mut Vec<Cmd>,
        ) {
            const POPUP: u32 = 0x10;
            let hwnd: Handle = win.get_window_handle();
            // SAFETY: documented user32 calls on the window's own thread; the
            // strings outlive the calls, which copy them.
            unsafe {
                let bar = CreateMenu();
                for (title, nodes) in menus {
                    let m = popup(nodes, cmds);
                    AppendMenuW(bar, POPUP, m as usize, wide(title).as_ptr());
                }
                let old = GetMenu(hwnd);
                let height = || {
                    let mut r = Rect {
                        left: 0,
                        top: 0,
                        right: 0,
                        bottom: 0,
                    };
                    GetClientRect(hwnd, &mut r);
                    r.bottom
                };
                let before = height();
                SetMenu(hwnd, bar);
                if !old.is_null() {
                    DestroyMenu(old);
                } else {
                    // Make room, so that the picture keeps its size.
                    let lost = before - height();
                    let mut r = Rect {
                        left: 0,
                        top: 0,
                        right: 0,
                        bottom: 0,
                    };
                    if lost > 0 && GetWindowRect(hwnd, &mut r) != 0 {
                        let (w, h) = (r.right - r.left, r.bottom - r.top + lost);
                        MoveWindow(hwnd, r.left, r.top, w, h, 1);
                    }
                }
            }
        }

        /// minifb keeps the last WM_COMMAND.
        pub fn chosen(&mut self, win: &mut minifb::Window) -> Option<usize> {
            win.is_menu_pressed()
        }

        /// Windows does not pass on the click that closes a menu.
        pub fn closed(&mut self) -> bool {
            false
        }
    }

    unsafe fn popup(nodes: &[Node], cmds: &mut Vec<Cmd>) -> Handle {
        const GRAYED: u32 = 1;
        const CHECKED: u32 = 8;
        const POPUP: u32 = 0x10;
        const SEPARATOR: u32 = 0x800;
        // "&" marks an access key: file names must not.
        let label = |l: &str| wide(l.replace('&', "&&"));
        let m = CreatePopupMenu();
        for n in nodes {
            match n {
                Node::Line => AppendMenuW(m, SEPARATOR, 0, null()),
                Node::Sub(l, nodes) => {
                    let sub = popup(nodes, cmds);
                    AppendMenuW(m, POPUP, sub as usize, label(l).as_ptr())
                }
                Node::Item {
                    label: l,
                    cmd,
                    checked,
                    enabled,
                    ..
                } => {
                    cmds.push(*cmd);
                    let c = if *checked { CHECKED } else { 0 };
                    let g = if *enabled { 0 } else { GRAYED };
                    AppendMenuW(m, c | g, cmds.len(), label(l).as_ptr())
                }
            };
        }
        m
    }

    /// The system's file dialog, starting in `dir`.
    pub fn open_file(
        win: &mut minifb::Window,
        what: &str,
        dir: &Path,
        ext: &[&str],
    ) -> Option<PathBuf> {
        // OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | OFN_FILEMUSTEXIST | OFN_HIDEREADONLY
        const FLAGS: u32 = 0x8 | 0x800 | 0x1000 | 0x4;
        dialog(win, what, dir, ext, FLAGS, None)
    }

    /// The system's dialog to name a new `.img` file, starting with `path`.
    pub fn save_file(win: &mut minifb::Window, what: &str, path: &Path) -> Option<PathBuf> {
        // OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY. It doesn't
        // offer to replace a file, because that is refused.
        const FLAGS: u32 = 0x8 | 0x800 | 0x4;
        dialog(win, what, path.parent()?, &["img"], FLAGS, path.file_name())
    }

    /// Open a file, or save one if there is a `name` to start with.
    fn dialog(
        win: &mut minifb::Window,
        what: &str,
        dir: &Path,
        ext: &[&str],
        flags: u32,
        name: Option<&OsStr>,
    ) -> Option<PathBuf> {
        let known = format!("*.{}", ext.join(";*."));
        let filter = wide(format!("{known}\0{known}\0All files\0*.*\0"));
        let (dir, what) = (wide(dir), wide(what));
        let def_ext = wide(ext[0]);
        let mut file = name.map(wide).unwrap_or_default();
        file.resize(4096, 0);
        let mut o = OpenFileName {
            size: std::mem::size_of::<OpenFileName>() as u32,
            owner: win.get_window_handle(),
            instance: null_mut(),
            filter: filter.as_ptr(),
            custom_filter: null_mut(),
            max_custom: 0,
            filter_index: 1,
            file: file.as_mut_ptr(),
            max_file: file.len() as u32,
            file_title: null_mut(),
            max_title: 0,
            initial_dir: dir.as_ptr(),
            title: what.as_ptr(),
            flags,
            file_offset: 0,
            file_extension: 0,
            def_ext: if name.is_some() { def_ext.as_ptr() } else { null() },
            cust_data: 0,
            hook: null(),
            template: null(),
            reserved: null_mut(),
            reserved2: 0,
            flags_ex: 0,
        };
        // SAFETY: a filled-in OPENFILENAMEW whose buffers outlive the call.
        let done = unsafe {
            if name.is_some() {
                GetSaveFileNameW(&mut o)
            } else {
                GetOpenFileNameW(&mut o)
            }
        };
        if done == 0 {
            return None;
        }
        let n = file.iter().position(|c| *c == 0).unwrap_or(file.len());
        Some(PathBuf::from(OsString::from_wide(&file[..n])))
    }

    fn message(win: &mut minifb::Window, title: &str, body: &str, kind: u32) -> i32 {
        let text = wide(format!("{title}\n\n{body}"));
        // SAFETY: NUL-terminated strings and a live window.
        unsafe {
            MessageBoxW(
                win.get_window_handle(),
                text.as_ptr(),
                wide("Mindset").as_ptr(),
                kind,
            )
        }
    }

    pub fn alert(win: &mut minifb::Window, title: &str, body: &str) {
        message(win, title, body, 0);
    }

    /// Ask a question. A message box can't name its buttons: OK is `yes`.
    pub fn ask(win: &mut minifb::Window, title: &str, body: &str, yes: &str, no: &str) -> bool {
        let body = format!("{body}\n\nOK: {yes}\nCancel: {no}");
        message(win, title, &body, 1) == 1 // MB_OKCANCEL, IDOK
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod imp {
    use super::{Cmd, Node};
    use std::path::{Path, PathBuf};

    pub struct Native;

    impl Native {
        pub fn new() -> Self {
            Native
        }
        pub fn attached(&self, _win: &mut minifb::Window) -> bool {
            true
        }
        pub fn build(
            &mut self,
            _win: &mut minifb::Window,
            _menus: &[(&'static str, Vec<Node>)],
            _cmds: &mut Vec<Cmd>,
        ) {
        }
        pub fn chosen(&mut self, _win: &mut minifb::Window) -> Option<usize> {
            None
        }
        pub fn closed(&mut self) -> bool {
            false
        }
    }

    pub fn open_file(
        _win: &mut minifb::Window,
        _what: &str,
        _dir: &Path,
        _ext: &[&str],
    ) -> Option<PathBuf> {
        None
    }
    pub fn save_file(_win: &mut minifb::Window, _what: &str, _path: &Path) -> Option<PathBuf> {
        None
    }
    pub fn alert(_win: &mut minifb::Window, _title: &str, _body: &str) {}
    pub fn ask(_w: &mut minifb::Window, _t: &str, _b: &str, _yes: &str, _no: &str) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(nodes: &[Node], out: &mut Vec<Node>) {
        for n in nodes {
            match n {
                Node::Sub(_, v) => items(v, out),
                Node::Item { .. } => out.push(n.clone()),
                Node::Line => {}
            }
        }
    }

    fn all(menu: &Menu) -> Vec<Node> {
        let mut v = Vec::new();
        for (_, nodes) in layout(menu, false) {
            items(&nodes, &mut v);
        }
        v
    }

    fn find(v: &[Node], c: Cmd) -> (bool, bool) {
        v.iter()
            .find_map(|n| match n {
                Node::Item {
                    cmd,
                    checked,
                    enabled,
                    ..
                } if *cmd == c => Some((*checked, *enabled)),
                _ => None,
            })
            .unwrap()
    }

    #[test]
    fn card_has_a_free_slot() {
        let args = ["--cf", "/a.img", "--stereo", "--cf-slot", "5"].map(String::from);
        let menu = Menu::new(&crate::parse_args(args.to_vec()).unwrap(), true);
        let v = all(&menu);
        assert!(find(&v, Cmd::CfSlot(5)).0 && !find(&v, Cmd::CfSlot(4)).0);
        assert!(!find(&v, Cmd::CfSlot(0)).1 && find(&v, Cmd::CfSlot(1)).1);
        assert!(find(&v, Cmd::Clear(Pick::Cf)).1);
        assert!(card::SIZES.iter().all(|mb| find(&v, Cmd::NewCard(*mb)).1));
    }

    #[test]
    fn layout_follows_the_options() {
        let args = crate::parse_args(vec!["--stereo".into(), "--volume".into(), "50".into()]);
        let mut menu = Menu::new(&args.unwrap(), true);
        let v = all(&menu);
        assert!(find(&v, Cmd::Toggle(Item::Stereo)).0);
        assert!(find(&v, Cmd::Volume(50)).0 && !find(&v, Cmd::Volume(100)).0);
        assert!(!find(&v, Cmd::Restart).1 && !find(&v, Cmd::Clear(Pick::Floppy(0))).1);
        menu.args.stereo = false;
        menu.args.floppy[0] = Some("/x/dos.imd".into());
        let v = all(&menu);
        assert!(find(&v, Cmd::Restart).1 && find(&v, Cmd::Clear(Pick::Floppy(0))).1);

        // No shortcut is used twice.
        let mut keys: Vec<char> = v
            .iter()
            .filter_map(|n| match n {
                Node::Item { key, .. } => *key,
                _ => None,
            })
            .collect();
        let n = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), n);
    }
}

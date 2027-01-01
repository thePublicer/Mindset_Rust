//! Host pointer capture for the window: read the cursor's global position,
//! warp it back to an anchor point, and tell whether our app has focus.
//! minifb has no pointer lock (and its macOS `is_active()` is unreliable),
//! so these go to the OS directly: CoreGraphics on macOS, user32 on Windows,
//! Xlib elsewhere (minifb is built X11-only; under Wayland it runs on XWayland,
//! which turns a hidden cursor plus warps into a pointer lock). Where
//! `supported()` is false the window follows motion over it instead.

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventCreate(source: *const c_void) -> *mut c_void;
        fn CGEventGetLocation(event: *const c_void) -> CGPoint;
        fn CGWarpMouseCursorPosition(p: CGPoint) -> i32;
        fn CGAssociateMouseAndMouseCursorPosition(connected: u32) -> i32;
        fn CGEventSourceCounterForEventType(state: i32, event: u32) -> u32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(cf: *const c_void);
    }

    pub fn supported() -> bool {
        true
    }

    /// Global cursor position in points (origin top-left of the main display).
    pub fn cursor() -> Option<(f64, f64)> {
        unsafe {
            let e = CGEventCreate(std::ptr::null());
            if e.is_null() {
                return None;
            }
            let p = CGEventGetLocation(e);
            CFRelease(e);
            Some((p.x, p.y))
        }
    }

    pub fn warp(x: f64, y: f64) {
        unsafe {
            CGWarpMouseCursorPosition(CGPoint { x, y });
            // A warp otherwise freezes pointer events for ~0.25 s.
            CGAssociateMouseAndMouseCursorPosition(1);
        }
    }

    /// Set when macOS asks the app to quit.
    static QUIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    objc2::define_class!(
        // SAFETY: NSObject has no subclassing requirements, and the class
        // has no Drop or instance variables.
        #[unsafe(super(objc2::runtime::NSObject))]
        #[name = "MindsetAppDelegate"]
        struct AppDelegate;

        impl AppDelegate {
            #[unsafe(method(applicationShouldTerminate:))]
            fn should_terminate(&self, _app: *mut objc2::runtime::AnyObject) -> usize {
                QUIT.store(true, std::sync::atomic::Ordering::Release);
                0 // NSTerminateCancel: the window loop ends the process
            }
        }
    );

    /// Cmd+Q and the Dock's Quit end the process on the spot, before disks
    /// are written back: turn them into a request for the window loop.
    pub fn catch_quit() {
        use objc2::runtime::{AnyClass, AnyObject};
        use objc2::{msg_send, rc::Retained, ClassType};
        let Some(cls) = AnyClass::get(c"NSApplication") else {
            return;
        };
        // SAFETY: documented AppKit calls on the main thread (minifb's). The
        // app does not retain its delegate, so it is leaked on purpose.
        unsafe {
            let app: *mut AnyObject = msg_send![cls, sharedApplication];
            let d: Option<Retained<AppDelegate>> = msg_send![AppDelegate::class(), new];
            if let (false, Some(d)) = (app.is_null(), d) {
                let _: () = msg_send![app, setDelegate: &*d];
                std::mem::forget(d);
            }
        }
    }

    pub fn quit_requested() -> bool {
        QUIT.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Left and right button presses so far, anywhere in the session.
    /// minifb drains all events at once, so it misses a press and release
    /// between two polls (a quick trackpad tap); the counter does not.
    pub fn presses() -> Option<[u32; 2]> {
        // kCGEventSourceStateCombinedSessionState, kCGEventLeft/RightMouseDown
        Some([1, 3].map(|e| unsafe { CGEventSourceCounterForEventType(0, e) }))
    }

    /// Whether this application is the active (frontmost) one.
    pub fn focused(_win: &mut minifb::Window) -> bool {
        use objc2::msg_send;
        use objc2::runtime::{AnyClass, AnyObject, Bool};
        let Some(cls) = AnyClass::get(c"NSApplication") else {
            return false;
        };
        unsafe {
            let app: *mut AnyObject = msg_send![cls, sharedApplication];
            if app.is_null() {
                return false;
            }
            let active: Bool = msg_send![app, isActive];
            active.as_bool()
        }
    }

    /// Whether this window has the keyboard.
    pub fn has_keys(win: &mut minifb::Window) -> bool {
        use objc2::runtime::{AnyObject, Bool};
        let w: *mut AnyObject = win.get_window_handle().cast();
        // SAFETY: minifb's handle is its live NSWindow (or null, which
        // answers 0).
        let key: Bool = unsafe { objc2::msg_send![w, isKeyWindow] };
        key.as_bool() && focused(win)
    }

    #[link(name = "AppKit", kind = "framework")]
    extern "C" {}

    /// CGPoint for AppKit's methods.
    #[repr(C)]
    struct NSPoint(CGPoint);
    // SAFETY: the layout of CGPoint: two doubles.
    unsafe impl objc2::Encode for NSPoint {
        const ENCODING: objc2::Encoding = objc2::Encoding::Struct(
            "CGPoint",
            &[objc2::Encoding::Double, objc2::Encoding::Double],
        );
    }

    /// Whether the pointer is on this window and nothing covers it there.
    pub fn over(win: &mut minifb::Window) -> bool {
        use objc2::msg_send;
        use objc2::runtime::{AnyClass, AnyObject};
        let (Some(event), Some(window)) = (AnyClass::get(c"NSEvent"), AnyClass::get(c"NSWindow"))
        else {
            return true;
        };
        let w: *mut AnyObject = win.get_window_handle().cast();
        // SAFETY: documented AppKit calls on the main thread, with minifb's
        // live NSWindow.
        unsafe {
            let p: NSPoint = msg_send![event, mouseLocation];
            let top: isize =
                msg_send![window, windowNumberAtPoint: p, belowWindowWithWindowNumber: 0isize];
            let n: isize = msg_send![w, windowNumber];
            top == n
        }
    }

    /// Take a window off the screen for good.
    pub fn hide(win: &mut minifb::Window) {
        use objc2::runtime::AnyObject;
        let w: *mut AnyObject = win.get_window_handle().cast();
        // SAFETY: as above.
        let _: () = unsafe { objc2::msg_send![w, orderOut: None::<&AnyObject>] };
    }
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;

    #[repr(C)]
    struct POINT {
        x: i32,
        y: i32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetCursorPos(p: *mut POINT) -> i32;
        fn SetCursorPos(x: i32, y: i32) -> i32;
        fn GetForegroundWindow() -> *mut c_void;
    }

    pub fn supported() -> bool {
        true
    }

    pub fn cursor() -> Option<(f64, f64)> {
        let mut p = POINT { x: 0, y: 0 };
        (unsafe { GetCursorPos(&mut p) } != 0).then_some((p.x as f64, p.y as f64))
    }

    pub fn warp(x: f64, y: f64) {
        unsafe {
            SetCursorPos(x as i32, y as i32);
        }
    }

    pub fn focused(win: &mut minifb::Window) -> bool {
        unsafe { GetForegroundWindow() == win.get_window_handle() }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use std::os::raw::{c_int, c_uint};
    use x11_dl::xlib::{Display, Window, Xlib};

    /// Our own connection to the X server (minifb keeps its own private).
    struct X {
        lib: Xlib,
        dpy: *mut Display,
        root: Window,
    }

    thread_local! {
        static X11: Option<X> = unsafe {
            let lib = Xlib::open().ok()?;
            let dpy = (lib.XOpenDisplay)(std::ptr::null());
            if dpy.is_null() {
                return None;
            }
            let root = (lib.XDefaultRootWindow)(dpy);
            Some(X { lib, dpy, root })
        };
    }

    pub fn supported() -> bool {
        X11.with(|x| x.is_some())
    }

    pub fn cursor() -> Option<(f64, f64)> {
        X11.with(|x| {
            let x = x.as_ref()?;
            let (mut r, mut c): (Window, Window) = (0, 0);
            let (mut rx, mut ry, mut wx, mut wy): (c_int, c_int, c_int, c_int) = (0, 0, 0, 0);
            let mut mask: c_uint = 0;
            let ok = unsafe {
                (x.lib.XQueryPointer)(
                    x.dpy, x.root, &mut r, &mut c, &mut rx, &mut ry, &mut wx, &mut wy, &mut mask,
                )
            };
            (ok != 0).then_some((rx as f64, ry as f64))
        })
    }

    pub fn warp(px: f64, py: f64) {
        X11.with(|x| {
            if let Some(x) = x {
                unsafe {
                    (x.lib.XWarpPointer)(x.dpy, 0, x.root, 0, 0, 0, 0, px as c_int, py as c_int);
                    (x.lib.XFlush)(x.dpy);
                }
            }
        })
    }

    /// minifb's X11 backend tracks FocusIn/FocusOut correctly.
    pub fn focused(win: &mut minifb::Window) -> bool {
        win.is_active()
    }
}

#[cfg(not(any(unix, windows)))]
mod imp {
    pub fn supported() -> bool {
        false
    }
    pub fn cursor() -> Option<(f64, f64)> {
        None
    }
    pub fn warp(_x: f64, _y: f64) {}
    pub fn focused(_win: &mut minifb::Window) -> bool {
        false
    }
}

/// Whether pointer capture works here (on Linux: an X display could be opened).
pub fn supported() -> bool {
    imp::supported()
}

pub fn cursor() -> Option<(f64, f64)> {
    imp::cursor()
}

pub fn warp(x: f64, y: f64) {
    imp::warp(x, y)
}

/// Whether the emulator window (or app) has the input focus.
pub fn focused(win: &mut minifb::Window) -> bool {
    imp::focused(win)
}

/// Whether keys go to this window, and not to another one of ours.
pub fn has_keys(win: &mut minifb::Window) -> bool {
    #[cfg(target_os = "macos")]
    return imp::has_keys(win);
    #[cfg(not(target_os = "macos"))]
    imp::focused(win)
}

/// Whether a press now is for this window. Only macOS counts presses for all
/// windows together (see `Presses`).
pub fn over(win: &mut minifb::Window) -> bool {
    #[cfg(target_os = "macos")]
    return imp::over(win);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = win;
        true
    }
}

#[cfg(target_os = "macos")]
pub use imp::hide;

/// Let the system's own Quit command (macOS) end the window loop, so that
/// disks and settings are saved.
pub fn catch_quit() {
    #[cfg(target_os = "macos")]
    imp::catch_quit();
}

pub fn quit_requested() -> bool {
    #[cfg(target_os = "macos")]
    return imp::quit_requested();
    #[cfg(not(target_os = "macos"))]
    false
}

/// Finds new button presses, also ones too short for minifb to show (where
/// the system counts presses: macOS).
pub struct Presses {
    down: [bool; 2],
    #[cfg(target_os = "macos")]
    count: Option<[u32; 2]>,
}

impl Presses {
    pub fn new() -> Self {
        Presses {
            down: [false; 2],
            #[cfg(target_os = "macos")]
            count: imp::presses(),
        }
    }

    /// Left and right presses since the last call, given the buttons that
    /// are down now.
    pub fn poll(&mut self, win: &mut minifb::Window, down: [bool; 2]) -> [bool; 2] {
        let was = std::mem::replace(&mut self.down, down);
        #[cfg(target_os = "macos")]
        if let (Some(now), Some(old)) = (imp::presses(), self.count) {
            self.count = Some(now);
            // The counter covers every app, so only while ours is in front.
            let ours = focused(win);
            return [ours && now[0] != old[0], ours && now[1] != old[1]];
        }
        let _ = win;
        [down[0] && !was[0], down[1] && !was[1]]
    }
}

#[cfg(test)]
mod tests {
    /// Moves the real pointer 10 units and back: run by hand with
    /// `cargo test -p mindset-emu -- --ignored pointer`.
    #[test]
    #[ignore]
    fn pointer_warp_round_trip() {
        if !super::supported() {
            return;
        }
        let (x, y) = super::cursor().expect("cursor position");
        super::warp(x + 10.0, y + 10.0);
        let (x2, y2) = super::cursor().expect("cursor position");
        super::warp(x, y);
        // Warps land on device pixels, so allow under a point of error.
        assert!((x2 - x - 10.0).abs() < 1.0 && (y2 - y - 10.0).abs() < 1.0);
        let (x3, y3) = super::cursor().unwrap();
        assert!((x3 - x).abs() < 1.0 && (y3 - y).abs() < 1.0);
    }
}

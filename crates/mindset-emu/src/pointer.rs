//! Host pointer capture for the window: read the cursor's global position,
//! warp it back to an anchor point, and tell whether our app has focus.
//! minifb has no pointer lock (and its macOS `is_active()` is unreliable),
//! so these go to the OS directly. `SUPPORTED` is false where there is no
//! backend; the window then falls back to feeding motion over it.

use std::ffi::c_void;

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
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(cf: *const c_void);
    }

    pub const SUPPORTED: bool = true;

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

    /// Whether this application is the active (frontmost) one.
    pub fn focused(_win: *mut c_void) -> bool {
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

    pub const SUPPORTED: bool = true;

    pub fn cursor() -> Option<(f64, f64)> {
        let mut p = POINT { x: 0, y: 0 };
        (unsafe { GetCursorPos(&mut p) } != 0).then_some((p.x as f64, p.y as f64))
    }

    pub fn warp(x: f64, y: f64) {
        unsafe {
            SetCursorPos(x as i32, y as i32);
        }
    }

    pub fn focused(win: *mut c_void) -> bool {
        unsafe { GetForegroundWindow() == win }
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod imp {
    use std::ffi::c_void;
    pub const SUPPORTED: bool = false;
    pub fn cursor() -> Option<(f64, f64)> {
        None
    }
    pub fn warp(_x: f64, _y: f64) {}
    pub fn focused(_win: *mut c_void) -> bool {
        false
    }
}

pub const SUPPORTED: bool = imp::SUPPORTED;

pub fn cursor() -> Option<(f64, f64)> {
    imp::cursor()
}

pub fn warp(x: f64, y: f64) {
    imp::warp(x, y)
}

pub fn focused(win: *mut c_void) -> bool {
    imp::focused(win)
}

#[cfg(test)]
mod tests {
    /// Moves the real pointer 10 units and back: run by hand with
    /// `cargo test -p mindset-emu -- --ignored pointer`.
    #[test]
    #[ignore]
    fn pointer_warp_round_trip() {
        if !super::SUPPORTED {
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

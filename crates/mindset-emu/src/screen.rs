//! Puts the picture in the window and handles its events.
//!
//! minifb draws with Metal on the thread that also reads the keys, and waits
//! there for macOS to hand it the next drawable. At times that took 33 ms of
//! every 50, or a whole second when the window got covered: the picture ran
//! at 20 frames a second and keys reached the machine late, though the machine
//! itself kept its speed. So on macOS minifb only handles the window's events
//! (it draws nothing until it is given a buffer), and the picture is the
//! contents of a layer of our own, which never waits.

#[cfg(not(target_os = "macos"))]
mod imp {
    #[derive(Default)]
    pub struct Screen;

    impl Screen {
        pub fn show(
            &mut self,
            win: &mut minifb::Window,
            picture: &[u32],
            width: usize,
            height: usize,
        ) -> Result<(), String> {
            win.update_with_buffer(picture, width, height)
                .map_err(|e| e.to_string())
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use objc2::encode::{Encode, Encoding, RefEncode};
    use objc2::msg_send;
    use objc2::rc::{autoreleasepool, Retained};
    use objc2::runtime::{AnyClass, AnyObject};
    use std::ffi::c_void;
    use std::ptr::null;

    #[repr(C)]
    #[derive(Clone, Copy, Default, PartialEq)]
    struct Rect {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
    }
    const PAIR: [Encoding; 2] = [Encoding::Double, Encoding::Double];
    // SAFETY: the layout of CGRect, a CGPoint and a CGSize of two doubles each.
    unsafe impl Encode for Rect {
        const ENCODING: Encoding = Encoding::Struct(
            "CGRect",
            &[
                Encoding::Struct("CGPoint", &PAIR),
                Encoding::Struct("CGSize", &PAIR),
            ],
        );
    }

    #[repr(C)]
    struct CGColorSpace {
        _opaque: [u8; 0],
    }
    // SAFETY: the encoding of CGColorSpaceRef's pointee.
    unsafe impl RefEncode for CGColorSpace {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGColorSpace", &[]));
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGColorSpaceCreateDeviceRGB() -> *mut CGColorSpace;
        fn CGColorSpaceRetain(space: *mut CGColorSpace) -> *mut CGColorSpace;
        fn CGDataProviderCreateWithCFData(data: *const c_void) -> *const c_void;
        fn CGImageCreate(
            width: usize,
            height: usize,
            bits_per_component: usize,
            bits_per_pixel: usize,
            bytes_per_row: usize,
            space: *mut CGColorSpace,
            bitmap_info: u32,
            provider: *const c_void,
            decode: *const f64,
            interpolate: bool,
            intent: i32,
        ) -> *mut c_void;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFDataCreate(allocator: *const c_void, bytes: *const u8, len: isize) -> *const c_void;
        fn CFRelease(cf: *const c_void);
    }
    #[link(name = "QuartzCore", kind = "framework")]
    extern "C" {
        static kCAFilterNearest: *mut AnyObject;
    }

    /// 0x00RRGGBB words: kCGImageAlphaNoneSkipFirst | kCGBitmapByteOrder32Little.
    const XRGB: u32 = 6 | 2 << 12;

    #[derive(Default)]
    pub struct Screen {
        /// The window the layer is in: another size opens a new one.
        window: usize,
        layer: Option<Retained<AnyObject>>,
        frame: Rect,
        shown: Vec<u32>,
    }

    impl Screen {
        pub fn show(
            &mut self,
            win: &mut minifb::Window,
            picture: &[u32],
            width: usize,
            height: usize,
        ) -> Result<(), String> {
            assert_eq!(picture.len(), width * height);
            let w: *mut AnyObject = win.get_window_handle().cast();
            // SAFETY: minifb's handle is its live NSWindow, and this is the
            // thread that made it.
            autoreleasepool(|_| unsafe { self.draw(w, picture, width, height) })?;
            win.update();
            Ok(())
        }

        /// # Safety
        /// `win` is a live NSWindow and this is the main thread.
        unsafe fn draw(
            &mut self,
            win: *mut AnyObject,
            picture: &[u32],
            width: usize,
            height: usize,
        ) -> Result<(), String> {
            let view: *mut AnyObject = msg_send![win, contentView];
            if self.window != win as usize || self.layer.is_none() {
                let class = AnyClass::get(c"CALayer").ok_or("no CALayer")?;
                let layer: Option<Retained<AnyObject>> = msg_send![class, layer];
                let layer = layer.ok_or("no layer for the picture")?;
                let _: () = msg_send![&*layer, setOpaque: true];
                let _: () = msg_send![&*layer, setMagnificationFilter: kCAFilterNearest];
                // In front of minifb's own view, which stays empty.
                let _: () = msg_send![&*layer, setZPosition: 1.0f64];
                let _: () = msg_send![view, setWantsLayer: true];
                let parent: *mut AnyObject = msg_send![view, layer];
                if parent.is_null() {
                    return Err("the window has no layer".into());
                }
                let _: () = msg_send![parent, addSublayer: &*layer];
                self.layer = Some(layer);
                self.window = win as usize;
                self.frame = Rect::default();
                self.shown.clear();
            }
            // Not the view's bounds: minifb's content view goes up under the
            // title bar, which hid the picture's top lines.
            let frame: Rect = msg_send![win, contentLayoutRect];
            let same = self.shown == picture;
            if same && frame == self.frame {
                return Ok(());
            }
            let (Some(layer), Some(ca)) = (&self.layer, AnyClass::get(c"CATransaction")) else {
                return Err("no Core Animation".into());
            };
            let _: () = msg_send![ca, begin];
            // No fade from one frame to the next.
            let _: () = msg_send![ca, setDisableActions: true];
            if frame != self.frame {
                let _: () = msg_send![&**layer, setFrame: frame];
                self.frame = frame;
            }
            if !same {
                let image = image(win, picture, width, height);
                if !image.is_null() {
                    let _: () = msg_send![&**layer, setContents: image.cast::<AnyObject>()];
                    CFRelease(image);
                    self.shown.clear();
                    self.shown.extend_from_slice(picture);
                }
            }
            let _: () = msg_send![ca, commit];
            // Now, not when the run loop next goes idle.
            let _: () = msg_send![ca, flush];
            Ok(())
        }
    }

    /// A CGImage with a copy of the picture, in the colours of the window's
    /// screen (so they go to it unchanged, as minifb's did). The caller
    /// releases it.
    unsafe fn image(
        win: *mut AnyObject,
        picture: &[u32],
        width: usize,
        height: usize,
    ) -> *mut c_void {
        // Messages to nil give nil: off every screen there is no colour space.
        let screen: *mut AnyObject = msg_send![win, screen];
        let mut space: *mut CGColorSpace = std::ptr::null_mut();
        if !screen.is_null() {
            let colors: *mut AnyObject = msg_send![screen, colorSpace];
            if !colors.is_null() {
                space = msg_send![colors, CGColorSpace];
            }
        }
        let space = if space.is_null() {
            CGColorSpaceCreateDeviceRGB()
        } else {
            CGColorSpaceRetain(space)
        };
        let len = std::mem::size_of_val(picture) as isize;
        let data = CFDataCreate(null(), picture.as_ptr().cast(), len);
        let provider = CGDataProviderCreateWithCFData(data);
        let image = CGImageCreate(
            width,
            height,
            8,
            32,
            width * 4,
            space,
            XRGB,
            provider,
            null(),
            false,
            0,
        );
        for cf in [provider, data, space.cast_const().cast()] {
            if !cf.is_null() {
                CFRelease(cf);
            }
        }
        image
    }
}

pub use imp::Screen;

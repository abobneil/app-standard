//! A Windows app whose window is there within 30 ms of a click. Copy it to start a new desktop app.
//!
//! A new window needs about 50 ms: 15 to 40 for the app and Windows to make it, and then two frames of the screen. So
//! this app makes its window once, when the user signs in (`instant-window --background`), and keeps it ready with all
//! that is in it. "Cloaked" means that Windows draws it as always but doesn't show it. A click starts a second copy, which
//! only says "show it" to the first and ends. Closing the window cloaks it again. It waits in about 2 MB of memory.
#![windows_subsystem = "windows"]
#![cfg_attr(not(windows), allow(unused))]

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() { app::main() }

#[cfg(windows)]
mod app {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};

    type Handle = *mut c_void;
    type Answer = extern "system" fn(Handle, u32, usize, isize) -> isize;

    #[repr(C)]
    struct Class { style: u32, answer: Answer, extra: [i32; 2], app: Handle, icon: Handle, cursor: Handle, background: Handle, menu: *const u16, name: *const u16 }
    #[repr(C)]
    struct Paint { dc: Handle, rest: [u64; 8] }

    #[link(name = "user32", kind = "raw-dylib")]
    unsafe extern "system" {
        fn RegisterClassW(class: *const Class) -> u16;
        fn CreateWindowExW(more: u32, class: *const u16, title: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: Handle, menu: Handle, app: Handle, data: Handle) -> Handle;
        fn DefWindowProcW(window: Handle, message: u32, w: usize, l: isize) -> isize;
        fn GetMessageW(message: *mut [usize; 6], window: Handle, first: u32, last: u32) -> i32;
        fn TranslateMessage(message: *const [usize; 6]) -> i32;
        fn DispatchMessageW(message: *const [usize; 6]) -> isize;
        fn FindWindowW(class: *const u16, title: *const u16) -> Handle;
        fn GetWindowThreadProcessId(window: Handle, process: *mut u32) -> u32;
        fn AllowSetForegroundWindow(process: u32) -> i32;
        fn PostMessageW(window: Handle, message: u32, w: usize, l: isize) -> i32;
        fn ShowWindow(window: Handle, how: i32) -> i32;
        fn IsIconic(window: Handle) -> i32;
        fn SetForegroundWindow(window: Handle) -> i32;
        fn SetTimer(window: Handle, id: usize, ms: u32, call: Handle) -> usize;
        fn KillTimer(window: Handle, id: usize) -> i32;
        fn LoadCursorW(app: Handle, name: usize) -> Handle;
        fn BeginPaint(window: Handle, paint: *mut Paint) -> Handle;
        fn EndPaint(window: Handle, paint: *const Paint) -> i32;
    }
    #[link(name = "gdi32", kind = "raw-dylib")]
    unsafe extern "system" {
        fn TextOutW(dc: Handle, x: i32, y: i32, text: *const u16, length: i32) -> i32;
    }
    #[link(name = "dwmapi", kind = "raw-dylib")]
    unsafe extern "system" {
        fn DwmSetWindowAttribute(window: Handle, attribute: u32, value: *const i32, size: u32) -> i32;
    }

    const NAME: &str = "InstantWindow";
    const SHOW: u32 = 0x8001;
    const CLOSE: u32 = 0x10;
    const PAINT: u32 = 0xf;
    const TIMER: u32 = 0x113;
    const KEYBOARD: usize = 1;

    const HIDDEN: i32 = 0;
    const SHOWN: i32 = 4; // without taking the keyboard
    const RESTORED: i32 = 9;

    fn wide(text: &str) -> Vec<u16> { text.encode_utf16().chain([0]).collect() }

    fn cloak(window: Handle, on: bool) {
        const CLOAK: u32 = 13;
        unsafe { DwmSetWindowAttribute(window, CLOAK, &i32::from(on), 4); }
    }

    /// Ready but not seen. Hiding it first gives the keyboard back to the app that had it before.
    fn put_away(window: Handle) {
        cloak(window, true);
        unsafe { KillTimer(window, KEYBOARD); ShowWindow(window, HIDDEN); ShowWindow(window, SHOWN); }
    }

    /// First the picture, and the keyboard a moment later: taking both at once holds the picture up by 3 ms.
    fn show(window: Handle) {
        cloak(window, false);
        unsafe {
            if IsIconic(window) != 0 { ShowWindow(window, RESTORED); }
            SetTimer(window, KEYBOARD, 20, null_mut());
        }
    }

    extern "system" fn answer(window: Handle, message: u32, w: usize, l: isize) -> isize {
        match message {
            SHOW => show(window),
            CLOSE => put_away(window),
            TIMER => unsafe { KillTimer(window, KEYBOARD); SetForegroundWindow(window); },
            PAINT => unsafe {
                let mut paint = Paint { dc: null_mut(), rest: [0; 8] };
                let dc = BeginPaint(window, &mut paint);
                let text = wide("Ready.");
                TextOutW(dc, 24, 24, text.as_ptr(), text.len() as i32 - 1);
                EndPaint(window, &paint);
            },
            _ => return unsafe { DefWindowProcW(window, message, w, l) },
        }
        0
    }

    pub fn main() {
        let name = wide(NAME);
        let background = std::env::args().any(|a| a == "--background");
        unsafe {
            let first = FindWindowW(name.as_ptr(), null());
            if !first.is_null() {
                let mut process = 0;
                GetWindowThreadProcessId(first, &mut process);
                AllowSetForegroundWindow(process); // only the app that was clicked may hand on the keyboard
                if !background { PostMessageW(first, SHOW, 0, 0); }
                return;
            }
            const ARROW: usize = 32512;
            const WHITE: Handle = 6 as Handle;
            const ORDINARY: u32 = 0x00cf_0000;
            let none = null_mut();
            RegisterClassW(&Class { style: 0, answer, extra: [0; 2], app: none, icon: none, cursor: LoadCursorW(none, ARROW), background: WHITE, menu: null(), name: name.as_ptr() });
            let window = CreateWindowExW(0, name.as_ptr(), wide("Instant window").as_ptr(), ORDINARY, 100, 100, 640, 420, none, none, none, none);
            put_away(window);
            if !background { show(window); }
            let mut message = [0; 6];
            while GetMessageW(&mut message, none, 0, 0) > 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
}

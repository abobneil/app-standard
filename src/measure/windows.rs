//! Windows: a job object of its own, which counts time and memory for everything in it and ends it all together.
use crate::json::J;
use crate::measure::{GIVE_UP, Measured, command_line};
use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::process::Child;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

type Handle = *mut c_void;

#[repr(C)]
#[derive(Default)]
struct Limits { times: [i64; 2], flags: u32, working_set: [usize; 2], active: u32, affinity: usize, classes: [u32; 2], io: [u64; 6], memory: [usize; 2], peak_process: usize, peak_job: usize }
#[repr(C)]
#[derive(Default)]
struct Accounting { times: [i64; 4], faults: u32, processes: u32, active: u32, terminated: u32 }
#[repr(C)]
struct Ids { assigned: u32, listed: u32, ids: [usize; 256] }
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Rect { left: i32, top: i32, right: i32, bottom: i32 }
#[repr(C)]
#[derive(Default)]
struct Bitmap { size: u32, width: i32, height: i32, planes: u16, bits: u16, rest: [u32; 7] }

const ACCOUNTING: i32 = 1;
const IDS: i32 = 3;
const LIMITS: i32 = 9;
const KILL_ON_CLOSE: u32 = 0x2000;
const SUSPENDED: u32 = 4;

#[link(name = "kernel32", kind = "raw-dylib")]
unsafe extern "system" {
    fn CreateJobObjectW(security: *const c_void, name: *const u16) -> Handle;
    fn SetInformationJobObject(job: Handle, class: i32, info: *const c_void, size: u32) -> i32;
    fn QueryInformationJobObject(job: Handle, class: i32, info: *mut c_void, size: u32, got: *mut u32) -> i32;
    fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
    fn TerminateJobObject(job: Handle, code: u32) -> i32;
    fn WaitForSingleObject(handle: Handle, ms: u32) -> u32;
}
#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    fn NtResumeProcess(process: Handle) -> i32;
}
#[link(name = "user32", kind = "raw-dylib")]
unsafe extern "system" {
    fn SetProcessDpiAwarenessContext(context: isize) -> i32;
    fn EnumWindows(each: extern "system" fn(Handle, *mut c_void) -> i32, list: *mut c_void) -> i32;
    fn EnumChildWindows(parent: Handle, each: extern "system" fn(Handle, *mut c_void) -> i32, list: *mut c_void) -> i32;
    fn GetWindowThreadProcessId(window: Handle, process: *mut u32) -> u32;
    fn IsWindowVisible(window: Handle) -> i32;
    fn IsIconic(window: Handle) -> i32;
    fn InternalGetWindowText(window: Handle, text: *mut u16, max: i32) -> i32;
    fn GetClassNameW(window: Handle, text: *mut u16, max: i32) -> i32;
    fn GetWindowRect(window: Handle, rect: *mut Rect) -> i32;
    fn GetClientRect(window: Handle, rect: *mut Rect) -> i32;
    fn ClientToScreen(window: Handle, point: *mut Rect) -> i32;
    fn PrintWindow(window: Handle, dc: Handle, flags: u32) -> i32;
    fn SendMessageTimeoutW(window: Handle, message: u32, w: usize, l: isize, flags: u32, ms: u32, result: *mut usize) -> isize;
}
#[link(name = "gdi32", kind = "raw-dylib")]
unsafe extern "system" {
    fn CreateCompatibleDC(dc: Handle) -> Handle;
    fn CreateDIBSection(dc: Handle, info: *const Bitmap, usage: u32, bits: *mut *mut u32, section: Handle, offset: u32) -> Handle;
    fn SelectObject(dc: Handle, object: Handle) -> Handle;
    fn DeleteObject(object: Handle) -> i32;
    fn DeleteDC(dc: Handle) -> i32;
}
#[link(name = "dwmapi", kind = "raw-dylib")]
unsafe extern "system" {
    fn DwmGetWindowAttribute(window: Handle, attribute: u32, value: *mut u32, size: u32) -> i32;
}

/// The app and everything it starts. Ends with this value, and also when appcheck itself is ended.
pub struct App { child: Child, job: OwnedHandle }

impl App {
    pub fn start(words: &[String], env: &J) -> Result<App, String> {
        let failed = |e: std::io::Error| format!("cannot start {}: {e}", words[0]);
        let job = unsafe { CreateJobObjectW(null(), null()) };
        if job.is_null() { return Err(failed(std::io::Error::last_os_error())); }
        let job = unsafe { OwnedHandle::from_raw_handle(job) };
        let limits = Limits { flags: KILL_ON_CLOSE, ..Default::default() };
        if unsafe { SetInformationJobObject(job.as_raw_handle(), LIMITS, (&raw const limits).cast(), size_of::<Limits>() as u32) } == 0 { return Err(failed(std::io::Error::last_os_error())); }
        // Held still until it is in the job, so that nothing it starts can be missed.
        let mut child = command_line(words, env).creation_flags(SUSPENDED).spawn().map_err(failed)?;
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0 {
            let e = std::io::Error::last_os_error();
            let _ = child.kill();
            return Err(failed(e));
        }
        unsafe { NtResumeProcess(child.as_raw_handle()); }
        Ok(App { child, job })
    }

    /// Waits for it to end: what it took, and the code it ended with. None when it didn't end in time.
    pub fn finish(mut self, began: Instant) -> Result<Option<(Measured, i32)>, String> {
        let late = unsafe { WaitForSingleObject(self.child.as_raw_handle(), GIVE_UP.as_millis() as u32) } != 0;
        let ms = began.elapsed().as_secs_f64() * 1000.0;
        if late { return Ok(None); }
        let code = self.child.wait().map_err(|e| e.to_string())?.code().unwrap_or(0);
        Ok(Some((Measured { ms, mb: self.mb() }, code)))
    }

    /// How it ended, if it has.
    pub fn ended(&mut self) -> Option<String> { self.child.try_wait().ok()?.map(|s| s.to_string()) }

    fn ask<T>(&self, class: i32, info: &mut T) {
        unsafe { QueryInformationJobObject(self.job.as_raw_handle(), class, (&raw mut *info).cast(), size_of::<T>() as u32, null_mut()); }
    }

    /// The most memory all of its processes together have asked Windows for at one moment.
    pub fn mb(&self) -> f64 {
        let mut limits = Limits::default();
        self.ask(LIMITS, &mut limits);
        limits.peak_job as f64 / 1_048_576.0
    }

    /// True once one of its windows is on the screen with something drawn in it, and answers. `which` is the title of a
    /// window, the class of a window or of a part inside one, or true for any window.
    pub fn shows(&self, which: &J) -> Result<bool, String> {
        unsafe { SetProcessDpiAwarenessContext(-4); } // real pixels on every screen
        let mut ids = Ids { assigned: 0, listed: 0, ids: [0; 256] };
        self.ask(IDS, &mut ids);
        let ids = &ids.ids[..(ids.listed as usize).min(256)];
        Ok(windows(None).into_iter().filter(|w| ids.contains(&owner(*w)) && on_screen(*w)).any(|top| {
            let Some(name) = which.str() else { return answers(top) && drawn(top, top) };
            let part = if [text(top, InternalGetWindowText), text(top, GetClassNameW)].iter().any(|t| t == name) { Some(top) }
                else { windows(Some(top)).into_iter().find(|w| unsafe { IsWindowVisible(*w) } != 0 && text(*w, GetClassNameW) == name) };
            part.is_some_and(|part| answers(top) && drawn(top, part))
        }))
    }
}

impl Drop for App {
    /// Comes back when all of it is gone, so that the next start finds no file or profile still in use.
    fn drop(&mut self) {
        unsafe { TerminateJobObject(self.job.as_raw_handle(), 1); }
        let began = Instant::now();
        loop {
            let mut a = Accounting::default();
            self.ask(ACCOUNTING, &mut a);
            if a.active == 0 || began.elapsed() > Duration::from_secs(5) { break; }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// `list` is the vector that `windows` below hands over.
extern "system" fn collect(window: Handle, list: *mut c_void) -> i32 {
    unsafe { (*list.cast::<Vec<Handle>>()).push(window); }
    1
}

fn windows(inside: Option<Handle>) -> Vec<Handle> {
    let mut all: Vec<Handle> = Vec::new();
    let list = (&raw mut all).cast();
    unsafe { match inside { None => EnumWindows(collect, list), Some(w) => EnumChildWindows(w, collect, list) }; }
    all
}

fn owner(window: Handle) -> usize {
    let mut id = 0;
    unsafe { GetWindowThreadProcessId(window, &mut id); }
    id as usize
}

/// Visible, not minimized, and not hidden by Windows itself ("cloaked").
fn on_screen(window: Handle) -> bool {
    const CLOAKED: u32 = 14;
    let mut cloaked = 0;
    unsafe { DwmGetWindowAttribute(window, CLOAKED, &mut cloaked, 4); }
    cloaked == 0 && unsafe { IsWindowVisible(window) != 0 && IsIconic(window) == 0 }
}

/// Both ways to read a text leave the app alone, so a busy one can't hold this up.
fn text(window: Handle, read: unsafe extern "system" fn(Handle, *mut u16, i32) -> i32) -> String {
    let mut t = [0; 256];
    let n = unsafe { read(window, t.as_mut_ptr(), 256) };
    String::from_utf16_lossy(&t[..n.max(0) as usize])
}

/// Its thread takes messages, so a click or a key gets an answer. Asked before `drawn`, which waits for that thread.
fn answers(window: Handle) -> bool {
    const IF_NOT_HUNG: u32 = 2;
    unsafe { SendMessageTimeoutW(window, 0, 0, 0, IF_NOT_HUNG, 100, &mut 0) != 0 }
}

/// More than one color inside `part`, as Windows shows the window `top`. An empty window has one.
fn drawn(top: Handle, part: Handle) -> bool {
    const AS_SHOWN: u32 = 2;
    let (mut all, mut size, mut at) = (Rect::default(), Rect::default(), Rect::default());
    if unsafe { GetWindowRect(top, &mut all) == 0 || GetClientRect(part, &mut size) == 0 || ClientToScreen(part, &mut at) == 0 } { return false; }
    let (width, height) = (all.right - all.left, all.bottom - all.top);
    let (x, y) = (at.left - all.left, at.top - all.top);
    let (x0, x1) = (x.clamp(0, width) as usize, (x + size.right).clamp(0, width) as usize);
    let (y0, y1) = (y.clamp(0, height) as usize, (y + size.bottom).clamp(0, height) as usize);
    if x0 >= x1 || y0 >= y1 { return false; }
    let info = Bitmap { size: 40, width, height: -height, planes: 1, bits: 32, ..Default::default() };
    let mut pixels = null_mut();
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        let bitmap = CreateDIBSection(dc, &info, 0, &mut pixels, null_mut(), 0);
        let mut found = false;
        if !bitmap.is_null() {
            let old = SelectObject(dc, bitmap);
            if PrintWindow(top, dc, AS_SHOWN) != 0 {
                let pixels = std::slice::from_raw_parts(pixels, width as usize * height as usize);
                let mut inside = pixels.chunks(width as usize).take(y1).skip(y0).flat_map(|row| &row[x0..x1]).map(|p| p & 0xff_ffff);
                let first = inside.next();
                found = inside.any(|p| Some(p) != first);
            }
            SelectObject(dc, old);
            DeleteObject(bitmap);
        }
        DeleteDC(dc);
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[link(name = "user32", kind = "raw-dylib")]
    unsafe extern "system" {
        fn CreateWindowExW(more: u32, class: *const u16, text: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: Handle, menu: Handle, app: Handle, data: Handle) -> Handle;
        fn GetMessageW(message: *mut [usize; 6], window: Handle, first: u32, last: u32) -> i32;
        fn DispatchMessageW(message: *const [usize; 6]) -> isize;
    }

    /// Windows' own STATIC window shows its text, so without one it stays empty.
    #[test]
    #[ignore = "started by the test below"]
    fn window() {
        const VISIBLE: u32 = 0x10cf_0000;
        let wide = |t: &str| t.encode_utf16().chain([0]).collect::<Vec<_>>();
        let how = std::env::var("WINDOW").unwrap();
        let open = |class: &str, text: &str, style: u32, parent: Handle| unsafe { CreateWindowExW(0, wide(class).as_ptr(), wide(text).as_ptr(), style, 20, 20, 300, 200, parent, null_mut(), null_mut(), null_mut()) };
        let top = open("STATIC", if how == "drawn" { "Ready" } else { "" }, VISIBLE, null_mut());
        assert!(!top.is_null());
        if how == "part" { open("BUTTON", "Go", 0x5000_0000, top); }
        let mut m = [0; 6];
        while unsafe { GetMessageW(&mut m, null_mut(), 0, 0) } > 0 {
            unsafe { DispatchMessageW(&m); }
            if how == "stuck" { std::thread::sleep(Duration::from_secs(60)); }
        }
    }

    #[test]
    fn a_window_counts_when_it_shows_something_and_answers() {
        let me = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        let words: Vec<String> = [&me, "--exact", "measure::system::tests::window", "--ignored"].map(String::from).into();
        let ready = |how: &str, which: &str| {
            let env = crate::json::parse(&format!(r#"{{"WINDOW":"{how}"}}"#)).unwrap();
            let which = crate::json::parse(which).unwrap();
            let app = App::start(&words, &env).unwrap();
            let began = Instant::now();
            while began.elapsed() < Duration::from_secs(2) {
                if app.shows(&which).unwrap() { return true; }
                std::thread::sleep(Duration::from_millis(2));
            }
            false
        };
        assert!(ready("drawn", "true"));
        assert!(ready("drawn", r#""Ready""#));
        assert!(ready("part", r#""Button""#));
        assert!(!ready("drawn", r#""Other""#));
        assert!(!ready("drawn", r#""Button""#));
        assert!(!ready("empty", "true"));
        let began = Instant::now();
        assert!(!ready("stuck", "true"));
        assert!(began.elapsed() < Duration::from_secs(10), "a stuck app held this up");
    }
}

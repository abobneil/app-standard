//! Windows: a job object of its own, which counts time and memory for everything in it and ends it all together.
use crate::json::J;
use crate::measure::{GIVE_UP, Measured, command_line, number};
use std::ffi::c_void;
use std::fs::File;
use std::io::Read;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Child;
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

#[path = "screen.rs"]
mod screen;

pub type Handle = *mut c_void;

#[repr(C)]
#[derive(Default)]
struct Limits { times: [i64; 2], flags: u32, working_set: [usize; 2], active: u32, affinity: usize, classes: [u32; 2], io: [u64; 6], memory: [usize; 2], peak_process: usize, peak_job: usize }
#[repr(C)]
struct Ids { assigned: u32, listed: u32, ids: [usize; 256] }
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct Rect { pub left: i32, pub top: i32, pub right: i32, pub bottom: i32 }
#[repr(C)]
#[derive(Default)]
struct Bitmap { size: u32, width: i32, height: i32, planes: u16, bits: u16, rest: [u32; 7] }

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
    fn OpenProcess(rights: u32, inherit: i32, id: u32) -> Handle;
}
#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    fn NtResumeProcess(process: Handle) -> i32;
}
#[link(name = "user32", kind = "raw-dylib")]
unsafe extern "system" {
    fn GetWindowDpiAwarenessContext(window: Handle) -> Handle;
    fn SetThreadDpiAwarenessContext(context: Handle) -> Handle;
    fn WaitForInputIdle(process: Handle, ms: u32) -> u32;
    fn MonitorFromWindow(window: Handle, otherwise: u32) -> Handle;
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
    fn PostMessageW(window: Handle, message: u32, w: usize, l: isize) -> i32;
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
pub struct App { child: Child, job: Arc<OwnedHandle>, _done: Sender<()> }

impl App {
    /// It is ended after `limit`.
    pub fn start(words: &[String], env: &J, limit: Duration) -> Result<App, String> {
        let failed = |e: std::io::Error| format!("cannot start {}: {e}", words[0]);
        let job = unsafe { CreateJobObjectW(null(), null()) };
        if job.is_null() { return Err(failed(std::io::Error::last_os_error())); }
        let job = Arc::new(unsafe { OwnedHandle::from_raw_handle(job) });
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
        // Ends one that never does. Also, a window that hangs while it is looked at holds this up until its app is gone.
        let (_done, over) = channel();
        let late = job.clone();
        std::thread::spawn(move || if over.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) { unsafe { TerminateJobObject(late.as_raw_handle(), 1); } });
        Ok(App { child, job, _done })
    }

    /// Waits for it to end: what it took, and the code it ended with. None when it didn't end in time.
    pub fn finish(mut self, began: Instant) -> Result<Option<(Measured, i32)>, String> {
        let code = self.child.wait().map_err(|e| e.to_string())?.code().unwrap_or(0);
        let took = began.elapsed();
        if took >= GIVE_UP { return Ok(None); } // ended by the thread that `start` left waiting
        let ms = took.as_secs_f64() * 1000.0;
        Ok(Some((Measured { ms, mb: self.mb() }, code)))
    }

    /// How it ended, if it has.
    pub fn ended(&mut self) -> Option<String> { self.child.try_wait().ok()?.map(|s| s.to_string()) }

    fn ask<T>(&self, class: i32, info: &mut T) {
        unsafe { QueryInformationJobObject(self.job.as_raw_handle(), class, (&raw mut *info).cast(), size_of::<T>() as u32, null_mut()); }
    }

    /// Its windows that are on the screen.
    pub fn windows(&self) -> Vec<Handle> {
        let ids = self.processes();
        windows(None).into_iter().filter(|w| ids.contains(&owner(*w)) && on_screen(*w)).collect()
    }

    /// Waits until it has started up and has nothing to do. Another copy started before that could take its place.
    pub fn settle(&self) {
        unsafe { WaitForInputIdle(self.child.as_raw_handle(), GIVE_UP.as_millis() as u32); }
    }

    /// Closes its windows as a click on the cross does, and waits until they are gone.
    pub fn close(&self) -> Result<(), String> {
        const CLOSE: u32 = 0x10;
        for w in self.windows() { unsafe { PostMessageW(w, CLOSE, 0, 0); } }
        let began = Instant::now();
        while !self.windows().is_empty() {
            if began.elapsed() > Duration::from_secs(5) { return Err("its window stays when it is closed".into()); }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    fn processes(&self) -> Vec<usize> {
        let mut ids = Ids { assigned: 0, listed: 0, ids: [0; 256] };
        self.ask(IDS, &mut ids);
        ids.ids[..(ids.listed as usize).min(256)].to_vec()
    }

    /// The most memory all of its processes together have asked Windows for at one moment.
    pub fn mb(&self) -> f64 {
        let mut limits = Limits::default();
        self.ask(LIMITS, &mut limits);
        limits.peak_job as f64 / 1_048_576.0
    }

    /// Since when one of its windows is on the screen with something drawn in it, and answers. `which` is the title of a
    /// window, the class of a window or of a part inside one, or true for any window. `began` is when it was started.
    pub fn shows(&self, which: &J, began: Instant) -> Result<Option<Instant>, String> {
        Ok(self.windows().into_iter().find_map(|top| {
            let Some(name) = which.str() else { return ready(top, top, began) };
            if [text(top, InternalGetWindowText), text(top, GetClassNameW)].iter().any(|t| t == name) { return ready(top, top, began); }
            let mut parts = windows(Some(top)).into_iter().filter(|w| unsafe { IsWindowVisible(*w) } != 0 && text(*w, GetClassNameW) == name);
            parts.find_map(|part| ready(top, part, began))
        }))
    }
}

impl Drop for App {
    /// Comes back when all of it is gone, so that the next start finds no file or profile still in use. The job counts a
    /// process as gone while it is still closing its files, so the processes themselves are waited for.
    fn drop(&mut self) {
        let all: Vec<_> = self.processes().into_iter().filter_map(open).collect();
        unsafe { TerminateJobObject(self.job.as_raw_handle(), 1); }
        let began = Instant::now();
        for p in all { unsafe { WaitForSingleObject(p.as_raw_handle(), Duration::from_secs(5).saturating_sub(began.elapsed()).as_millis() as u32); } }
    }
}

/// A process to wait for.
fn open(process: usize) -> Option<OwnedHandle> {
    const WAIT: u32 = 0x10_0000;
    let p = unsafe { OpenProcess(WAIT, 0, process as u32) };
    (!p.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(p) })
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

/// Visible, inside a screen, not minimized, and not hidden by Windows itself ("cloaked").
fn on_screen(window: Handle) -> bool {
    const CLOAKED: u32 = 14;
    let mut cloaked = 0;
    unsafe { DwmGetWindowAttribute(window, CLOAKED, &mut cloaked, 4); }
    cloaked == 0 && unsafe { IsWindowVisible(window) != 0 && IsIconic(window) == 0 && !MonitorFromWindow(window, 0).is_null() }
}

/// Both ways to read a text leave the app alone, so a busy one can't hold this up.
fn text(window: Handle, read: unsafe extern "system" fn(Handle, *mut u16, i32) -> i32) -> String {
    let mut t = [0; 256];
    let n = unsafe { read(window, t.as_mut_ptr(), 256) };
    String::from_utf16_lossy(&t[..n.max(0) as usize])
}

/// Since when it is ready: it shows something, it answers, and the screen has had that picture since. Asking Windows for the
/// picture of a window holds it up, so that comes later and only proves what there was to see. When the screen doesn't show
/// that picture, or can't be followed, the time is that of the asking, 50 ms late or more, and a
/// note says so: the window may be covered.
fn ready(top: Handle, part: Handle, began: Instant) -> Option<Instant> {
    const LOOK: Duration = Duration::from_millis(50);
    const SLOW: Duration = Duration::from_millis(50); // the standard's limit for an answer
    screen::follow();
    let answer = || {
        let asked = Instant::now();
        (answers(top) && answers(part)).then(|| asked.elapsed() > SLOW)
    };
    answer()?; // `drawn` waits for that thread
    let first = Instant::now();
    let mut usable = first;
    while first.elapsed() < LOOK {
        std::thread::sleep(Duration::from_millis(5));
        if answer()? { usable = Instant::now(); } // busy until now
    }
    let asked = Instant::now();
    let seen = drawn(top, part)?;
    let got = Instant::now();
    if answer()? || got - asked > SLOW * 2 { usable = Instant::now(); }
    std::thread::sleep(LOOK); // what was drawn just now may not be on the screen yet
    let shown = screen::shown_since(&place(part)?, &seen, began).unwrap_or_else(|| {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| eprintln!("note: the screen didn't show exactly this window, so its time is 50 ms or more too long. Is it covered, see-through, or on a screen that isn't at 100%?"));
        got
    });
    Some(shown.max(usable))
}

/// Where the inside of a window is on the screen, in real pixels.
fn place(window: Handle) -> Option<Rect> {
    const REAL_PIXELS: Handle = -4_isize as Handle;
    let (mut size, mut at) = (Rect::default(), Rect::default());
    unsafe { SetThreadDpiAwarenessContext(REAL_PIXELS); }
    if unsafe { GetClientRect(window, &mut size) == 0 || ClientToScreen(window, &mut at) == 0 } { return None; }
    Some(Rect { left: at.left, top: at.top, right: at.left + size.right, bottom: at.top + size.bottom })
}

/// Its thread takes messages, so a click or a key gets an answer.
fn answers(window: Handle) -> bool {
    const IF_NOT_HUNG: u32 = 2;
    unsafe { SendMessageTimeoutW(window, 0, 0, 0, IF_NOT_HUNG, 100, &mut 0) != 0 }
}

/// What Windows shows inside `part` of the window `top`, if that is more than one color. An empty window has one.
fn drawn(top: Handle, part: Handle) -> Option<screen::Picture> {
    const AS_SHOWN: u32 = 2;
    unsafe { SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(top)); } // sizes as the app itself knows them
    let (mut all, mut size, mut at) = (Rect::default(), Rect::default(), Rect::default());
    if unsafe { GetWindowRect(top, &mut all) == 0 || GetClientRect(part, &mut size) == 0 || ClientToScreen(part, &mut at) == 0 } { return None; }
    let (width, height) = (all.right - all.left, all.bottom - all.top);
    let (x, y) = (at.left - all.left, at.top - all.top);
    let (x0, x1) = (x.clamp(0, width) as usize, (x + size.right).clamp(0, width) as usize);
    let (y0, y1) = (y.clamp(0, height) as usize, (y + size.bottom).clamp(0, height) as usize);
    if x0 >= x1 || y0 >= y1 { return None; }
    let info = Bitmap { size: 40, width, height: -height, planes: 1, bits: 32, ..Default::default() };
    let mut pixels = null_mut();
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        let bitmap = CreateDIBSection(dc, &info, 0, &mut pixels, null_mut(), 0);
        let mut found = None;
        if !bitmap.is_null() {
            let old = SelectObject(dc, bitmap);
            if PrintWindow(top, dc, AS_SHOWN) != 0 {
                let pixels = std::slice::from_raw_parts(pixels, width as usize * height as usize);
                let inside: Vec<u32> = pixels.chunks(width as usize).take(y1).skip(y0).flat_map(|row| &row[x0..x1]).map(|p| p & screen::COLOR).collect();
                if inside.iter().any(|p| *p != inside[0]) { found = Some(screen::Picture { width: x1 - x0, pixels: inside }); }
            }
            SelectObject(dc, old);
            DeleteObject(bitmap);
        }
        DeleteDC(dc);
        found
    }
}

/// A program needs nothing else when every DLL it names is part of Windows, and it is no .NET program without its .NET.
pub fn self_contained(mut f: File) -> bool {
    let mut b = Vec::new();
    f.read_to_end(&mut b).is_ok() && alone(&b).unwrap_or(false)
}

fn alone(b: &[u8]) -> Option<bool> {
    let n = |at, len| number(b, at, len);
    let pe = n(0x3c, 4)?;
    if !b.starts_with(b"MZ") || b.get(pe..pe + 4)? != b"PE\0\0" { return None; }
    let (sections, options) = (n(pe + 6, 2)?, pe + 24);
    let folders = options + if n(options, 2)? == 0x20b { 112 } else { 96 };
    let table = options + n(pe + 20, 2)?;
    let address = |folder: usize| if folder < n(folders - 4, 4)? { n(folders + folder * 8, 4) } else { Some(0) };
    // Addresses are those in memory. The section that holds one says where it is in the file.
    let place = |address: usize| (0..sections).map(|i| table + i * 40).find_map(|s| {
        let inside = address.checked_sub(n(s + 12, 4)?)?;
        (inside < n(s + 16, 4)?).then_some(n(s + 20, 4)? + inside)
    });
    const DOTNET: usize = 14;
    if address(DOTNET)? != 0 || (holds(b, &DOTNET_LAUNCHER) && !holds(b, b"DotNetRuntimeInfo")) { return Some(false); }
    for (folder, size, name) in [(1, 20, 12), (13, 32, 4)] { // DLLs loaded at the start, and those loaded when first used
        let mut at = address(folder)?;
        while at != 0 {
            let dll = n(place(at)? + name, 4)?;
            if dll == 0 { break; }
            let dll = b.get(place(dll)?..)?.split(|b| *b == 0).next()?;
            if !part_of_windows(&String::from_utf8_lossy(dll).to_lowercase()) { return Some(false); }
            at += size;
        }
    }
    Some(true)
}

/// In every launcher that .NET makes. One with .NET itself inside also exports DotNetRuntimeInfo.
const DOTNET_LAUNCHER: [u8; 32] = [
    0x8b, 0x12, 0x02, 0xb9, 0x6a, 0x61, 0x20, 0x38, 0x72, 0x7b, 0x93, 0x02, 0x14, 0xd7, 0xa0, 0x32,
    0x13, 0xf5, 0xb9, 0xe6, 0xef, 0xae, 0x33, 0x18, 0xee, 0x3b, 0x2d, 0xce, 0x24, 0xb3, 0x6a, 0xae,
];

fn holds(b: &[u8], part: &[u8]) -> bool { b.windows(part.len()).any(|w| w == part) }

fn part_of_windows(dll: &str) -> bool {
    // Microsoft's C++ libraries: many machines have them in the system folder, and a new one does not.
    if ["vcruntime", "vccorlib", "vcomp", "vcamp", "msvcp1", "msvcr1", "concrt", "mfc", "ucrtbased"].iter().any(|p| dll.starts_with(p)) { return false; }
    // Windows resolves api-ms-… and ext-ms-… names itself.
    dll.starts_with("api-ms-") || dll.starts_with("ext-ms-") || std::env::var_os("SystemRoot").is_some_and(|r| Path::new(&r).join("System32").join(dll).exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[link(name = "user32", kind = "raw-dylib")]
    unsafe extern "system" {
        fn CreateWindowExW(more: u32, class: *const u16, text: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: Handle, menu: Handle, app: Handle, data: Handle) -> Handle;
        fn GetMessageW(message: *mut [usize; 6], window: Handle, first: u32, last: u32) -> i32;
        fn DispatchMessageW(message: *const [usize; 6]) -> isize;
        fn SetTimer(window: Handle, id: usize, ms: u32, call: Handle) -> usize;
        fn DefWindowProcW(window: Handle, message: u32, w: usize, l: isize) -> isize;
        fn SetWindowLongPtrW(window: Handle, what: i32, value: isize) -> isize;
    }

    /// Answers when it is asked, and hangs when it has to draw.
    extern "system" fn half(window: Handle, message: u32, w: usize, l: isize) -> isize {
        const PRINT: [u32; 3] = [0xf, 0x317, 0x318];
        if PRINT.contains(&message) { std::thread::sleep(Duration::from_secs(60)); }
        unsafe { DefWindowProcW(window, message, w, l) }
    }

    /// Windows' own STATIC window shows its text, so without one it stays empty.
    #[test]
    #[ignore = "started by the test below"]
    fn window() {
        const VISIBLE: u32 = 0x10cf_0000;
        let born = Instant::now();
        let wide = |t: &str| t.encode_utf16().chain([0]).collect::<Vec<_>>();
        let how = std::env::var("WINDOW").unwrap();
        let open = |class: &str, text: &str, style: u32, parent: Handle| unsafe { CreateWindowExW(0, wide(class).as_ptr(), wide(text).as_ptr(), style, 20, 20, 300, 200, parent, null_mut(), null_mut(), null_mut()) };
        let top = open("STATIC", if how == "drawn" { "Ready" } else { "" }, VISIBLE, null_mut());
        assert!(!top.is_null());
        let button = || open("BUTTON", "Go", 0x5000_0000, top);
        if how == "part" { button(); }
        if how == "late" { unsafe { SetTimer(top, 1, 200, null_mut()); } }
        if how == "half" { unsafe { SetWindowLongPtrW(top, -4, half as *const () as isize); } }
        let (mut m, mut busy) = ([0; 6], false);
        while unsafe { GetMessageW(&mut m, null_mut(), 0, 0) } > 0 {
            unsafe { DispatchMessageW(&m); }
            const TIMER: u32 = 0x113;
            if how == "late" && m[1] as u32 == TIMER && !busy { busy = true; std::thread::sleep(Duration::from_millis(700).saturating_sub(born.elapsed())); button(); }
            if how == "stuck" { std::thread::sleep(Duration::from_secs(60)); }
        }
    }

    #[test]
    fn a_window_counts_when_it_shows_something_and_answers() {
        let me = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        let words: Vec<String> = [&me, "--exact", "measure::system::tests::window", "--ignored"].map(String::from).into();
        let since = |how: &str, which: &str| {
            let env = crate::json::parse(&format!(r#"{{"WINDOW":"{how}"}}"#)).unwrap();
            let which = crate::json::parse(which).unwrap();
            let began = Instant::now();
            let app = App::start(&words, &env, GIVE_UP).unwrap();
            while began.elapsed() < Duration::from_secs(2) {
                if let Some(t) = app.shows(&which, began).unwrap() { return Some(t - began); }
                std::thread::sleep(Duration::from_millis(2));
            }
            None
        };
        let ready = |how: &str, which: &str| since(how, which).is_some();
        assert!(ready("drawn", "true"));
        assert!(ready("drawn", r#""Ready""#));
        assert!(ready("part", r#""Button""#));
        assert!(!ready("drawn", r#""Other""#));
        assert!(!ready("drawn", r#""Button""#));
        assert!(!ready("empty", "true"));
        // Empty for 200 ms, then busy, and something to see only 700 ms after its start.
        let late = since("late", "true").unwrap();
        assert!(late >= Duration::from_millis(700), "ready too early: {late:?}");
        for how in ["stuck", "half"] {
            let began = Instant::now();
            assert!(!ready(how, "true"));
            assert!(began.elapsed() < Duration::from_secs(10), "a window that is {how} held this up");
        }
        assert!(part_of_windows("kernel32.dll") && part_of_windows("api-ms-win-crt-heap-l1-1-0.dll"));
        assert!(!part_of_windows("vcruntime140.dll") && !part_of_windows("qt6core.dll"));
    }
}

//! Linux: a process group of its own, and the kernel's own account of time and memory.
use crate::json::J;
use crate::measure::{GIVE_UP, Measured, command_line, number};
use std::fs::File;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::Child;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

// The kernel's own account of a finished process: struct rusage, of which only ru_maxrss (KB) is read here.
#[repr(C)]
struct Usage { times: [i64; 4], max_rss_kb: i64, rest: [i64; 13] }

unsafe extern "C" {
    fn wait4(pid: i32, status: *mut i32, options: i32, usage: *mut Usage) -> i32;
    fn kill(pid: i32, signal: i32) -> i32;
    fn signal(number: i32, handler: usize) -> usize;
    fn _exit(code: i32) -> !;
}

/// The group being measured, 0 for none.
static GROUP: AtomicI32 = AtomicI32::new(0);

fn end_group() {
    let group = GROUP.swap(0, Ordering::SeqCst);
    if group > 0 { unsafe { kill(-group, 9); } }
}

/// Ctrl-C must not leave a server behind. Only what a signal handler may call: kill, _exit and atomics.
extern "C" fn on_signal(number: i32) {
    end_group();
    unsafe { _exit(128 + number) }
}

fn watch_signals() {
    for n in [1, 2, 15] { unsafe { signal(n, on_signal as *const () as usize); } }
}

/// The app and everything it starts. Ends with this value.
pub struct App(Child);

impl App {
    pub fn start(words: &[String], env: &J, _: Duration) -> Result<App, String> {
        watch_signals();
        let child = command_line(words, env).process_group(0).spawn().map_err(|e| format!("cannot start {}: {e}", words[0]))?;
        GROUP.store(child.id() as i32, Ordering::SeqCst);
        Ok(App(child))
    }

    /// Waits for it to end: what it took, and the code it ended with. None when it didn't end in time.
    pub fn finish(self, began: Instant) -> Result<Option<(Measured, i32)>, String> {
        let (done, over) = channel::<()>();
        // Ends one that never does. Waiting below stays a plain wait, so the time is exact.
        let watchdog = std::thread::spawn(move || {
            let late = over.recv_timeout(GIVE_UP) == Err(std::sync::mpsc::RecvTimeoutError::Timeout);
            if late { end_group(); }
            late
        });
        let mut status = 0;
        let mut usage = Usage { times: [0; 4], max_rss_kb: 0, rest: [0; 13] };
        // Waited for here and nowhere else, so the id is still ours.
        let got = unsafe { wait4(self.0.id() as i32, &mut status, 0, &mut usage) };
        let ms = began.elapsed().as_secs_f64() * 1000.0;
        drop(done);
        if watchdog.join().unwrap_or(false) { return Ok(None); }
        if got < 0 { return Err("could not wait for it".into()); }
        let ended = if status & 0x7f == 0 { (status >> 8) & 0xff } else { 128 + (status & 0x7f) };
        Ok(Some((Measured { ms, mb: usage.max_rss_kb as f64 / 1024.0 }, ended)))
    }

    /// How it ended, if it has.
    pub fn ended(&mut self) -> Option<String> { self.0.try_wait().ok()?.map(|s| s.to_string()) }

    /// The most memory each process of the group has held, added up.
    pub fn mb(&self) -> f64 {
        let Ok(all) = std::fs::read_dir("/proc") else { return 0.0 };
        let kb = all.flatten().filter_map(|p| {
            let stat = std::fs::read_to_string(p.path().join("stat")).ok()?;
            // After the name, which may hold spaces: state, parent, group.
            if stat.rsplit_once(')')?.1.split_whitespace().nth(2)? != self.0.id().to_string() { return None; }
            let status = std::fs::read_to_string(p.path().join("status")).ok()?;
            status.lines().find_map(|l| l.strip_prefix("VmHWM:"))?.trim().split(' ').next()?.parse::<f64>().ok()
        });
        kb.sum::<f64>() / 1024.0
    }

    pub fn shows(&self, _: &J, _: Instant) -> Result<Option<Instant>, String> { Err("only Windows can measure a window so far".into()) }
    pub fn windows(&self) -> Vec<()> { Vec::new() }
    pub fn settle(&self) {}
    pub fn close(&self) -> Result<(), String> { Ok(()) }
}

impl Drop for App {
    fn drop(&mut self) {
        end_group(); // and what it left running
        let _ = self.0.wait();
    }
}

/// An ELF file that names no loader needs nothing else to start. Its start says so. Not read whole: Linux counts the
/// memory this process holds toward the programs it starts.
pub fn self_contained(f: File) -> bool {
    let mut b = Vec::new();
    if f.take(65_536).read_to_end(&mut b).is_err() || !b.starts_with(b"\x7fELF\x02\x01") { return false; }
    let (Some(table), Some(size), Some(count)) = (number(&b, 32, 8), number(&b, 54, 2), number(&b, 56, 2)) else { return false };
    const INTERP: usize = 3;
    (0..count).all(|i| number(&b, table + i * size, 4).is_some_and(|kind| kind != INTERP))
}

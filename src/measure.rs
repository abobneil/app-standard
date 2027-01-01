//! Starts an app again and again, and takes the 95th percentile of the time and the most memory it held.
use crate::json::J;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

const LAUNCHES: usize = 20;
/// A server starts slower and holds a port, so it is started fewer times.
const SERVER_LAUNCHES: usize = 5;
/// A busy machine can spoil a round, and a slow app can't get lucky in one: the best round counts.
const ROUNDS: usize = 3;
const GIVE_UP: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 30 });

pub struct Measured { pub ms: f64, pub mb: f64 }

pub fn check(c: &J) -> Result<Measured, String> {
    let name = c.get("name");
    let words: Vec<String> = c.get("run").items().iter().map(J::to_string).collect();
    let max = c.get("maxMs").num().unwrap_or(0.0);
    let ready = c.get("ready").str();
    let once = || match ready { Some(path) => server(&words, c.get("env"), path), None => command(&words, c.get("env"), c.get("exit").num().unwrap_or(0.0) as i32) };
    let fail = |e: String| format!("{name}: {e}");
    once().map_err(fail)?; // the first start fills the disk cache
    let mut best = Measured { ms: f64::INFINITY, mb: 0.0 };
    for _ in 0..ROUNDS {
        let mut all = Vec::new();
        for _ in 0..if ready.is_some() { SERVER_LAUNCHES } else { LAUNCHES } {
            let m = once().map_err(fail)?;
            all.push(m.ms);
            best.mb = best.mb.max(m.mb);
        }
        best.ms = best.ms.min(percentile(&mut all));
        if best.ms <= max { break; }
    }
    Ok(best)
}

fn percentile(all: &mut [f64]) -> f64 {
    all.sort_by(f64::total_cmp);
    all[(all.len() * 95).div_ceil(100) - 1]
}

/// In a process group of its own, so that everything it starts can be ended with it.
fn start(words: &[String], env: &J) -> Result<Child, String> {
    let mut c = Command::new(&words[0]);
    c.args(&words[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    c.envs(env.pairs().iter().map(|(k, v)| (k, v.to_string())));
    watch_signals();
    let child = c.process_group(0).spawn().map_err(|e| format!("cannot start {}: {e}", words[0]))?;
    GROUP.store(child.id() as i32, Ordering::SeqCst);
    Ok(child)
}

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

fn command(words: &[String], env: &J, want: i32) -> Result<Measured, String> {
    let began = Instant::now();
    let child = start(words, env)?;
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
    let got = unsafe { wait4(child.id() as i32, &mut status, 0, &mut usage) };
    let ms = began.elapsed().as_secs_f64() * 1000.0;
    drop(done);
    let late = watchdog.join().unwrap_or(false);
    end_group(); // what it left running
    if late { return Err(format!("{} did not end within {} s", words.join(" "), GIVE_UP.as_secs())); }
    if got < 0 { return Err("could not wait for it".into()); }
    let ended = if status & 0x7f == 0 { (status >> 8) & 0xff } else { 128 + (status & 0x7f) };
    if ended != want { return Err(format!("{} ended with {ended}, not {want}", words.join(" "))); }
    Ok(Measured { ms, mb: usage.max_rss_kb as f64 / 1024.0 })
}

fn server(words: &[String], env: &J, path: &str) -> Result<Measured, String> {
    let port = TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map_err(|e| e.to_string())?.port();
    let words: Vec<_> = words.iter().map(|w| w.replace("{port}", &port.to_string())).collect();
    let began = Instant::now();
    let mut child = start(&words, env)?;
    let id = child.id();
    let result = loop {
        if answers(port, path) { break Ok(Measured { ms: began.elapsed().as_secs_f64() * 1000.0, mb: tree_mb(id) }); }
        if let Ok(Some(s)) = child.try_wait() { break Err(format!("it ended before it answered ({s})")); }
        if began.elapsed() > GIVE_UP { break Err(format!("no answer on port {port} within {} s", GIVE_UP.as_secs())); }
        std::thread::sleep(Duration::from_millis(2));
    };
    end_group();
    let _ = child.wait();
    result
}

/// A page counts as ready when it answers and the answer isn't an error.
fn answers(port: u16, path: &str) -> bool {
    let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = s.write_all(format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").as_bytes());
    let mut head = [0; 12];
    s.read_exact(&mut head).is_ok() && matches!(head[9], b'2' | b'3')
}

/// The most memory each process of the group has held, added up.
fn tree_mb(group: u32) -> f64 {
    let Ok(all) = std::fs::read_dir("/proc") else { return 0.0 };
    let kb = all.flatten().filter_map(|p| {
        let stat = std::fs::read_to_string(p.path().join("stat")).ok()?;
        // After the name, which may hold spaces: state, parent, group.
        if stat.rsplit_once(')')?.1.split_whitespace().nth(2)? != group.to_string() { return None; }
        let status = std::fs::read_to_string(p.path().join("status")).ok()?;
        status.lines().find_map(|l| l.strip_prefix("VmHWM:"))?.trim().split(' ').next()?.parse::<f64>().ok()
    });
    kb.sum::<f64>() / 1024.0
}

/// A file's size, and its start, which holds all that `self_contained` needs. Not the whole file: Linux counts the
/// memory this process holds toward the programs it starts.
pub fn size_and_head(path: &str) -> Option<(u64, Vec<u8>)> {
    let f = std::fs::File::open(path).ok()?;
    let size = f.metadata().ok().filter(|m| m.is_file())?.len();
    let mut head = Vec::new();
    f.take(65_536).read_to_end(&mut head).ok()?;
    Some((size, head))
}

/// An ELF file that names no loader needs nothing else to start.
pub fn self_contained(b: &[u8]) -> bool {
    let n = |at: usize, len: usize| b.get(at..at + len).map(|s| s.iter().rev().fold(0usize, |n, x| n << 8 | *x as usize));
    if !b.starts_with(b"\x7fELF\x02\x01") { return false; }
    let (Some(table), Some(size), Some(count)) = (n(32, 8), n(54, 2), n(56, 2)) else { return false };
    const INTERP: usize = 3;
    (0..count).all(|i| n(table + i * size, 4).is_some_and(|kind| kind != INTERP))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One at a time, as the tool itself does: there is one group to end.
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    fn run(words: &[&str], want: i32) -> Result<Measured, String> { let _turn = TURN.lock(); command(&words.iter().map(|w| w.to_string()).collect::<Vec<_>>(), &crate::json::parse(r#"{"CODE":3}"#).unwrap(), want) }

    #[test]
    fn times_a_command_and_checks_how_it_ended() {
        let m = run(&["sleep", "0.05"], 0).unwrap();
        assert!(m.ms >= 50.0 && m.ms < 1000.0 && m.mb > 0.1, "{} {}", m.ms, m.mb);
        assert!(run(&["sh", "-c", "exit 3"], 3).is_ok());
        assert!(run(&["sh", "-c", "exit 3"], 0).is_err());
        assert!(run(&["sh", "-c", "exit $CODE"], 3).is_ok());
        assert!(run(&["sh", "-c", "kill -9 $$"], 137).is_ok());
        assert!(run(&["/no/such"], 0).is_err());
        assert!(run(&["sleep", "60"], 0).err().unwrap().contains("did not end"));
    }

    #[test]
    fn nothing_it_started_stays() {
        let mark = format!("3{}", std::process::id());
        run(&["sh", "-c", &format!("sleep {mark} & exit 0")], 0).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let left = std::fs::read_dir("/proc").unwrap().flatten().filter_map(|p| std::fs::read(p.path().join("cmdline")).ok());
        assert_eq!(left.filter(|c| c.starts_with(format!("sleep\0{mark}").as_bytes())).count(), 0);
    }

    #[test]
    fn the_95th_percentile_of_20_is_the_19th() {
        assert_eq!(percentile(&mut (1..=20).rev().map(f64::from).collect::<Vec<_>>()), 19.0);
        assert_eq!(percentile(&mut [1.0, 5.0, 2.0]), 5.0);
    }

    #[test]
    fn a_static_file_is_self_contained_and_a_script_is_not() {
        assert!(self_contained(&std::fs::read(std::env::current_exe().unwrap()).unwrap()));
        assert!(!self_contained(&std::fs::read("/usr/bin/env").unwrap()));
        assert!(!self_contained(b"#!/bin/sh"));
        assert!(!self_contained(b"\x7fELF\x02\x01"));
    }
}

//! Starts an app again and again, and takes the 95th percentile of the time and the most memory it held.
use crate::json::J;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const LAUNCHES: usize = 20;
/// A server starts slower and holds a port, so it is started fewer times.
const SERVER_LAUNCHES: usize = 5;
/// A busy machine can spoil a round, and a slow app can't get lucky in one: the best round counts.
const ROUNDS: usize = 3;
const GIVE_UP: Duration = Duration::from_secs(30);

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

fn start(words: &[String], env: &J, group: bool) -> Result<Child, String> {
    let mut c = Command::new(&words[0]);
    c.args(&words[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    c.envs(env.pairs().iter().map(|(k, v)| (k, v.to_string())));
    if group { c.process_group(0); }
    c.spawn().map_err(|e| format!("cannot start {}: {e}", words[0]))
}

// The kernel's own account of a finished process: struct rusage, of which only ru_maxrss (KB) is read here.
#[repr(C)]
struct Usage { times: [i64; 4], max_rss_kb: i64, rest: [i64; 13] }

unsafe extern "C" {
    fn wait4(pid: i32, status: *mut i32, options: i32, usage: *mut Usage) -> i32;
    fn kill(pid: i32, signal: i32) -> i32;
}

fn command(words: &[String], env: &J, want: i32) -> Result<Measured, String> {
    let began = Instant::now();
    let child = start(words, env, false)?;
    let mut status = 0;
    let mut usage = Usage { times: [0; 4], max_rss_kb: 0, rest: [0; 13] };
    // Waited for here and nowhere else, so the id is still ours.
    let got = unsafe { wait4(child.id() as i32, &mut status, 0, &mut usage) };
    let ms = began.elapsed().as_secs_f64() * 1000.0;
    if got < 0 { return Err("could not wait for it".into()); }
    let ended = if status & 0x7f == 0 { (status >> 8) & 0xff } else { 128 + (status & 0x7f) };
    if ended != want { return Err(format!("{} ended with {ended}, not {want}", words.join(" "))); }
    Ok(Measured { ms, mb: usage.max_rss_kb as f64 / 1024.0 })
}

fn server(words: &[String], env: &J, path: &str) -> Result<Measured, String> {
    let port = TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map_err(|e| e.to_string())?.port();
    let words: Vec<_> = words.iter().map(|w| w.replace("{port}", &port.to_string())).collect();
    let began = Instant::now();
    let mut child = start(&words, env, true)?;
    let id = child.id();
    let result = loop {
        if answers(port, path) { break Ok(Measured { ms: began.elapsed().as_secs_f64() * 1000.0, mb: tree_mb(id) }); }
        if let Ok(Some(s)) = child.try_wait() { break Err(format!("it ended before it answered ({s})")); }
        if began.elapsed() > GIVE_UP { break Err(format!("no answer on port {port} within {} s", GIVE_UP.as_secs())); }
        std::thread::sleep(Duration::from_millis(2));
    };
    unsafe { kill(-(id as i32), 9) }; // it and everything it started: they are one group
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

    fn run(words: &[&str], want: i32) -> Result<Measured, String> { command(&words.iter().map(|w| w.to_string()).collect::<Vec<_>>(), &crate::json::parse(r#"{"CODE":3}"#).unwrap(), want) }

    #[test]
    fn times_a_command_and_checks_how_it_ended() {
        let m = run(&["sleep", "0.05"], 0).unwrap();
        assert!(m.ms >= 50.0 && m.ms < 1000.0 && m.mb > 0.1, "{} {}", m.ms, m.mb);
        assert!(run(&["sh", "-c", "exit 3"], 3).is_ok());
        assert!(run(&["sh", "-c", "exit 3"], 0).is_err());
        assert!(run(&["sh", "-c", "exit $CODE"], 3).is_ok());
        assert!(run(&["sh", "-c", "kill -9 $$"], 137).is_ok());
        assert!(run(&["/no/such"], 0).is_err());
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

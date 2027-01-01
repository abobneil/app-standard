//! Starts an app again and again, and takes the 95th percentile of the time and the most memory it held.
use crate::json::J;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[cfg_attr(unix, path = "measure/unix.rs")]
#[cfg_attr(windows, path = "measure/windows.rs")]
mod system;
use system::App;

const LAUNCHES: usize = 20;
/// A server or a window starts slower, so it is started fewer times.
const SLOW_LAUNCHES: usize = 5;
/// A busy machine can spoil a round, and a slow app can't get lucky in one: the best round counts.
const ROUNDS: usize = 3;
const GIVE_UP: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 30 });

pub struct Measured { pub ms: f64, pub mb: f64 }

pub fn check(c: &J) -> Result<Measured, String> {
    let name = c.get("name");
    let words: Vec<String> = c.get("run").items().iter().map(J::to_string).collect();
    let max = c.get("maxMs").num().unwrap_or(0.0);
    let (ready, window) = (c.get("ready").str(), c.get("window"));
    let once = || match ready {
        Some(path) => server(&words, c.get("env"), path),
        None if window.truthy() => until(&words, c.get("env"), "no window on the screen with something in it", |app| app.shows(window)),
        None => command(&words, c.get("env"), c.get("exit").num().unwrap_or(0.0) as i32),
    };
    let fail = |e: String| format!("{name}: {e}");
    once().map_err(fail)?; // the first start fills the disk cache
    let mut best = Measured { ms: f64::INFINITY, mb: 0.0 };
    for _ in 0..ROUNDS {
        let mut all = Vec::new();
        for _ in 0..if ready.is_some() || window.truthy() { SLOW_LAUNCHES } else { LAUNCHES } {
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

fn command_line(words: &[String], env: &J) -> Command {
    let mut c = Command::new(&words[0]);
    c.args(&words[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    c.envs(env.pairs().iter().map(|(k, v)| (k, v.to_string())));
    c
}

fn command(words: &[String], env: &J, want: i32) -> Result<Measured, String> {
    let began = Instant::now();
    match App::start(words, env)?.finish(began)? {
        None => Err(format!("{} did not end within {} s", words.join(" "), GIVE_UP.as_secs())),
        Some((_, code)) if code != want => Err(format!("{} ended with {code}, not {want}", words.join(" "))),
        Some((m, _)) => Ok(m),
    }
}

fn server(words: &[String], env: &J, path: &str) -> Result<Measured, String> {
    let port = TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map_err(|e| e.to_string())?.port();
    let words: Vec<_> = words.iter().map(|w| w.replace("{port}", &port.to_string())).collect();
    until(&words, env, &format!("no answer on port {port}"), |_| Ok(answers(port, path)))
}

/// Starts an app that keeps running, and ends it when it is ready.
fn until(words: &[String], env: &J, missing: &str, ready: impl Fn(&App) -> Result<bool, String>) -> Result<Measured, String> {
    let began = Instant::now();
    let mut app = App::start(words, env)?;
    loop {
        if ready(&app)? { return Ok(Measured { ms: began.elapsed().as_secs_f64() * 1000.0, mb: app.mb() }); }
        if let Some(how) = app.ended() { return Err(format!("it ended before it was ready ({how})")); }
        if began.elapsed() > GIVE_UP { return Err(format!("{missing} within {} s", GIVE_UP.as_secs())); }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// A page counts as ready when it answers and the answer isn't an error.
fn answers(port: u16, path: &str) -> bool {
    // Windows keeps trying a closed port for 2 seconds, which would count as the app's time.
    let Ok(mut s) = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(50)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = s.write_all(format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").as_bytes());
    let mut head = [0; 12];
    s.read_exact(&mut head).is_ok() && matches!(head[9], b'2' | b'3')
}

/// A file as it is named in appcheck.json, which leaves out the .exe of Windows.
pub fn find(path: &str) -> Option<(File, u64)> {
    [path, &format!("{path}{}", std::env::consts::EXE_SUFFIX)].iter().find_map(|p| {
        let f = File::open(p).ok()?;
        let m = f.metadata().ok().filter(|m| m.is_file())?;
        Some((f, m.len()))
    })
}

/// Whether a program starts on a machine that has nothing but its operating system. Not read whole: Linux counts the
/// memory this process holds toward the programs it starts.
pub fn self_contained(f: &File, path: &str) -> bool {
    let mut head = Vec::new();
    if f.take(65_536).read_to_end(&mut head).is_err() { return false; }
    if head.starts_with(b"MZ") { windows_program(f, &head, path).unwrap_or(false) } else { linux_program(&head) }
}

fn number(b: &[u8], at: usize, len: usize) -> Option<usize> {
    b.get(at..at.checked_add(len)?).map(|s| s.iter().rev().fold(0, |n, x| n << 8 | *x as usize))
}

/// An ELF file that names no loader needs nothing else to start.
fn linux_program(b: &[u8]) -> bool {
    if !b.starts_with(b"\x7fELF\x02\x01") { return false; }
    let (Some(table), Some(size), Some(count)) = (number(b, 32, 8), number(b, 54, 2), number(b, 56, 2)) else { return false };
    const INTERP: usize = 3;
    (0..count).all(|i| number(b, table + i * size, 4).is_some_and(|kind| kind != INTERP))
}

/// A PE file needs nothing else when every DLL it names is part of Windows, and it is no .NET program without its .NET.
fn windows_program(f: &File, head: &[u8], path: &str) -> Option<bool> {
    let pe = number(head, 0x3c, 4)?;
    if head.get(pe..pe + 4)? != b"PE\0\0" { return None; }
    let (sections, options) = (number(head, pe + 6, 2)?, pe + 24);
    let folders = options + if number(head, options, 2)? == 0x20b { 112 } else { 96 };
    let table = options + number(head, pe + 20, 2)?;
    let address = |folder: usize| if folder < number(head, folders - 4, 4)? { number(head, folders + folder * 8, 4) } else { Some(0) };
    // Addresses are those in memory. The section that holds one says where it is in the file.
    let read = |address: usize| (0..sections).find_map(|i| {
        let at = table + i * 40;
        let inside = address.checked_sub(number(head, at + 12, 4)?)?;
        if inside >= number(head, at + 16, 4)? { return None; }
        let mut b = Vec::new();
        (&*f).seek(SeekFrom::Start((number(head, at + 20, 4)? + inside) as u64)).ok()?;
        f.take(64).read_to_end(&mut b).ok()?;
        Some(b)
    });
    const DOTNET: usize = 14;
    if address(DOTNET)? != 0 || Path::new(path).with_extension("runtimeconfig.json").exists() { return Some(false); }
    for (folder, size, name) in [(1, 20, 12), (13, 32, 4)] { // DLLs loaded at the start, and those loaded when first used
        let mut at = address(folder)?;
        while at != 0 {
            let dll = number(&read(at)?, name, 4)?;
            if dll == 0 { break; }
            let dll = read(dll)?;
            if !part_of_windows(&String::from_utf8_lossy(dll.split(|b| *b == 0).next()?).to_lowercase()) { return Some(false); }
            at += size;
        }
    }
    Some(true)
}

fn part_of_windows(dll: &str) -> bool {
    // Microsoft's C++ libraries: many machines have them in the system folder, and a new one does not.
    if ["vcruntime", "msvcp1", "msvcr1", "concrt", "vcomp", "mfc"].iter().any(|p| dll.starts_with(p)) { return false; }
    // Windows resolves api-ms-… and ext-ms-… names itself. Away from Windows there is no folder to look in.
    dll.starts_with("api-ms-") || dll.starts_with("ext-ms-") || !cfg!(windows) || std::env::var_os("SystemRoot").is_some_and(|r| Path::new(&r).join("System32").join(dll).exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One at a time, as the tool itself does: on Linux there is one group to end.
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    fn words(w: &[&str]) -> Vec<String> { w.iter().map(|w| w.to_string()).collect() }
    fn run(w: &[&str], want: i32) -> Result<Measured, String> { let _turn = TURN.lock(); command(&words(w), &crate::json::parse(r#"{"CODE":3}"#).unwrap(), want) }
    #[cfg(unix)]
    fn shell(line: &str, want: i32) -> Result<Measured, String> { run(&["sh", "-c", line], want) }
    #[cfg(windows)]
    fn shell(line: &str, want: i32) -> Result<Measured, String> { run(&["cmd", "/d", "/c", line], want) }
    const WAIT: [&str; 2] = if cfg!(windows) { ["ping -n 2 127.0.0.1", "ping -n 60 127.0.0.1"] } else { ["sleep 1", "sleep 60"] };

    #[test]
    fn times_a_command_and_checks_how_it_ended() {
        let m = shell(WAIT[0], 0).unwrap();
        assert!(m.ms >= 900.0 && m.ms < 1900.0 && m.mb > 0.1, "{} {}", m.ms, m.mb);
        assert!(shell("exit 3", 3).is_ok());
        assert!(shell("exit 3", 0).is_err());
        assert!(shell(if cfg!(windows) { "exit %CODE%" } else { "exit $CODE" }, 3).is_ok());
        assert!(run(&["/no/such"], 0).is_err());
        assert!(shell(WAIT[1], 0).err().unwrap().contains("did not end"));
        #[cfg(unix)]
        assert!(shell("kill -9 $$", 137).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn nothing_it_started_stays() {
        let mark = format!("3{}", std::process::id());
        shell(&format!("sleep {mark} & exit 0"), 0).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let left = std::fs::read_dir("/proc").unwrap().flatten().filter_map(|p| std::fs::read(p.path().join("cmdline")).ok());
        assert_eq!(left.filter(|c| c.starts_with(format!("sleep\0{mark}").as_bytes())).count(), 0);
    }

    #[cfg(windows)]
    #[test]
    fn nothing_it_started_stays() {
        let mark = format!("127.0.{}.{}", std::process::id() / 4 % 250, std::process::id() / 1000 % 250);
        shell(&format!("start /b ping -n 60 {mark} & exit 0"), 0).unwrap();
        let all = Command::new("powershell").args(["-NoProfile", "-Command", "(Get-CimInstance Win32_Process -Filter \"Name='ping.exe'\").CommandLine"]).output().unwrap();
        assert!(all.status.success() && !String::from_utf8_lossy(&all.stdout).contains(&mark));
    }

    #[test]
    fn a_server_is_ready_when_it_answers() {
        let _turn = TURN.lock();
        let me = std::env::current_exe().unwrap();
        let w = words(&[me.to_str().unwrap(), "--exact", "measure::tests::serve", "--ignored", "--nocapture", "--skip", "{port}"]);
        let m = server(&w, &J::Null, "/").unwrap();
        assert!(m.ms >= 300.0 && m.ms < 900.0 && m.mb > 0.1, "{} {}", m.ms, m.mb);
    }

    #[test]
    #[ignore = "started by the test above"]
    fn serve() {
        std::thread::sleep(Duration::from_millis(300));
        let l = TcpListener::bind(("127.0.0.1", std::env::args().next_back().unwrap().parse().unwrap())).unwrap();
        for s in l.incoming() {
            let mut s = s.unwrap();
            let _ = s.read(&mut [0; 512]);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\n\r\n");
        }
    }

    #[test]
    fn the_95th_percentile_of_20_is_the_19th() {
        assert_eq!(percentile(&mut (1..=20).rev().map(f64::from).collect::<Vec<_>>()), 19.0);
        assert_eq!(percentile(&mut [1.0, 5.0, 2.0]), 5.0);
    }

    fn alone(path: &str) -> bool { self_contained(&File::open(path).unwrap(), path) }

    #[test]
    fn this_file_is_self_contained_and_a_script_is_not() {
        assert!(alone(std::env::current_exe().unwrap().to_str().unwrap()));
        assert!(!alone("build.sh"));
        assert!(!linux_program(b"\x7fELF\x02\x01"));
        #[cfg(unix)]
        assert!(!alone("/usr/bin/env"));
        #[cfg(windows)]
        assert!(alone(r"C:\Windows\System32\cmd.exe") && !alone(r"C:\Windows\Microsoft.NET\Framework64\v4.0.30319\MSBuild.exe"));
        assert!(part_of_windows("api-ms-win-crt-heap-l1-1-0.dll") && !part_of_windows("vcruntime140.dll"));
    }
}

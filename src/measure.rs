//! Starts an app again and again, and takes the time that counts of all its starts and the most memory it held.
use crate::json::J;
use std::fs::File;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[cfg_attr(unix, path = "measure/unix.rs")]
#[cfg_attr(windows, path = "measure/windows.rs")]
mod system;
use system::App;
pub use system::self_contained;

const LAUNCHES: usize = 20;
/// A server or a window starts slower, so it is started fewer times.
const SLOW_LAUNCHES: usize = 5;
/// How long an app that waits in the background needs to show its window depends on luck: a click just before the screen's
/// next picture is seen up to 17 ms sooner than one just after it. So it is started more often, and the middle one counts, or half
/// of what nine in ten keep to, if that is more: an app that is often much slower doesn't pass.
/// The starts are spread evenly over those 17 ms: closing a window keeps step with the screen, and so would they.
const REVEALS: usize = 21;
/// A busy machine can spoil a round, and a slow app can't get lucky in one: the best round counts.
const ROUNDS: usize = 3;
const GIVE_UP: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 30 });

const NO_WINDOW: &str = "no window on the screen with something in it";

pub struct Measured { pub ms: f64, pub mb: f64 }

pub fn check(c: &J) -> Result<Measured, String> {
    let name = c.get("name");
    let list = |key: &str| c.get(key).items().iter().map(J::to_string).collect::<Vec<String>>();
    let (words, resident) = (list("run"), list("resident"));
    let max = c.get("maxMs").num().unwrap_or(0.0);
    let (ready, window) = (c.get("ready").str(), c.get("window"));
    if cfg!(unix) && window.truthy() { return Err(format!("{name}: only Windows can measure a window so far")); }
    let fail = |e: String| format!("{name}: {e}");
    let mut waiting = if resident.is_empty() { None } else { Some(App::start(&resident, c.get("env"), GIVE_UP * 20).map_err(fail)?) };
    if let Some(app) = &waiting { app.settle(); }
    let mut once = || match ready {
        _ if waiting.is_some() => reveal(waiting.as_mut().unwrap(), &words, c.get("env"), window),
        Some(path) => server(&words, c.get("env"), path),
        None if window.truthy() => until(&words, c.get("env"), NO_WINDOW, |app, began| app.shows(window, began)),
        None => command(&words, c.get("env"), c.get("exit").num().unwrap_or(0.0) as i32),
    };
    let launches = match (ready.is_some() || window.truthy(), resident.is_empty()) {
        (false, _) => LAUNCHES,
        (true, true) => SLOW_LAUNCHES,
        (true, false) => REVEALS,
    };
    once().map_err(fail)?; // the first start fills the disk cache
    let mut best = Measured { ms: f64::INFINITY, mb: 0.0 };
    for _ in 0..ROUNDS {
        let mut all = Vec::new();
        for i in 0..launches {
            // Windows is still busy with the window that just closed. A click comes at a quiet moment.
            if window.truthy() { std::thread::sleep(Duration::from_micros(300_000 + i as u64 * 16_667 / launches as u64)); }
            let m = once().map_err(fail)?;
            all.push(m.ms);
            best.mb = best.mb.max(m.mb);
        }
        best.ms = best.ms.min(if resident.is_empty() { percentile(&mut all, 95) } else { percentile(&mut all, 50).max(percentile(&mut all, 90) / 2.0) });
        if best.ms <= max { break; }
    }
    Ok(best)
}

fn percentile(all: &mut [f64], percent: usize) -> f64 {
    all.sort_by(f64::total_cmp);
    all[(all.len() * percent).div_ceil(100) - 1]
}

fn command_line(words: &[String], env: &J) -> Command {
    let mut c = Command::new(&words[0]);
    c.args(&words[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    c.envs(env.pairs().iter().map(|(k, v)| (k, v.to_string())));
    c
}

fn command(words: &[String], env: &J, want: i32) -> Result<Measured, String> {
    let began = Instant::now();
    match App::start(words, env, GIVE_UP)?.finish(began)? {
        None => Err(format!("{} did not end within {} s", words.join(" "), GIVE_UP.as_secs())),
        Some((_, code)) if code != want => Err(format!("{} ended with {code}, not {want}", words.join(" "))),
        Some((m, _)) => Ok(m),
    }
}

fn server(words: &[String], env: &J, path: &str) -> Result<Measured, String> {
    let port = TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map_err(|e| e.to_string())?.port();
    let words: Vec<_> = words.iter().map(|w| w.replace("{port}", &port.to_string())).collect();
    until(&words, env, &format!("no answer on port {port}"), |_, _| Ok(answers(port, path).then(Instant::now)))
}

/// A start of an app that already waits in the background: `app` shows its window, and closing that leaves `app` running.
fn reveal(app: &mut App, words: &[String], env: &J, window: &J) -> Result<Measured, String> {
    if !app.windows().is_empty() { return Err("its window is on the screen before the click".into()); }
    let began = Instant::now();
    let _start = App::start(words, env, GIVE_UP)?;
    loop {
        if let Some(since) = app.shows(window, began)? {
            app.close()?;
            return Ok(Measured { ms: (since - began).as_secs_f64() * 1000.0, mb: app.mb() });
        }
        if let Some(how) = app.ended() { return Err(format!("the app in the background ended ({how})")); }
        if began.elapsed() > GIVE_UP { return Err(format!("{NO_WINDOW} within {} s", GIVE_UP.as_secs())); }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Starts an app that keeps running, and ends it when it is ready.
fn until(words: &[String], env: &J, missing: &str, ready: impl Fn(&App, Instant) -> Result<Option<Instant>, String>) -> Result<Measured, String> {
    let began = Instant::now();
    let mut app = App::start(words, env, GIVE_UP)?;
    loop {
        if let Some(since) = ready(&app, began)? { return Ok(Measured { ms: (since - began).as_secs_f64() * 1000.0, mb: app.mb() }); }
        if began.elapsed() > GIVE_UP { return Err(format!("{missing} within {} s", GIVE_UP.as_secs())); }
        if let Some(how) = app.ended() { return Err(format!("it ended before it was ready ({how})")); }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// A page counts as ready when it answers and the answer isn't an error.
fn answers(port: u16, path: &str) -> bool {
    // Windows keeps trying a closed port for 2 seconds, which would count as the app's time.
    let Ok(mut s) = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(10)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = s.write_all(format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").as_bytes());
    let mut head = [0; 12];
    s.read_exact(&mut head).is_ok() && matches!(head[9], b'2' | b'3')
}

/// A file as it is named in appcheck.json, where a program's name needs no .exe. That one is started, so it comes first.
pub fn find(path: &str) -> Option<(File, u64)> {
    [&format!("{path}{}", std::env::consts::EXE_SUFFIX), path].iter().find_map(|p| {
        let f = File::open(p).ok()?;
        let m = f.metadata().ok().filter(|m| m.is_file())?;
        Some((f, m.len()))
    })
}

/// The number in `len` bytes, lowest first, as program files hold them.
fn number(b: &[u8], at: usize, len: usize) -> Option<usize> {
    b.get(at..at.checked_add(len)?).map(|s| s.iter().rev().fold(0, |n, x| n << 8 | *x as usize))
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
    fn the_95th_percentile_of_20_is_the_19th_and_the_50th_is_the_middle() {
        assert_eq!(percentile(&mut (1..=20).rev().map(f64::from).collect::<Vec<_>>(), 95), 19.0);
        assert_eq!(percentile(&mut [1.0, 5.0, 2.0], 95), 5.0);
        assert_eq!(percentile(&mut [1.0, 5.0, 2.0], 50), 2.0);
    }

    #[test]
    fn this_file_is_self_contained_and_a_script_is_not() {
        let alone = |path: &str| self_contained(File::open(path).unwrap());
        assert!(alone(std::env::current_exe().unwrap().to_str().unwrap()));
        assert!(!alone("build.sh"));
        #[cfg(unix)]
        assert!(!alone("/usr/bin/env"));
        #[cfg(windows)]
        assert!(alone(r"C:\Windows\System32\cmd.exe") && !alone(r"C:\Windows\Microsoft.NET\Framework64\v4.0.30319\MSBuild.exe"));
    }
}

//! appcheck: measures an app against its limits, and refuses looser ones. See STANDARD.md.
mod json;
mod measure;
mod repos;

use json::{J, parse};
use std::path::Path;
use std::process::{Command, Stdio, exit};

const FILE: &str = "appcheck.json";
const AGENTS: &str = include_str!("../templates/agents.md");
const MARK: &str = "<!-- app-standard:start -->";
const USAGE: &str = "\
Usage:
  appcheck [--base <ref>]   Measure this app against appcheck.json. Fails over a limit, or when a limit is looser
                            than on the base (default: the base CI names, else origin/main)
  appcheck record           Measure it, and tighten the limits to today's numbers plus a quarter (never below 30 ms)
  appcheck init <kind>      Add the standard to this repository. Kinds: cli, desktop, web, service
  appcheck repos            Every GitHub repository you own, and which ones follow the standard (needs gh). Fails when one
                            started since January 1, 2027 doesn't

appcheck.json:
  {\"kind\": \"cli\",
   \"checks\": [{\"name\": \"help\", \"run\": [\"bin/app\", \"--help\"], \"maxMs\": 30, \"maxMb\": 10},
              {\"name\": \"server\", \"run\": [\"bin/server\", \"--port\", \"{port}\"], \"ready\": \"/\", \"maxMs\": 1000, \"maxMb\": 50}],
   \"files\": [{\"path\": \"bin/app\", \"maxMb\": 5, \"selfContained\": true}]}
  window: true when the app is ready once a window shows something and answers (Windows only). A text instead of true names
  the window by its title or class, or a part inside it by its class.
  resident: with window, the command that leaves the app waiting in the background. Each start then only has to show its window.
    Another check must measure the very first start.
  env: variables to set, {\"NAME\": \"value\"}. exit: the code a passing command ends with (default 0). over: why a limit is above the standard's.
";

type Res<T> = Result<T, String>;

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = argv.iter().map(String::as_str).collect();
    let done = match words.as_slice() {
        [] => check(None),
        ["--base", base] => check(Some(base)),
        ["record"] => record(),
        ["init", kind] => init(kind),
        ["repos"] => repos::list(),
        ["--help" | "-h" | "help"] => { print!("{USAGE}"); Ok(true) }
        _ => { eprint!("{USAGE}"); exit(2) }
    };
    match done {
        Ok(true) => {}
        Ok(false) => exit(1),
        Err(e) => { eprintln!("appcheck: {e}"); exit(2) }
    }
}

pub fn git(args: &[&str]) -> Option<String> {
    let r = Command::new("git").args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    r.status.success().then(|| String::from_utf8_lossy(&r.stdout).into_owned())
}

/// What the standard allows an app of this kind at launch, in ms.
fn standard_ms(kind: &str) -> Res<f64> {
    match kind { "cli" | "desktop" => Ok(30.0), "web" | "service" => Ok(1000.0), _ => Err(format!("{FILE}: kind is cli, desktop, web or service, not {kind}")) }
}

fn load() -> Res<J> {
    let t = std::fs::read_to_string(FILE).map_err(|e| format!("{FILE}: {e}. Start with: appcheck init <kind>"))?;
    let j = parse(&t).ok_or(format!("{FILE} is not JSON"))?;
    standard_ms(&j.get("kind").to_string())?;
    if j.get("checks").items().is_empty() { return Err(format!("{FILE} has no checks")); }
    let mut names: Vec<_> = j.get("checks").items().iter().map(|c| c.get("name").to_string()).collect();
    names.sort();
    if names.windows(2).any(|w| w[0] == w[1]) { return Err(format!("{FILE}: two checks have the same name")); }
    for c in j.get("checks").items() {
        for key in ["maxMs", "maxMb"] {
            if c.get(key).num().is_none_or(|n| n <= 0.0) { return Err(format!("{FILE}: check {} needs {key}", c.get("name"))); }
        }
        let window = c.get("window");
        if !window.none() && (*window != J::Bool(true) && window.str().is_none_or(str::is_empty) || !c.get("ready").none()) {
            return Err(format!("{FILE}: check {}: window is true or a text, and not together with ready", c.get("name")));
        }
        if !c.get("resident").none() && (c.get("resident").items().is_empty() || window.none()) {
            return Err(format!("{FILE}: check {}: resident is a list of words, and needs window", c.get("name")));
        }
        if c.get("run").items().is_empty() || c.get("run").items().iter().any(|a| a.str().is_none()) { return Err(format!("{FILE}: check {} needs run, a list of words", c.get("name"))); }
    }
    let windows = || j.get("checks").items().iter().filter(|c| !c.get("window").none());
    if windows().count() > 0 && windows().all(|c| !c.get("resident").none()) {
        return Err(format!("{FILE}: a check with resident needs another one with window, for the very first start"));
    }
    for f in j.get("files").items() {
        if f.get("path").str().is_none() || f.get("maxMb").num().is_none_or(|n| n <= 0.0) { return Err(format!("{FILE}: each of files needs path and maxMb")); }
    }
    Ok(j)
}

fn check(base: Option<&str>) -> Res<bool> {
    let j = load()?;
    let mut bad = rules(&j)?;
    bad.extend(files(&j));
    bad.extend(loosened(&j, base)?);
    bad.extend(electron());
    for c in j.get("checks").items() {
        let m = measure::check(c)?;
        let (ms, mb) = (limit(c, "maxMs"), limit(c, "maxMb"));
        let ok = m.ms <= ms && m.mb <= mb;
        println!("{} {}: {:.1} ms of {ms}, {:.1} MB of {mb}", if ok { "ok  " } else { "OVER" }, c.get("name"), m.ms, m.mb);
        if !ok { bad.push(format!("{} is over its limit", c.get("name"))); }
    }
    for b in &bad { println!("FAIL {b}"); }
    println!("{}", if bad.is_empty() { "appcheck: passed" } else { "appcheck: failed. Make the app faster or smaller; don't loosen the limits." });
    Ok(bad.is_empty())
}

fn limit(c: &J, key: &str) -> f64 { c.get(key).num().unwrap_or(0.0) }

/// Limits above the standard need their reason written down.
fn rules(j: &J) -> Res<Vec<String>> {
    let most = standard_ms(&j.get("kind").to_string())?;
    let mut bad = Vec::new();
    for c in j.get("checks").items().iter().filter(|c| limit(c, "maxMs") > most) {
        match c.get("over").str().filter(|o| !o.trim().is_empty()) {
            Some(why) => println!("note {}: {} ms is above the standard's {most} ms: {why}", c.get("name"), limit(c, "maxMs")),
            None => bad.push(format!("{}: maxMs {} is above the standard's {most}. Lower it, or say why in \"over\"", c.get("name"), limit(c, "maxMs"))),
        }
    }
    Ok(bad)
}

fn files(j: &J) -> Vec<String> {
    let mut bad = Vec::new();
    for f in j.get("files").items() {
        let path = f.get("path").to_string();
        let Some((file, size)) = measure::find(&path) else { bad.push(format!("{path} is missing")); continue };
        let mb = size as f64 / 1_048_576.0;
        let max = limit(f, "maxMb");
        let alone = !f.get("selfContained").truthy() || measure::self_contained(file);
        println!("{} {path}: {mb:.1} MB of {max}{}", if mb <= max && alone { "ok  " } else { "OVER" }, if alone { "" } else { ", and it needs other files to start" });
        if mb > max { bad.push(format!("{path} is over its size limit")); }
        if !alone { bad.push(format!("{path} is not self-contained")); }
    }
    bad
}

/// What is looser than on the base: a check or file dropped or changed, or a higher limit.
fn loosened(j: &J, base: Option<&str>) -> Res<Vec<String>> {
    let set = |name: &str| std::env::var(name).ok().filter(|b| !b.is_empty());
    // Fleet CI names the commit a pull request goes into, and GitHub its branch.
    let named = base.map(String::from).or_else(|| set("APPCHECK_BASE")).or_else(|| set("FLEET_CI_BASE_SHA")).or_else(|| set("GITHUB_BASE_REF").map(|b| format!("origin/{b}")));
    let base = named.clone().unwrap_or("origin/main".into());
    if git(&["rev-parse", "--verify", "--quiet", &format!("{base}^{{commit}}")]).is_none() {
        // A base that was asked for and can't be read must not pass as "nothing got looser".
        if named.is_some() { return Err(format!("no commit {base} to compare the limits with")); }
        println!("note no {base} here, so the limits are not compared with earlier ones");
        return Ok(Vec::new());
    }
    if git(&["ls-tree", "--name-only", &base, "--", FILE]).ok_or(format!("cannot read {base}"))?.trim().is_empty() {
        println!("note {base} has no {FILE} yet");
        return Ok(Vec::new());
    }
    let before = git(&["show", &format!("{base}:./{FILE}")]).ok_or(format!("cannot read {FILE} on {base}"))?;
    let before = parse(&before).ok_or(format!("{FILE} on {base} is not JSON"))?;
    Ok(looser(&before, j))
}

fn looser(before: &J, now: &J) -> Vec<String> {
    let mut bad = Vec::new();
    if before.get("kind") != now.get("kind") { bad.push("kind changed".into()); }
    for (list, id, same) in [("checks", "name", &["run", "env", "exit", "ready", "window", "resident"][..]), ("files", "path", &["selfContained"][..])] {
        for b in before.get(list).items() {
            let what = b.get(id);
            let Some(n) = now.get(list).items().iter().find(|n| n.get(id) == what) else { bad.push(format!("{what} was removed")); continue };
            bad.extend(same.iter().filter(|k| b.get(k) != n.get(k)).map(|k| format!("{what}: {k} changed, so it no longer measures the same")));
            for key in ["maxMs", "maxMb"] {
                let Some(old) = b.get(key).num() else { continue };
                if n.get(key).num().is_none_or(|new| new > old) { bad.push(format!("{what}: {key} went up from {old} to {}", n.get(key))); }
            }
        }
    }
    bad
}

fn electron() -> Option<String> {
    let files = git(&["ls-files", "package.json", "*/package.json"])?;
    let uses = |p: &&str| std::fs::read_to_string(p).ok().and_then(|t| parse(&t)).is_some_and(|j| ["dependencies", "devDependencies"].iter().any(|k| !j.get(k).get("electron").none()));
    files.lines().find(uses).map(|p| format!("{p} uses Electron, which the standard does not allow"))
}

fn set(o: &mut J, key: &str, v: J) {
    if let J::Obj(o) = o {
        match o.iter_mut().find(|(k, _)| k == key) { Some(e) => e.1 = v, None => o.push((key.into(), v)) }
    }
}

/// Below this, the machine's own noise is larger than what an app gains or loses, and nobody can feel it.
const INSTANT: f64 = 30.0;

/// Never raises a limit that holds already. A first limit for an app over the standard says so in `over`.
fn record() -> Res<bool> {
    let mut j = load()?;
    let most = standard_ms(&j.get("kind").to_string())?;
    let first = git(&["show", &format!("HEAD:./{FILE}")]).is_none();
    let mut checks = j.get("checks").items().to_vec();
    for c in &mut checks {
        let m = measure::check(c)?;
        for (key, n, least) in [("maxMs", m.ms, INSTANT), ("maxMb", m.mb, 1.0)] {
            let (old, new) = (limit(c, key), (n * 1.25).ceil().max(least));
            if new < old || first { set(c, key, J::from(new)); }
        }
        if first && limit(c, "maxMs") > most { set(c, "over", J::from(format!("where this app stood when it joined the standard: {:.0} ms", m.ms))); }
        println!("{}: {:.1} ms, {:.1} MB. Limits: {} ms, {} MB", c.get("name"), m.ms, m.mb, c.get("maxMs"), c.get("maxMb"));
    }
    set(&mut j, "checks", J::Arr(checks));
    let mut files = j.get("files").items().to_vec();
    for f in &mut files {
        let path = f.get("path").to_string();
        let mb = measure::find(&path).ok_or(format!("{path} is missing"))?.1 as f64 / 1_048_576.0;
        let new = (mb * 1.25).ceil().max(1.0);
        if new < limit(f, "maxMb") || first { set(f, "maxMb", J::from(new)); }
        println!("{path}: {mb:.1} MB. Limit: {} MB", f.get("maxMb"));
    }
    if !files.is_empty() { set(&mut j, "files", J::Arr(files)); }
    std::fs::write(FILE, j.write(true) + "\n").map_err(|e| format!("{FILE}: {e}"))?;
    Ok(true)
}

fn init(kind: &str) -> Res<bool> {
    let ms = standard_ms(kind)?;
    let Some(root) = git(&["rev-parse", "--show-toplevel"]) else { return Err("run this inside a git repository".into()) };
    std::env::set_current_dir(root.trim()).map_err(|e| e.to_string())?;
    // Claude reads CLAUDE.md and most others read AGENTS.md. The rules go in one, and the other points at it.
    let claude = std::fs::read_to_string("CLAUDE.md").ok();
    let agents = std::fs::read_to_string("AGENTS.md").ok();
    if [&claude, &agents].iter().any(|t| t.as_ref().is_some_and(|t| t.contains(MARK))) {
        println!("The rules are already here.");
    } else {
        let old = agents.unwrap_or_default();
        let text = if old.trim().is_empty() { AGENTS.to_string() } else { format!("{}\n\n{AGENTS}", old.trim_end()) };
        write("AGENTS.md", &text)?;
        match claude {
            None => write("CLAUDE.md", "@AGENTS.md\n")?,
            Some(t) if !t.contains("@AGENTS.md") && !Path::new("CLAUDE.md").is_symlink() => write("CLAUDE.md", &format!("{}\n\n@AGENTS.md\n", t.trim_end()))?,
            Some(_) => {}
        }
    }
    if Path::new(FILE).exists() {
        println!("{FILE} is already here.");
    } else {
        let (run, more) = match kind {
            "web" | "service" => (r#""bin/app", "--port", "{port}""#, r#", "ready": "/""#),
            "desktop" if cfg!(windows) => (r#""bin/app""#, r#", "resident": ["bin/app", "--background"], "window": true"#),
            _ => (r#""bin/app", "--help""#, ""),
        };
        let first = if more.contains("resident") { ",\n    { \"name\": \"the very first start\", \"run\": [\"bin/app\"], \"window\": true, \"maxMs\": 150, \"maxMb\": 50, \"over\": \"Windows needs 50 ms or more for any new window\" }" } else { "" };
        write(FILE, &format!("{{\n  \"kind\": \"{kind}\",\n  \"checks\": [\n    {{ \"name\": \"start\", \"run\": [{run}]{more}, \"maxMs\": {ms}, \"maxMb\": 50 }}{first}\n  ]\n}}\n"))?;
        println!("Next: put this app's real command in {FILE}.");
    }
    Ok(true)
}

fn write(path: &str, text: &str) -> Res<()> {
    std::fs::write(path, text).map_err(|e| format!("{path}: {e}"))?;
    println!("wrote {path}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_looser_limits_are_refused() {
        let j = |t: &str| parse(t).unwrap();
        let before = j(r#"{"kind":"cli","checks":[{"name":"a","run":["x"],"maxMs":30,"maxMb":5}],"files":[{"path":"x","maxMb":1,"selfContained":true}]}"#);
        assert!(looser(&before, &before).is_empty());
        let tighter = j(r#"{"kind":"cli","checks":[{"name":"b","run":["y"],"maxMs":30,"maxMb":5},{"name":"a","run":["x"],"maxMs":9,"maxMb":5}],"files":[{"path":"x","maxMb":0.5,"selfContained":true}]}"#);
        assert!(looser(&before, &tighter).is_empty());
        let loose = j(r#"{"kind":"web","checks":[{"name":"a","run":["y"],"maxMs":31}],"files":[]}"#);
        assert_eq!(looser(&before, &loose).len(), 5, "{:?}", looser(&before, &loose));
    }

    #[test]
    fn a_limit_above_the_standard_needs_a_reason() {
        let j = |over: &str| parse(&format!(r#"{{"kind":"cli","checks":[{{"name":"a","maxMs":31{over}}}]}}"#)).unwrap();
        assert_eq!(rules(&j("")).unwrap().len(), 1);
        assert_eq!(rules(&j(r#","over":" ""#)).unwrap().len(), 1);
        assert!(rules(&j(r#","over":"old""#)).unwrap().is_empty());
        assert!(rules(&parse(r#"{"kind":"game"}"#).unwrap()).is_err());
    }
}

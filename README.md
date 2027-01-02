# App standard

How every app of mine is built, and the tool that checks it.

- [STANDARD.md](STANDARD.md): the rules.
- `appcheck`: measures how long an app takes to start, how much memory it holds and how big it is. It fails when the app is over its limits, or when someone loosened them. Run `appcheck --help`.
- [examples/instant-window](examples/instant-window/main.rs): a small Windows app whose window is there within 30 ms of a click. Copy it to start a desktop app.
- [skill/app-standard](skill/app-standard/SKILL.md): tells an agent how to apply the rules.
- [templates/global.md](templates/global.md): the text for an agent's personal instructions.

## Build

`./build.sh` makes `bin/appcheck`, one file for 64-bit Linux. It needs Rust with the `x86_64-unknown-linux-musl` target and nothing else. In Git Bash on Windows it makes `bin/appcheck.exe`, with Rust for `x86_64-pc-windows-msvc`, and `bin/instant-window.exe` from the example. `./build.sh test` runs the tests.

## Set up a machine

Add the text of `templates/global.md` to the personal instructions of each agent there: `~/.claude/CLAUDE.md` for Claude Code, `~/.codex/AGENTS.md` for Codex. Copy `skill/app-standard` to `~/.claude/skills/`.

## What keeps a project on the standard

1. An agent's personal instructions, on each machine that has them.
2. `AGENTS.md` in the repository, which goes wherever the repository goes.
3. `appcheck` as a required check, which no agent or person can skip by accident.
4. `appcheck repos`, which lists every repository and what it lacks. It fails when one that was started after the standard lacks the rules or the limits, so it can run every day. Give a repository without an app the GitHub topic `no-app`.

## Use it in CI

Each [release](https://github.com/abobneil/app-standard/releases) holds the built file. Pin its checksum:

```sh
curl -fsSLo appcheck https://github.com/abobneil/app-standard/releases/download/v0.6.0/appcheck
echo "0b292450ec59aeff470dab08c76d0be4dffcdcbf4dbba2fc7614c8d1f037eefd  appcheck" | sha256sum --check && chmod +x appcheck
./appcheck --base origin/main
```

On Windows, in PowerShell:

```powershell
$ErrorActionPreference = 'Stop'
Invoke-WebRequest https://github.com/abobneil/app-standard/releases/download/v0.6.0/appcheck.exe -OutFile appcheck.exe
if ((Get-FileHash appcheck.exe).Hash -ne '9b5d21c293409a4d354cff49f75dff2f5b21612c4cd5b3eec7a0943e47ed305d') { throw 'appcheck.exe is not the released file.' }
.\appcheck.exe --base origin/main
if ($LASTEXITCODE) { exit $LASTEXITCODE }
```

The checkout needs the base commit, because `appcheck` compares the limits with it.

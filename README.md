# App standard

How every app of mine is built, and the tool that checks it.

- [STANDARD.md](STANDARD.md): the rules.
- `appcheck`: measures how long an app takes to start, how much memory it holds and how big it is. It fails when the app is over its limits, or when someone loosened them. Run `appcheck --help`.
- [skill/app-standard](skill/app-standard/SKILL.md): tells an agent how to apply the rules.
- [templates/global.md](templates/global.md): the text for an agent's personal instructions.

## Build

`./build.sh` makes `bin/appcheck`, one file for 64-bit Linux. It needs Rust with the `x86_64-unknown-linux-musl` target and nothing else. `./build.sh test` runs the tests.

## Set up a machine

Add the text of `templates/global.md` to the personal instructions of each agent there: `~/.claude/CLAUDE.md` for Claude Code, `~/.codex/AGENTS.md` for Codex. Copy `skill/app-standard` to `~/.claude/skills/`.

## What keeps a project on the standard

1. An agent's personal instructions, on each machine that has them.
2. `AGENTS.md` in the repository, which goes wherever the repository goes.
3. `appcheck` as a required check, which no agent or person can skip by accident.
4. `appcheck repos`, which lists the repositories that have neither. It fails when one of them was started after the standard, so it can run every day.

## Use it in CI

Each [release](https://github.com/abobneil/app-standard/releases) holds the built file. Pin its checksum:

```sh
curl -fsSLo appcheck https://github.com/abobneil/app-standard/releases/download/v0.2.0/appcheck
echo "3827e64cf910cba41c192cd2e9e6bfaa13aceb9488776826c489288e60529c57  appcheck" | sha256sum --check && chmod +x appcheck
./appcheck --base origin/main
```

The checkout needs the base commit, because `appcheck` compares the limits with it.

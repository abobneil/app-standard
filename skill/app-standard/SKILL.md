---
name: app-standard
description: The owner's standard for how every app is built (instant start, one small compiled file, measured limits, an independent speed review) and how to apply it with appcheck. Use before creating any new app, tool, service or repository, before choosing its language or framework, when adding the standard to an existing app, and when appcheck or its CI check fails.
---

# App standard

Read `STANDARD.md` first. On the fleet it is `/BigData/fleet/projects/app-standard/STANDARD.md`. Elsewhere it is https://github.com/abobneil/app-standard/blob/main/STANDARD.md. Follow it, and don't copy its text into projects.

`appcheck` is at `/BigData/fleet/tools/appcheck/bin/appcheck` on the fleet. Elsewhere, clone the repository and run `./build.sh`. It runs on 64-bit Linux. On another system, follow the standard by hand and say in the pull request what was not measured.

## New app

1. Pick the kind (`cli`, `desktop`, `web`, `service`) and the technology from the standard. Something else needs the owner's yes first.
2. Run `appcheck init <kind>` in the repository, before any other code.
3. Put the commands people use most in `appcheck.json`. Build the release version, then run `appcheck`.
4. Run it in CI on every pull request and make it a required check. Fleet CI: add `/BigData/fleet/tools/appcheck/bin/appcheck` after the build in `.fleet/ci.json`. That folder is readable in CI jobs.

## Existing app

Do this when the owner asks for it, or as its own pull request. Run `appcheck init <kind>`, name the real commands, build, run `appcheck record`, and add the CI check. Don't change its technology.

## Every pull request

1. Run `appcheck` on the release build.
2. Have an agent that did not write the change review the diff for speed, needless code and new dependencies. Give it the diff and the standard, not your opinion of them.
3. Fix what both find. After three failed attempts, stop and show the owner the measurements and the choices.

Never raise a limit, drop a check or change what it measures. If a limit is truly wrong, tell the owner why and let them merge it.

What `appcheck` can't measure yet: how fast a window appears, and how fast a click gets a response. For a desktop or web app, measure those by hand and put the numbers in the pull request.

---
name: app-standard
description: The owner's standard for how every app is built (instant start, one small compiled file, measured limits, an independent speed review) and how to apply it with appcheck. Use before creating any new app, tool, service or repository, before choosing its language or framework, when adding the standard to an existing app, and when appcheck or its CI check fails.
---

# App standard

Read `STANDARD.md` first. On the fleet it is `/BigData/fleet/projects/app-standard/STANDARD.md`. Elsewhere it is https://github.com/abobneil/app-standard/blob/main/STANDARD.md. Follow it, and don't copy its text into projects.

`appcheck` is at `/BigData/fleet/tools/appcheck/bin/appcheck` on the fleet. Elsewhere, take `appcheck` (64-bit Linux) or `appcheck.exe` (Windows) from https://github.com/abobneil/app-standard/releases. On another system, follow the standard by hand and say in the pull request what was not measured.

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

## Windows apps

- Give a desktop app a check with `"window": "<title of its main window>"`, so it is measured until that window shows something and answers. `true` takes any window, and then a splash screen or the app's own error message counts too.
- To reach 30 ms, wait in the background: `examples/instant-window/main.rs` in the app-standard repository is a whole app that does it, to copy. At sign-in it makes its window, draws it and keeps it cloaked (`DwmSetWindowAttribute` with `DWMWA_CLOAK`). A click starts a second copy that only says "show it" and ends. Closing the window cloaks it again. Cloak it, don't hide it: a hidden window takes about twice as long to come back. Raise it above the others without the keyboard (`SetWindowPos`), then uncloak it, and take the keyboard 20 ms later.
- An app that doesn't wait in the background yet can't have the check with `resident`. `appcheck init desktop` writes one on Windows: take it out of an existing app's `appcheck.json` until the owner wants the app changed.
- Measure on a screen at 100%. Elsewhere the time comes out too long.
- Measure both. One check has `"resident": ["bin/app.exe", "--background"]`, the command that leaves the app waiting, and the 30 ms limit. Another has no `resident`, for the very first start, with its reason in `over`.
- An app that waits all day costs memory all day. Say in the pull request how much, and give the user a way to quit it and to turn the start at sign-in off.
- An existing app that is changed this way behaves differently: it starts at sign-in and stays after its window is closed. Ask the owner first.
- If the real content comes later, such as a web page inside the window, or the app draws its own title bar, add a second check that names the part with the content by its window class. WPF's class names change with every start, so use titles there.
- It needs a signed-in desktop. Fleet's Windows machines and GitHub's have one.
- It starts the real app and ends it by force, up to 64 times for each check. Run it in a test machine, not where the owner's own copy and data are.
- Know the machine's own floor before you judge a number. With nothing to do at all, a command takes about 10 ms on GitHub's Windows machine and 20 to 30 ms on Fleet's, and a new window 60 to 100 ms on both. A click on a waiting app takes 24 to 30 ms on GitHub's and about 37 on Fleet's, so judge that one on GitHub's. When an app is over the standard's limit only because of that, say so in `over`.
- `selfContained` can't see inside a .NET single file. Publish with `IncludeNativeLibrariesForSelfExtract`, or it may still need DLLs beside it.
- Memory on Windows is what all of the app's processes asked for together. Don't compare it with a number from Linux.

What `appcheck` can't measure yet: how fast a window appears on Linux, and how fast a click gets a response anywhere. Measure those by hand and put the numbers in the pull request.

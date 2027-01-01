<!-- app-standard:start -->
## How every app is built

- Every app I build, or have you build, follows my standard, in any project and on any machine: https://github.com/abobneil/app-standard/blob/main/STANDARD.md. On the fleet it is `/BigData/fleet/projects/app-standard/STANDARD.md`, with the `app-standard` skill.
- **New app, tool, service or repository:** read the standard before you choose a language or write code, then run `appcheck init <kind>` first.
- **The short version:** it starts within 30 ms (web apps within 1 s) and every action shows a response at once. New tools and desktop apps are compiled into one file with nothing to install first. No Electron. New dependencies need a reason.
- **Before a pull request is ready:** run `appcheck` if the repository has an `appcheck.json`, and have a second agent review the change for speed and needless code. This is a standing request for that one reviewer. Fix what they find. After three failed attempts, stop and show me the measurements.
- **Existing apps keep their technology.** Don't rewrite one, and don't make it slower. Never raise a limit in `appcheck.json`.
- If a repository has no `appcheck.json` yet, say so once in your report. Add it only when I ask, or when the app is new.
<!-- app-standard:end -->

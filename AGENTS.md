<!-- app-standard:start -->
## How we build

This app follows the owner's standard for all apps: https://github.com/abobneil/app-standard/blob/main/STANDARD.md. Read it before you write code. If you can't open it, these are the rules that matter most:

- **Instant.** Command-line tools and desktop apps are ready within 30 ms. Every action shows a response at once.
- **Small.** New tools and desktop apps are compiled into one file with nothing to install first. No Electron. A new dependency needs a reason.
- **Checked.** `appcheck.json` holds this app's limits. Run `appcheck` before you call work done. Never raise a limit, drop a check or change what it measures.
- **Reviewed.** A second agent reviews every pull request for speed and needless code. Fix what it finds. After three failed attempts, stop and show the owner the measurements.
<!-- app-standard:end -->

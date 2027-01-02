# How we build apps

This applies to every app: new or existing, in any repository, on any machine, whoever or whatever writes it. An app should feel instant, stay small, and keep working for years without care.

## Limits

| Kind of app | Ready after launch | Shows a response to any action | Ships as |
|---|---|---|---|
| `cli`: command-line tool | 30 ms | | One file, nothing to install first |
| `desktop`: desktop app | 30 ms to a usable window | In the next frame, 50 ms at most | One file, nothing to install first |
| `web`: web app | 1 s on a first visit, 200 ms after that | In the next frame, 50 ms at most | One server file or one container |
| `service`: background service | 1 s to its first answer | | One file or one container |

- Measure the release build, 20 launches or more. The 95th percentile counts. A server or a window is launched 5 times, and the slowest counts.
- A window is usable when it shows something and answers a click. An empty frame doesn't count.
- Windows itself needs 50 ms or more to make and show any new window. So a Windows desktop app starts when the user signs in and waits with its window ready but unseen, and a click only shows it. That click has the 30 ms limit. The very first start is measured too, with a limit of its own.
- Such a click is measured 21 times and the middle one counts, because where it falls between two pictures of the screen is luck, worth up to 17 ms. Nine in ten must be within twice the limit.
- Slow work may take longer, but the app shows at once that it started.
- Every app has a memory limit too, set from its first measured release.

## Technology

- New command-line tools and desktop apps are compiled. Rust is the default. No Electron, and no Node or Python at run time.
- Browser apps may use TypeScript in the browser. Send the browser as little of it as you can.
- A new dependency needs a reason in the pull request. Prefer the standard library.

## Existing apps

- They keep their technology. Record today's numbers with `appcheck record`. A change may not make them worse.
- After an improvement, record again, so the gain can't be lost.
- Only the owner decides to rewrite an app.

## The loop

1. **Check.** `appcheck.json` in the repository holds the app's limits. `appcheck` measures the app and fails when it is over one. It runs on every pull request and must pass before a merge.
2. **Review.** Before a pull request is ready, a second agent that did not write the change reads it for speed, needless code and new dependencies.
3. **Fix.** The agent that wrote the change fixes what the check and the review find, without asking the owner.
4. **Stop.** After three failed attempts, stop. Show the owner the measurements and the choices.
5. **Never loosen.** No agent raises a limit, drops a check or changes what a check measures to make it pass. `appcheck` refuses it, and only the owner can merge past that.

## Starting, or joining with an existing app

1. Run `appcheck init <kind>` in the repository. It adds the rules to `AGENTS.md` and a first `appcheck.json`.
2. Name the real commands in `appcheck.json`: the ones people use most.
3. New app: keep the limits from the table. Existing app: run `appcheck record`.
4. Run `appcheck` in CI on every pull request and make it a required check.

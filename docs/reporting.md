# Crash reports and feedback

Status: 2026-12-10, checked 2026-12-14. Built and tested on the Mac (hardware-free tests,
screenshots); on the unit since 2026-12-10, and feedback from it reached Sentry that evening. The Sentry project `live-os` exists (10 Dec 20:35 UTC).

Testers' units tell us when something crashes, and testers can type feedback in Settings and send
it. Both go to one Sentry project when the unit is on Wi-Fi.

## What the player sees

- Ours: on the first start of a build that can send, a sheet asks "Send crash reports?" with what a
  report holds. Nothing is queued before the answer, and nothing is sent after a no.
- Ours: Settings has a FEEDBACK button (lit while reports wait to go out). Its page has a text box
  with the on-screen keyboard and Send, the crash report switch, and "New unit id".
- Ours: feedback is sent when the player presses Send. That press is its consent: feedback goes
  out even with crash reports off. Players add an email in the text if they want an answer.
- Ours: turning crash reports off deletes the crash reports still waiting. Feedback stays.

## What a report holds

The kind (crash, panic, feedback), the time, the process (`lived`, `mpc-ui`, `vsthost`, ...),
the thread, normal or safe mode, what happened (a signal, an exit code, a hang, the panic message
or the feedback text), a panic's file and line, the plugin's file name for a plugin host crash, the
Live OS version, the unit's model, Akai's OS version, the kernel version, and a random unit id.

It holds no setlists, songs, sounds, presets, samples, Wi-Fi names, host name or IP address. The
Sentry project must have "Prevent Storing of IP Addresses" on. A panic message is code text and
could in principle quote a value; it is cut at 1000 characters.

## How it works

- `common::reports` writes each report as a JSON file in `/storage/mpc-live-os/outbox/`, so it
  survives a reboot and waits while offline. It never touches the network.
- Who writes: the panic hook of every binary (`common::panic`), queued when the player said yes;
  `superd` when its engine dies by a signal, an unexpected exit or a watchdog kill; the plugin host
  manager when a `vsthost` dies by a signal (on a thread of its own, so the restart and the
  brain's questions never wait on the disk); the engine's brain keeper when the brain process dies
  by a signal (the signal's name and number, thread `brain`, written once the next brain is
  started; how long that brain lived and its log lines go to the journal only, so the same death
  is one issue whatever its age). A process that panics and aborts leaves
  `/run/mpc-live/panic-<pid>.json` so whoever reaps it doesn't report it twice.
- Limits: the same fault waits only once; at most 10 crash reports a day (sent or not, kept in
  `outbox/sent.log`); at most 50 files waiting (100 with feedback).
- Who sends: one thread in `mpc-ui` (`ui::reporting`), at nice 19, every 5 minutes or at once
  after Send. Offline or rate-limited, it stops the round and waits longer each time, up to 30
  minutes. A 4xx other than 401, 403 and 429 drops the report. A report the server answers with
  5xx, 401 or 403 is kept and the next one is tried, so one report the server keeps refusing does
  not hold back the later ones; after three such answers in a row the round stops (the server is
  down or the key is revoked). Such a report is tried again every round and is never dropped.
- Nothing runs in `lived`'s audio path. The brain's caught panic writes one small file from the
  brain thread; an audio thread's panic writes it just before the process aborts.
- The request is a Sentry envelope (an `event` item for crashes and panics, a `feedback` item for
  feedback) posted to the DSN's project with `X-Sentry-Auth`. No Sentry SDK.

## Where it is sent

Ours (2026-12-10): Sentry for both. A DSN only lets a client add events to its one project,
and Sentry means it to ship inside apps, so it is safe on a tester's unit. Linear or Resend keys
are not: they would let anyone with a unit read or write more than reports. Sentry can create
Linear issues from its side later.

The DSN is not in the repository (open-sourcing is planned). It reaches a unit as
`/storage/mpc-live-os/live/report.dsn`: `tools/release/package.sh` and `tools/boot/deploy.sh`
copy it from `LIVEOS_REPORT_DSN` or `~/.config/mpc-live-os/report.dsn` on the Mac. The tester
repository's release workflow (`docs/release/release.yml`) passes the `LIVEOS_REPORT_DSN`
repository secret; a release built without it has no `live/report.dsn` in the tarball. A build can
also carry it from `LIVEOS_REPORT_DSN` at compile time. Without one, the consent sheet never
shows, Settings says the build sends nowhere, and nothing is queued: `common::reports::queue` keeps
no crash, panic or feedback without a DSN. Reports kept by a build that had one wait, unsent, until
one is back.

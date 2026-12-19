# Security policy

## Supported versions

Only the latest release gets security fixes. Live OS updates itself (Settings > System > UPDATES), so
the fix reaches you as a normal update.

## Reporting a vulnerability

Please do not open a public issue. Report it privately through this repository's Security tab
(Report a vulnerability). Say what you found, which Live OS version, and how to reproduce it.

You get an answer within a week. When the problem is confirmed, a fixed release follows as soon as
possible, and the advisory credits you unless you prefer otherwise.

## What is in scope

- The Live OS app and its tools in this repository, including the installer and the update check.
- The update feed and the signatures that protect it.
- The control socket and anything else Live OS exposes on the network.

Live OS needs the MPC's Developer mode (SSH) to install. Developer mode itself, and the stock MPC
software, belong to inMusic and are out of scope here.

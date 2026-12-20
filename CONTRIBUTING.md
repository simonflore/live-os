# Contributing to Live OS

Thank you for helping. Live OS is a small project, so the most useful contributions are reports from
people who play it on their own MPC.

## Reports and ideas

- **Bugs**: open an issue. Say which MPC and which MPC OS and Live OS versions you have (Settings >
  System shows the Live OS version), what you did, what you expected and what happened. You can also
  send a note from the unit itself: Settings > FEEDBACK. It reaches the maintainers but not the issue
  list, so add an email in the text if you want an answer.
- **Another Gen 2 model** (One G2, Live III, XL): use the "My MPC is not a Key 37 G2" issue form.
  `docs/OTHER-MODELS.md` says what to capture.
- **Ideas**: open an issue that describes what you want to do on stage, not only the button you
  want. That makes it easier to find a fit with the rest of the instrument.
- **Security problems**: never in a public issue. See `SECURITY.md`.

## Code

Pull requests are welcome. Some things to know first:

- This repository is the public release tree. It gets one commit per release, made from the
  development repository. A pull request is reviewed here; when it is accepted, the change is carried
  into the development repository and ships with the next release, which then replaces this tree. Your
  pull request is closed with a link to that release, and the release notes credit you.
- For anything bigger than a small fix, open an issue first, so we can agree on the approach before
  you spend time on it.
- Build and test as the README says: `cargo test --workspace` runs the hardware-free tests on any
  Linux or macOS machine, and must pass. A bug fix comes with a test that fails without it.
- Keep the style of the code around your change. Do not reformat files you did not otherwise change.
- Live OS must never change the MPC for good: it installs only into `/storage/mpc-live-os` and runs from
  memory, so a reboot brings back the stock app. Changes that write to the MPC's system, boot or data
  partitions are not accepted.
- Commit nothing that belongs to inMusic or Akai Professional: no firmware, no files from the stock
  system, no MPC binaries or skins.

## Licence

Live OS is licensed under the GNU General Public License, version 3 or later. By sending a pull request
you agree that your contribution is licensed under the same terms.

Everyone taking part follows the `CODE_OF_CONDUCT.md`.

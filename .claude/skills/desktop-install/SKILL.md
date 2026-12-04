---
name: desktop-install
description: Use whenever building, installing, launching or screenshotting the Requara desktop app. Keeps the owner from getting macOS keychain password prompts.
---

# Building, installing and screenshotting the desktop app

Unsigned or ad-hoc signed builds ask the owner for their login keychain password,
because each new binary has to be allowed to read the "Requara" keychain item.
Follow these rules every time.

1. **Never run `desktop/target/debug/requara` or `desktop/target/release/requara`,
   and never use `cargo run`, against the real keychain.**
2. **Build, sign and install only with `desktop/scripts/install-local.sh`.** It
   signs with the stable Apple Development identity. The ad-hoc fallback is
   for CI only.
3. **Screenshots:** use `REQUARA_SHOT` mode on the installed app, once per batch.
   In shot mode the app never reads or writes the keychain (the guard is in
   `desktop/src/auth.rs`, `entry()`). To take screenshots, install with the
   screenshot feature and run `shot.sh` from this folder:
   ```sh
   REQUARA_FEATURES=screenshot desktop/scripts/install-local.sh
   .claude/skills/desktop-install/shot.sh <out-dir>   # writes req-dark.png and req-light.png
   ```
   Write screenshots to the scratchpad, never into the repo.
4. **Before launching**, check that `codesign -dvv /Applications/Requara.app 2>&1`
   lists an `Authority=Apple Development` line. `shot.sh` refuses to run if it
   doesn't.
5. **If a keychain prompt appears**, run `pgrep -fl requara` to find the
   process, kill it, and fix the cause. Never ask the owner to type a password.

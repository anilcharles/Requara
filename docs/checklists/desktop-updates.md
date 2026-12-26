# Testing desktop updates

The code is in `desktop/src/update.rs` and `desktop/src/app/updater.rs`. The macOS `.dmg`, the
Windows installer and the Linux AppImage update themselves. `.deb`, pacman and `tar.gz` installs
are sent to the release page instead. Test on each system the change touches.

## On every system

1. Install the previous release and add some data: a saved request and an environment.
2. Check for updates, install the update and let the app restart.
3. Confirm the new version number and that the data is still there.

## macOS

To run the real download and install against a copy of the app, never the installed one:

```sh
cd desktop
REQUARA_UPDATE_TARGET=/path/to/copy/Requara.app cargo test live_update_into_a_copy -- --ignored --nocapture
```

Test on Apple silicon and, if the change is specific to it, on Intel. If you were signed in before
the update, note whether macOS asks for the keychain password afterwards.

## Windows

The installer runs as `/P /R` (passive, then restart). If you run it from a script, don't use
`Start-Process -Wait`: it also waits for the app that the installer starts again.

## Linux

Run the previous release's AppImage and update from inside the app. Where FUSE isn't available,
start it with `APPIMAGE_EXTRACT_AND_RUN=1`.

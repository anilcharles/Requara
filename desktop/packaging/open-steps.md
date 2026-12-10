<!-- desktop-open-steps -->
## How to open Requara (VERSION)

Requara's installers are not signed with a publisher certificate yet, so your system asks you to confirm before the first run. These steps are temporary; they go away once signing is in place.

**macOS** (`Requara_VERSION_aarch64.dmg` or `Requara_VERSION_x64.dmg`)
1. Drag Requara to Applications.
2. Open Terminal and run `xattr -dr com.apple.quarantine /Applications/Requara.app`, because the app isn't signed with an Apple Developer ID yet.
3. Open Requara from Applications.

**Windows** (`requara_VERSION_x64-setup.exe`)
1. Run the installer. SmartScreen shows "Windows protected your PC".
2. Click **More info**, then **Run anyway**.

**Linux**
- AppImage (`requara_VERSION_x86_64.AppImage`): `chmod +x requara_VERSION_x86_64.AppImage` then `./requara_VERSION_x86_64.AppImage`
- .deb (`requara_VERSION_amd64.deb`): `sudo apt install ./requara_VERSION_amd64.deb`
- tar.gz (`requara_VERSION_x86_64.tar.gz`): `tar xzf requara_VERSION_x86_64.tar.gz`, then run the `requara` binary inside.
<!-- /desktop-open-steps -->

# OxideSend

Send files and messages to nearby devices over your own network. Written in Rust, for Linux, Windows and Android 11+.

OxideSend speaks the [LocalSend protocol](https://github.com/localsend/protocol) v2, so it also exchanges files with devices running LocalSend.

- **No "Done" button.** Transfers run side by side, and a finished one never blocks the next. If a LocalSend device is busy, OxideSend waits and sends as soon as it's free.
- **Large files.** There is no time limit on a transfer. Between two OxideSend devices, a dropped connection resumes where it stopped. LocalSend can't resume, so there the current file starts over.
- **Encrypted.** Transfers use TLS, and each connection is checked against the certificate fingerprint the device announced.

## Download

Every push builds these under *Actions*; version tags publish them under *Releases*.

| System | File |
| --- | --- |
| Linux | `OxideSend-linux-x86_64.AppImage` (run `chmod +x` on it first) |
| Windows | `OxideSend-windows-x86_64-portable.exe` (needs WebView2, which Windows 11 includes) |
| Android 11+ | `OxideSend-android.apk` |

If devices don't find each other, allow OxideSend through the firewall (TCP and UDP port 53317), or use *Add by address*.

## Releasing

    git tag v0.1.0
    git push origin v0.1.0

Android only installs an update that is signed with the same key as the installed app. The workflow reads that key from two repository secrets (*Settings > Secrets and variables > Actions*):

- `ANDROID_KEYSTORE_BASE64`: the keystore file, base64-encoded. The key's alias must be `oxidesend`.
- `ANDROID_KEYSTORE_PASSWORD`: its password.

Keep a backup of the keystore. If it is lost, users have to uninstall the app before they can install a new version.

## Development

- `core/`: protocol, discovery and transfers. Test it with `cargo test -p oxidesend-core`.
- `src-tauri/`: the [Tauri](https://tauri.app) app around it, including the Android project.
- `ui/`: plain HTML, CSS and JavaScript, no build step.

Run the app with `cargo tauri dev` after installing Tauri's [prerequisites](https://tauri.app/start/prerequisites/) and `cargo install tauri-cli`.

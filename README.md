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
| Windows | `OxideSend-windows-x86_64-portable.exe` (one file, nothing to install) |
| Android 11+ | `OxideSend-android.apk` |

## Sending from other apps

- **Android:** pick OxideSend in any app's share sheet, for photos, videos, files, links and text.
- **Windows:** right-click files or folders, then *Send to > OxideSend*. On Windows 11 this is under *Show more options*.
- **Linux:** the right-click menu of Nautilus (*Scripts*), Dolphin, Thunar (*Send To*) and Nemo.

OxideSend adds itself to the menu each time it starts, so the entry follows the file when you move it. You can turn that off in its settings.

## In the background

OxideSend shows a notification for requests, messages and received files whenever you aren't looking at it. You can accept or decline right there.

- **Windows and Linux:** minimizing the window moves it to the system tray, where OxideSend keeps receiving. Closing the window quits. On Linux there is also a button for it next to the settings, because Wayland doesn't tell apps when they are minimized. Desktops without a tray, such as GNOME without the AppIndicator extension, minimize as usual.
- **Android:** OxideSend keeps receiving until you swipe it away from the recent apps. Android shows a permanent notification for this; you can turn it off in OxideSend's settings.

If devices don't find each other, allow OxideSend through the firewall (TCP and UDP port 53317), or use *Add by address*.

## Releasing

    git tag v0.1.0
    git push origin v0.1.0

Android only installs an update that is signed with the same key as the installed app. The workflow reads that key from two repository secrets (*Settings > Secrets and variables > Actions*):

- `ANDROID_KEYSTORE_BASE64`: the keystore file, base64-encoded. The key's alias must be `oxidesend`.
- `ANDROID_KEYSTORE_PASSWORD`: its password.

Keep a backup of the keystore. If it is lost, users have to uninstall the app before they can install a new version.

## Development

- `core/`: protocol, discovery and transfers. No interface code.
- `app/`: the interface, drawn with [egui](https://github.com/emilk/egui) on every system. There is no web view.
- `android/`: the small Kotlin part that offers Android's file picker, text dialog, notifications and background service to the app.
- `packaging/`: scripts that build the AppImage and the APK into `dist/`.

`cargo run -p oxidesend` starts the app, `cargo test --workspace` runs the tests.

The colours and type follow the design language of [OxideGroundControl](https://github.com/Reutertu3/oxidegroundcontrol). The font is [B612](https://github.com/polarsys/b612), under the [SIL Open Font License](app/assets/B612-OFL.txt).

//! "Send to" in the file manager. It starts OxideSend with the chosen paths, and a second OxideSend hands
//! them to the one that is already running.
use crate::{platform, Event};
use eframe::egui::{Context, ViewportCommand};
use std::fs::{self, File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

/// Held until the process ends, which also releases it after a crash.
static RUNNING: OnceLock<File> = OnceLock::new();

fn inbox() -> Option<PathBuf> {
    Some(platform::device().ok()?.config.join("inbox"))
}

/// Takes the paths from the command line. True if a running OxideSend got them, so this one can quit.
pub fn hand_over() -> bool {
    let paths = std::env::args_os().skip(1).filter_map(|p| std::path::absolute(p).ok());
    let paths: Vec<_> = paths.collect();
    let Some(inbox) = inbox() else { return false };
    let lock = fs::create_dir_all(&inbox).and_then(|()| File::create(inbox.join("lock")));
    if let Ok(lock) = lock {
        match lock.try_lock() {
            Err(TryLockError::WouldBlock) => return put(&inbox, &paths).is_ok(),
            Err(TryLockError::Error(_)) => {}
            Ok(()) => {
                let _ = RUNNING.set(lock);
                take(&inbox); // Whatever a crashed OxideSend left behind is no longer wanted.
            }
        }
    }
    if !paths.is_empty() {
        platform::stage(paths, Event::Shared);
    }
    false
}

/// Waits for paths from later starts, and comes to the front when they arrive.
pub fn watch(ctx: Context) {
    let Some(inbox) = inbox().filter(|_| RUNNING.get().is_some()) else {
        return;
    };
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(200));
        for paths in take(&inbox) {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            if !paths.is_empty() {
                platform::stage(paths, Event::Shared);
            }
        }
    });
}

fn put(inbox: &Path, paths: &[PathBuf]) -> io::Result<()> {
    let text: Vec<_> = paths.iter().map(|p| p.to_string_lossy()).collect();
    let name = inbox.join(std::process::id().to_string());
    fs::write(&name, text.join("\0"))?;
    // Renaming makes it appear complete.
    fs::rename(&name, name.with_extension("paths"))
}

fn take(inbox: &Path) -> Vec<Vec<PathBuf>> {
    let files = fs::read_dir(inbox).into_iter().flatten().flatten().map(|f| f.path());
    files
        .filter(|f| f.extension().is_some_and(|e| e == "paths"))
        .filter_map(|f| {
            let text = fs::read_to_string(&f).ok()?;
            fs::remove_file(&f).ok()?;
            Some(text.split('\0').filter(|p| !p.is_empty()).map(PathBuf::from).collect())
        })
        .collect()
}

/// Adds OxideSend to the file manager's menu, or removes it. Runs at every start, because a portable app moves.
pub fn set_menu(on: bool) {
    std::thread::spawn(move || {
        if let Err(e) = menu(on) {
            crate::post(Event::Notice(format!("Could not change the file manager's menu: {e}")));
        }
    });
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(windows)]
fn menu(on: bool) -> io::Result<()> {
    use windows::core::{Interface, HSTRING};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    let roaming = dirs::config_dir().ok_or(io::ErrorKind::NotFound)?;
    let shortcut = roaming.join(r"Microsoft\Windows\SendTo\OxideSend.lnk");
    if !on {
        return remove(&shortcut);
    }
    let exe = std::env::current_exe()?;
    // SAFETY: plain COM calls on this thread, which exists only for them.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(exe.as_os_str()))?;
        link.cast::<IPersistFile>()?
            .Save(&HSTRING::from(shortcut.as_os_str()), true)?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn menu(on: bool) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let data = dirs::data_dir().ok_or(io::ErrorKind::NotFound)?;
    // Inside an AppImage, current_exe is a temporary mount.
    let exe = std::env::var_os("APPIMAGE").map_or_else(std::env::current_exe, |p| Ok(p.into()))?;
    let path = std::env::var_os("PATH").unwrap_or_default();
    for (program, file, text) in menus(&exe.to_string_lossy()) {
        let file = data.join(file);
        if !on {
            remove(&file)?;
        } else if std::env::split_paths(&path).any(|dir| dir.join(program).exists()) {
            fs::create_dir_all(file.parent().unwrap_or(&data))?;
            fs::write(&file, text)?;
            // Nautilus and Dolphin only trust executable files.
            fs::set_permissions(&file, fs::Permissions::from_mode(0o755))?;
        }
    }
    Ok(())
}

/// Linux has no shared "Send to" menu: file manager, its menu file, and what goes in there.
#[cfg(any(target_os = "linux", test))]
fn menus(exe: &str) -> [(&'static str, &'static str, String); 4] {
    let shell = format!("'{}'", exe.replace('\'', r"'\''"));
    let mut entry = String::from("\"");
    for c in exe.chars() {
        // The desktop entry format unescapes twice: once as a string, once as a command line.
        match c {
            '\\' => entry += r"\\\\",
            '"' | '`' | '$' => entry.extend([r"\\", c.encode_utf8(&mut [0; 4])]),
            '%' => entry += "%%",
            c => entry.push(c),
        }
    }
    entry += "\" %F";
    [
        (
            "nautilus",
            "nautilus/scripts/Send with OxideSend",
            format!("#!/bin/sh\nexec {shell} \"$@\"\n"),
        ),
        (
            "dolphin",
            "kio/servicemenus/oxidesend.desktop",
            format!(
                "[Desktop Entry]\nType=Service\nMimeType=all/all;\nActions=send;\n\n\
                 [Desktop Action send]\nName=Send with OxideSend\nIcon=document-send\nExec={entry}\n"
            ),
        ),
        (
            "thunar",
            "Thunar/sendto/oxidesend.desktop",
            format!("[Desktop Entry]\nType=Application\nName=OxideSend\nIcon=document-send\nExec={entry}\n"),
        ),
        (
            "nemo",
            "nemo/actions/oxidesend.nemo_action",
            format!(
                "[Nemo Action]\nName=Send with OxideSend\nIcon-Name=document-send\nExec={entry}\n\
                 Selection=notnone\nExtensions=any;\nQuote=double\n"
            ),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_reach_the_running_app_once() {
        let inbox = std::env::temp_dir().join(format!("oxidesend-inbox-{}", std::process::id()));
        fs::create_dir_all(&inbox).unwrap();
        fs::write(inbox.join("lock"), "").unwrap();
        let paths = vec![PathBuf::from("/a b/ü.jpg"), PathBuf::from("/c")];
        put(&inbox, &paths).unwrap();
        assert_eq!(take(&inbox), [paths]);
        assert!(take(&inbox).is_empty());
        put(&inbox, &[]).unwrap();
        assert_eq!(take(&inbox), [Vec::<PathBuf>::new()]);
        fs::remove_dir_all(&inbox).unwrap();
    }

    #[test]
    fn odd_folder_names_stay_one_argument() {
        let [nautilus, dolphin, ..] = menus("/it's 100%/$x/OxideSend").map(|m| m.2);
        assert!(nautilus.contains(r#"exec '/it'\''s 100%/$x/OxideSend' "$@""#));
        assert!(dolphin.contains(r#"Exec="/it's 100%%/\\$x/OxideSend" %F"#));
    }
}

//! What the interface needs from Windows and Linux. android.rs offers the same functions.
use crate::{post, Device, Event, Picked};
use eframe::egui;
use oxidesend_core::files;
use std::path::PathBuf;

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "linux.rs")]
mod system;
pub use system::{clear_notes, hide_note, show_note, tray, wait};

/// For text inside XML or a notification's markup.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

pub fn device() -> Result<Device, String> {
    let home = dirs::home_dir().ok_or("This user has no home folder")?;
    Ok(Device {
        alias: gethostname::gethostname().to_string_lossy().into_owned(),
        model: if cfg!(windows) { "Windows" } else { "Linux" }.into(),
        kind: "desktop",
        config: dirs::config_dir()
            .unwrap_or_else(|| home.join(".config"))
            .join("OxideSend"),
        downloads: dirs::download_dir().unwrap_or_else(|| home.join("Downloads")),
    })
}

pub fn open(path: &str) -> std::io::Result<std::fs::File> {
    std::fs::File::open(path)
}

/// Lists files and folders in the background, because a folder can be large.
pub fn stage(paths: Vec<PathBuf>, event: fn(Vec<Picked>) -> Event) {
    std::thread::spawn(move || {
        let list = |path: &PathBuf| {
            let items = files::expand(path).map_err(|e| format!("{}: {e}", path.display()))?;
            let name = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned();
            Ok(Picked { name, items })
        };
        match paths.iter().map(list).collect::<Result<Vec<_>, String>>() {
            Ok(picked) => post(event(picked)),
            Err(e) => post(Event::Notice(e)),
        }
    });
}

pub fn pick_files() -> Result<(), String> {
    std::thread::spawn(|| {
        let paths = rfd::FileDialog::new().pick_files().unwrap_or_default();
        stage(paths, Event::Picked);
    });
    Ok(())
}

pub fn pick_folder(answer: fn(PathBuf)) {
    std::thread::spawn(move || {
        if let Some(path) = rfd::FileDialog::new().pick_folder() {
            answer(path);
        }
    });
}

pub fn copy(ctx: &egui::Context, text: &str) -> Result<(), String> {
    ctx.copy_text(text.into());
    Ok(())
}

pub fn show_folder(path: &std::path::Path) -> Result<(), String> {
    let program = if cfg!(windows) { "explorer" } else { "xdg-open" };
    let started = std::process::Command::new(program).arg(path).spawn();
    started
        .map(drop)
        .map_err(|e| format!("Could not open {}: {e}", path.display()))
}

//! OxideSend's interface. The protocol lives in the `oxidesend-core` crate.
mod news;
#[cfg_attr(target_os = "android", path = "android.rs")]
#[cfg_attr(not(target_os = "android"), path = "desktop.rs")]
mod platform;
#[cfg(not(target_os = "android"))]
mod share;
mod theme;
mod ui;

#[cfg(not(target_os = "android"))]
pub use share::hand_over;

use eframe::egui::{self, ViewportCommand};
use oxidesend_core::{discovery, server, Config, Item, Node, Settings};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// One file, or a folder with everything in it.
struct Picked {
    name: String,
    items: Vec<Item>,
}

/// What this machine is and where it keeps things.
struct Device {
    alias: String,
    model: String,
    kind: &'static str,
    config: PathBuf,
    downloads: PathBuf,
}

/// What reaches the interface from other threads.
#[allow(dead_code)] // Some only happen on Android, others only on a desktop.
enum Event {
    /// From the file picker. Empty if the user closed it.
    Picked(Vec<Picked>),
    /// From another app, or dropped into the window.
    Shared(Vec<Picked>),
    Notice(String),
    Text {
        tag: String,
        text: String,
    },
    SaveFolder(PathBuf),
    Back,
    /// Physical pixels covered by system bars: left, top, right, bottom.
    Insets([f32; 4]),
}

static EVENTS: Mutex<Vec<Event>> = Mutex::new(Vec::new());
/// Of the window, while there is one.
static CONTEXT: Mutex<Option<egui::Context>> = Mutex::new(None);
static NODE: OnceLock<Arc<Node>> = OnceLock::new();
/// Tells the notifications that a transfer, a setting or the focus changed.
static CHANGED: tokio::sync::Notify = tokio::sync::Notify::const_new();
/// Whether the user is looking at the window.
static FOCUSED: AtomicBool = AtomicBool::new(false);
/// Whether there is a tray icon to bring the window back.
static TRAY: AtomicBool = AtomicBool::new(false);
/// The window should be closed, with only the tray icon left.
static HIDDEN: AtomicBool = AtomicBool::new(false);
/// The window closes, but the app goes on.
static STAY: AtomicBool = AtomicBool::new(false);
static QUIT: AtomicBool = AtomicBool::new(false);

fn context() -> Option<egui::Context> {
    CONTEXT.lock().unwrap().clone()
}

fn post(event: Event) {
    EVENTS.lock().unwrap().push(event);
    if let Some(ctx) = context() {
        ctx.request_repaint();
    }
}

fn set_focused(focused: bool) {
    if FOCUSED.swap(focused, Relaxed) != focused {
        CHANGED.notify_one();
    }
}

/// Accepts or declines a request.
fn answer(id: &str, accept: bool) {
    if let Some(node) = NODE.get() {
        node.answer(id, accept);
    }
}

/// Leaves only the tray icon. The window is closed for real, because Wayland can't hide one.
fn hide() {
    HIDDEN.store(true, Relaxed);
    STAY.store(true, Relaxed);
    if let Some(ctx) = context() {
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }
}

#[cfg(not(target_os = "android"))]
fn show() {
    HIDDEN.store(false, Relaxed);
    if let Some(ctx) = context() {
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }
}

#[cfg(not(target_os = "android"))]
fn quit() {
    QUIT.store(true, Relaxed);
    if let Some(ctx) = context() {
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }
}

pub fn run(options: eframe::NativeOptions) -> eframe::Result {
    let failed = |e: String| eframe::Error::AppCreation(e.into());
    let runtime = tokio::runtime::Runtime::new().map_err(|e| failed(e.to_string()))?;
    let node = start(&runtime).map_err(failed)?;
    let _ = NODE.set(node.clone());
    news::watch(node.clone(), runtime.handle().clone());
    #[cfg(not(target_os = "android"))]
    {
        share::watch();
        share::set_menu(node.settings().share_menu);
    }
    #[cfg(not(target_os = "android"))]
    let _tray = platform::tray(&runtime);
    let mut app = ui::App::new(runtime, node);
    loop {
        let mut options = options.clone();
        options.viewport = app.reopen(options.viewport);
        let window = ui::Window(&mut app);
        eframe::run_native(
            "OxideSend",
            options,
            Box::new(|cc| {
                theme::install(&cc.egui_ctx);
                // Coming back from the tray, Windows may leave a new window behind the others.
                cc.egui_ctx.send_viewport_cmd(ViewportCommand::Focus);
                *CONTEXT.lock().unwrap() = Some(cc.egui_ctx.clone());
                Ok(Box::new(window))
            }),
        )?;
        *CONTEXT.lock().unwrap() = None;
        set_focused(false);
        if !STAY.swap(false, Relaxed) {
            break;
        }
        #[cfg(not(target_os = "android"))]
        platform::wait();
        if QUIT.load(Relaxed) {
            break;
        }
    }
    #[cfg(not(target_os = "android"))]
    platform::clear_notes();
    Ok(())
}

fn start(runtime: &tokio::runtime::Runtime) -> Result<Arc<Node>, String> {
    let text = |e: std::io::Error| e.to_string();
    let device = platform::device()?;
    let config = Config {
        dir: device.config,
        defaults: Settings {
            alias: device.alias,
            save_dir: device.downloads,
            auto_accept: false,
            share_menu: true,
            background: true,
        },
        device_model: device.model,
        device_type: device.kind.into(),
        open: Box::new(platform::open),
        // Transfers report every chunk; ten frames a second are enough to show them.
        wake: Box::new(|| {
            CHANGED.notify_one();
            if let Some(ctx) = context() {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }),
    };
    let listener = oxidesend_core::listen().map_err(text)?;
    let port = listener.local_addr().map_err(text)?.port();
    let node = Arc::new(Node::new(config, port).map_err(text)?);
    let serving = node.clone();
    runtime.spawn(async move {
        if let Err(e) = server::serve(serving, listener).await {
            post(Event::Notice(format!("Receiving stopped: {e}. Restart OxideSend")));
        }
    });
    runtime.spawn(discovery::run(node.clone()));
    Ok(node)
}

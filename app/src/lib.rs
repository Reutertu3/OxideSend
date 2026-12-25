//! OxideSend's interface. The protocol lives in the `oxidesend-core` crate.
#[cfg_attr(target_os = "android", path = "android.rs")]
#[cfg_attr(not(target_os = "android"), path = "desktop.rs")]
mod platform;
#[cfg(not(target_os = "android"))]
mod share;
mod theme;
mod ui;

#[cfg(not(target_os = "android"))]
pub use share::hand_over;

use eframe::egui;
use oxidesend_core::{discovery, server, Config, Item, Node, Settings};
use std::path::PathBuf;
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
static CONTEXT: OnceLock<egui::Context> = OnceLock::new();

fn post(event: Event) {
    EVENTS.lock().unwrap().push(event);
    if let Some(ctx) = CONTEXT.get() {
        ctx.request_repaint();
    }
}

pub fn run(options: eframe::NativeOptions) -> eframe::Result {
    eframe::run_native(
        "OxideSend",
        options,
        Box::new(|cc| {
            theme::install(&cc.egui_ctx);
            let _ = CONTEXT.set(cc.egui_ctx.clone());
            let runtime = tokio::runtime::Runtime::new()?;
            let node = start(&runtime, cc.egui_ctx.clone())?;
            #[cfg(not(target_os = "android"))]
            {
                share::watch(cc.egui_ctx.clone());
                share::set_menu(node.settings().share_menu);
            }
            Ok(Box::new(ui::App::new(runtime, node)))
        }),
    )
}

fn start(runtime: &tokio::runtime::Runtime, ctx: egui::Context) -> Result<Arc<Node>, String> {
    let text = |e: std::io::Error| e.to_string();
    let device = platform::device()?;
    let config = Config {
        dir: device.config,
        defaults: Settings {
            alias: device.alias,
            save_dir: device.downloads,
            auto_accept: false,
            share_menu: true,
        },
        device_model: device.model,
        device_type: device.kind.into(),
        open: Box::new(platform::open),
        // Transfers report every chunk; ten frames a second are enough to show them.
        wake: Box::new(move || ctx.request_repaint_after(Duration::from_millis(100))),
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
    #[cfg(target_os = "android")]
    runtime.spawn(keep_awake(node.clone()));
    Ok(node)
}

/// Runs apart from the interface, which stops drawing in the background.
#[cfg(target_os = "android")]
async fn keep_awake(node: Arc<Node>) {
    let mut shown = false;
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let busy = node.busy();
        if busy != shown && platform::set_busy(busy).is_ok() {
            shown = busy;
        }
    }
}

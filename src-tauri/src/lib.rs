use oxidesend_core::{
    discovery, files, send as sender, server, Config, Item, Node, Settings, Source,
};
use serde::Serialize;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::{DialogExt, FilePath};
use tauri_plugin_fs::{FsExt, OpenOptions};

type Shared<'a> = State<'a, Arc<Node>>;
type Result<T> = std::result::Result<T, String>;

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn open(app: &AppHandle, source: &str) -> std::io::Result<std::fs::File> {
    let path = FilePath::from_str(source).map_err(std::io::Error::other)?;
    app.fs().open(path, OpenOptions::new().read(true).clone())
}

fn items(app: &AppHandle, source: &str) -> Result<Vec<Item>> {
    if source.starts_with("content://") {
        let name = app
            .path()
            .file_name(source)
            .unwrap_or_else(|| "file".into());
        let size = open(app, source)
            .and_then(|f| f.metadata())
            .map_err(text)?
            .len();
        return Ok(vec![Item {
            source: Source::File(source.into()),
            name,
            size,
        }]);
    }
    files::expand(source.as_ref()).map_err(|e| format!("{source}: {e}"))
}

/// One chosen file or folder, as shown before sending.
#[derive(Serialize)]
struct Picked {
    source: String,
    name: String,
    size: u64,
    count: usize,
}

#[tauri::command]
async fn describe(app: AppHandle, sources: Vec<String>) -> Result<Vec<Picked>> {
    sources
        .into_iter()
        .map(|source| {
            let items = items(&app, &source)?;
            let name = items
                .first()
                .map(|i| i.name.split('/').next().unwrap_or_default().to_string());
            Ok(Picked {
                name: name.unwrap_or_else(|| "Empty folder".into()),
                size: items.iter().map(|i| i.size).sum(),
                count: items.len(),
                source,
            })
        })
        .collect()
}

#[tauri::command]
async fn pick_files(app: AppHandle) -> Vec<String> {
    let picked = app
        .dialog()
        .file()
        .blocking_pick_files()
        .unwrap_or_default();
    picked.iter().map(ToString::to_string).collect()
}

#[tauri::command]
async fn pick_folder(app: AppHandle) -> Option<String> {
    #[cfg(desktop)]
    return app
        .dialog()
        .file()
        .blocking_pick_folder()
        .map(|p| p.to_string());
    #[cfg(mobile)]
    {
        let _ = app;
        None
    }
}

#[tauri::command]
async fn snapshot(node: Shared<'_>) -> Result<serde_json::Value> {
    Ok(node.snapshot())
}

#[tauri::command]
async fn send(app: AppHandle, node: Shared<'_>, to: String, sources: Vec<String>) -> Result<()> {
    let mut all = vec![];
    for source in &sources {
        all.extend(items(&app, source)?);
    }
    sender::send(&node, &to, all).map(drop)
}

#[tauri::command]
async fn send_text(node: Shared<'_>, to: String, message: String) -> Result<()> {
    let item = Item {
        name: "message.txt".into(),
        size: message.len() as u64,
        source: Source::Text(message),
    };
    sender::send(&node, &to, vec![item]).map(drop)
}

#[tauri::command]
async fn retry(node: Shared<'_>, id: String, pin: Option<String>) -> Result<()> {
    sender::retry(&node, &id, pin)
}

#[tauri::command]
async fn answer(node: Shared<'_>, id: String, accept: bool) -> Result<()> {
    node.answer(&id, accept);
    Ok(())
}

#[tauri::command]
async fn cancel(node: Shared<'_>, id: String) -> Result<()> {
    sender::cancel(&node, &id).await;
    Ok(())
}

#[tauri::command]
async fn clear_finished(node: Shared<'_>) -> Result<()> {
    node.clear_finished();
    Ok(())
}

#[tauri::command]
async fn scan(node: Shared<'_>) -> Result<()> {
    discovery::scan(&node).await;
    Ok(())
}

#[tauri::command]
async fn add_device(node: Shared<'_>, address: String) -> Result<()> {
    discovery::add(&node, &address).await
}

#[tauri::command]
async fn addresses(node: Shared<'_>) -> Result<Vec<String>> {
    Ok(discovery::interfaces()
        .iter()
        .map(|ip| format!("{ip}:{}", node.port))
        .collect())
}

#[tauri::command]
async fn save_settings(node: Shared<'_>, settings: Settings) -> Result<()> {
    if settings.alias.trim().is_empty() {
        return Err("Enter a name for this device".into());
    }
    std::fs::create_dir_all(&settings.save_dir)
        .map_err(|e| format!("Can't save to that folder: {e}"))?;
    node.save_settings(settings).map_err(text)
}

#[tauri::command]
async fn open_save_folder(app: AppHandle, node: Shared<'_>) -> Result<()> {
    use tauri_plugin_opener::OpenerExt;
    let dir = node.settings().save_dir;
    app.opener()
        .open_path(dir.to_string_lossy(), None::<&str>)
        .map_err(text)
}

#[cfg(target_os = "android")]
fn device(_: &AppHandle) -> Result<(String, String, PathBuf)> {
    let model = std::process::Command::new("getprop")
        .arg("ro.product.model")
        .output();
    let model = model
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let model = if model.is_empty() {
        "Android".into()
    } else {
        model
    };
    // Android 11+ lets apps create their own files here without a permission.
    Ok((model, "mobile".into(), "/sdcard/Download/OxideSend".into()))
}

#[cfg(not(target_os = "android"))]
fn device(app: &AppHandle) -> Result<(String, String, PathBuf)> {
    let name = gethostname::gethostname().to_string_lossy().into_owned();
    let home = || app.path().home_dir().map(|h| h.join("Downloads"));
    Ok((
        name,
        "desktop".into(),
        app.path()
            .download_dir()
            .or_else(|_| home())
            .map_err(text)?,
    ))
}

fn setup(app: &AppHandle) -> Result<()> {
    let (alias, device_type, save_dir) = device(app)?;
    let opener = app.clone();
    let config = Config {
        dir: app.path().app_config_dir().map_err(text)?,
        device_model: match std::env::consts::OS {
            "windows" => "Windows".into(),
            "linux" => "Linux".into(),
            _ => alias.clone(),
        },
        defaults: Settings {
            alias,
            save_dir,
            auto_accept: false,
        },
        device_type,
        open: Box::new(move |source| open(&opener, source)),
    };
    let listener = oxidesend_core::listen().map_err(text)?;
    let port = listener.local_addr().map_err(text)?.port();
    let node = Arc::new(Node::new(config, port).map_err(text)?);
    app.manage(node.clone());

    let serving = node.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = server::serve(serving, listener).await {
            eprintln!("server stopped: {e}");
        }
    });
    tauri::async_runtime::spawn(discovery::run(node.clone()));
    let app = app.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(120));
        if node.take_dirty() {
            let _ = app.emit("state", node.snapshot());
        }
    });
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| Ok(setup(app.handle())?))
        .invoke_handler(tauri::generate_handler![
            describe,
            pick_files,
            pick_folder,
            snapshot,
            send,
            send_text,
            retry,
            answer,
            cancel,
            clear_finished,
            scan,
            add_device,
            addresses,
            save_settings,
            open_save_folder
        ])
        .run(tauri::generate_context!())
        .expect("error while running OxideSend");
}

//! Tray icon and notifications on Linux, both over D-Bus.
use crate::{answer, news::Note, quit, show, HIDDEN, QUIT, TRAY};
use ksni::menu::{MenuItem, StandardItem};
use ksni::TrayMethods;
use std::collections::HashMap;
use std::sync::{atomic::Ordering::Relaxed, Mutex, OnceLock};
use std::time::Duration;
use zbus::blocking::{Connection, MessageIterator};
use zbus::zvariant::Value;

struct Tray;

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "oxidesend".into()
    }

    fn title(&self) -> String {
        "OxideSend".into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")) else {
            return vec![];
        };
        // From RGBA to ARGB.
        let data = icon
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|&[r, g, b, a]| [a, r, g, b]);
        vec![ksni::Icon {
            width: icon.width as i32,
            height: icon.height as i32,
            data: data.collect(),
        }]
    }

    fn activate(&mut self, _: i32, _: i32) {
        show();
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let item = |label: &str, run: fn()| {
            MenuItem::Standard(StandardItem {
                label: label.into(),
                activate: Box::new(move |_| run()),
                ..Default::default()
            })
        };
        vec![item("Open OxideSend", show), item("Quit", quit)]
    }

    fn watcher_online(&self) {
        TRAY.store(true, Relaxed);
    }

    /// Without its icon, a hidden window could not be reached any more.
    fn watcher_offline(&self, _: ksni::OfflineReason) -> bool {
        TRAY.store(false, Relaxed);
        if HIDDEN.load(Relaxed) {
            show();
        }
        true
    }
}

/// Some desktops, such as plain GNOME, have no tray. The window then minimizes as usual.
pub fn tray(runtime: &tokio::runtime::Runtime) -> tokio::task::JoinHandle<()> {
    runtime.spawn(async {
        if let Ok(_handle) = Tray.spawn().await {
            TRAY.store(true, Relaxed);
            std::future::pending::<()>().await;
        }
    })
}

/// Returns when the window is wanted again, or the app should end.
pub fn wait() {
    while HIDDEN.load(Relaxed) && !QUIT.load(Relaxed) {
        std::thread::sleep(Duration::from_millis(100));
    }
}

const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

/// Transfer id and the number the notification system gave its note.
static NOTES: Mutex<Vec<(String, u32)>> = Mutex::new(Vec::new());

fn bus() -> zbus::Result<&'static Connection> {
    static BUS: OnceLock<Connection> = OnceLock::new();
    if let Some(bus) = BUS.get() {
        return Ok(bus);
    }
    let bus = Connection::session()?;
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(SERVICE)?
        .interface(SERVICE)?
        .member("ActionInvoked")?
        .build();
    let clicks = MessageIterator::for_match_rule(rule, &bus, None)?;
    std::thread::spawn(move || {
        for click in clicks.flatten() {
            let Ok((number, action)) = click.body().deserialize::<(u32, String)>() else {
                continue;
            };
            let notes = NOTES.lock().unwrap();
            // The signal goes to every app, whoever sent the notification.
            let Some((id, _)) = notes.iter().find(|(_, n)| *n == number).cloned() else {
                continue;
            };
            drop(notes);
            match action.as_str() {
                "accept" => answer(&id, true),
                "decline" => answer(&id, false),
                _ => show(),
            }
        }
    });
    Ok(BUS.get_or_init(|| bus))
}

pub fn show_note(note: &Note) -> zbus::Result<()> {
    let actions: &[&str] = if note.ask {
        &["default", "Open", "accept", "Accept", "decline", "Decline"]
    } else {
        &["default", "Open"]
    };
    // A question stays until it is answered; -1 leaves it to the desktop.
    let timeout = if note.ask { 0 } else { -1 };
    let hints = HashMap::from([("desktop-entry", Value::from("oxidesend"))]);
    let body = super::escape(&note.body);
    let content = (
        "OxideSend",
        0u32,
        "document-send",
        note.title.as_str(),
        body.as_str(),
        actions,
        hints,
        timeout,
    );
    let reply = bus()?.call_method(Some(SERVICE), PATH, Some(SERVICE), "Notify", &content)?;
    let number = reply.body().deserialize::<u32>()?;
    NOTES.lock().unwrap().push((note.id.clone(), number));
    Ok(())
}

pub fn hide_note(id: &str) -> zbus::Result<()> {
    let mut notes = NOTES.lock().unwrap();
    let Some(at) = notes.iter().position(|(note, _)| note == id) else {
        return Ok(());
    };
    let (_, number) = notes.remove(at);
    drop(notes);
    bus()?
        .call_method(Some(SERVICE), PATH, Some(SERVICE), "CloseNotification", &number)
        .map(drop)
}

/// Nobody answers them once the app has ended.
pub fn clear_notes() {
    let ids: Vec<_> = NOTES.lock().unwrap().iter().map(|(id, _)| id.clone()).collect();
    for id in ids {
        let _ = hide_note(&id);
    }
}

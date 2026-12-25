//! Tray icon and notifications on Windows.
use crate::{answer, news::Note, quit, show, HIDDEN, QUIT, TRAY};
use std::collections::HashMap;
use std::sync::{atomic::Ordering::Relaxed, Mutex, OnceLock};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::core::{w, Interface, HSTRING};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MsgWaitForMultipleObjects, PeekMessageW, TranslateMessage, MSG, PM_REMOVE, QS_ALLINPUT,
};
use windows::UI::Notifications::{ToastActivatedEventArgs, ToastNotification, ToastNotificationManager};

/// The icon lives as long as the returned value, on the thread that called this.
pub fn tray(_: &tokio::runtime::Runtime) -> Option<TrayIcon> {
    let menu = Menu::new();
    let open = MenuItem::with_id("open", "Open OxideSend", true, None);
    let leave = MenuItem::with_id("quit", "Quit", true, None);
    menu.append_items(&[&open, &leave]).ok()?;
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(
        |e: MenuEvent| if e.id == "quit" { quit() } else { show() },
    )));
    TrayIconEvent::set_event_handler(Some(|e| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = e
        {
            show();
        }
    }));
    let tray = TrayIconBuilder::new()
        .with_icon(Icon::from_resource(1, None).ok()?)
        .with_tooltip("OxideSend")
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()
        .ok()?;
    TRAY.store(true, Relaxed);
    Some(tray)
}

/// Returns when the window is wanted again, or the app should end.
pub fn wait() {
    while HIDDEN.load(Relaxed) && !QUIT.load(Relaxed) {
        // The tray icon needs its messages handled, and a thread that ignores them holds up other programs.
        // SAFETY: plain message calls on the thread that owns the icon.
        unsafe {
            MsgWaitForMultipleObjects(None, false, 100, QS_ALLINPUT);
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
}

fn app() -> &'static HSTRING {
    static APP: OnceLock<HSTRING> = OnceLock::new();
    APP.get_or_init(|| {
        // Windows only shows notifications of apps it knows, and a portable app has no installer to tell it.
        let mut values = vec![(w!("DisplayName"), HSTRING::from("OxideSend"))];
        if let Ok(device) = super::device() {
            let icon = device.config.join("icon.png");
            if std::fs::write(&icon, include_bytes!("../assets/icon.png")).is_ok() {
                values.push((w!("IconUri"), HSTRING::from(icon.as_os_str())));
            }
        }
        for (name, value) in values {
            let bytes = (value.len() as u32 + 1) * 2;
            let key = w!(r"Software\Classes\AppUserModelId\OxideSend");
            // SAFETY: an HSTRING is followed by a zero, which `bytes` includes.
            let _ = unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    key,
                    name,
                    REG_SZ.0,
                    Some(value.as_ptr().cast()),
                    bytes,
                )
            };
        }
        HSTRING::from("OxideSend")
    })
}

/// Windows only reports clicks on notifications that are still in memory.
static NOTES: Mutex<Option<HashMap<String, ToastNotification>>> = Mutex::new(None);

pub fn show_note(note: &Note) -> windows::core::Result<()> {
    let (title, body) = (super::escape(&note.title), super::escape(&note.body));
    let (length, actions) = if note.ask {
        let button = |text, does| format!(r#"<action content="{text}" arguments="{does}"/>"#);
        ("long", button("Accept", "accept") + &button("Decline", "decline"))
    } else {
        ("short", String::new())
    };
    let xml = XmlDocument::new()?;
    xml.LoadXml(&HSTRING::from(format!(
        r#"<toast duration="{length}"><visual><binding template="ToastGeneric"><text>{title}</text><text>{body}</text></binding></visual><actions>{actions}</actions></toast>"#
    )))?;
    let toast = ToastNotification::CreateToastNotification(&xml)?;
    toast.SetTag(&HSTRING::from(&note.id))?;
    let id = note.id.clone();
    toast.Activated(&TypedEventHandler::new(
        move |_, args: windows::core::Ref<windows::core::IInspectable>| {
            let args = args.ok()?.cast::<ToastActivatedEventArgs>()?.Arguments()?;
            match args.to_string().as_str() {
                "accept" => answer(&id, true),
                "decline" => answer(&id, false),
                _ => show(),
            }
            Ok(())
        },
    ))?;
    ToastNotificationManager::CreateToastNotifierWithId(app())?.Show(&toast)?;
    let mut notes = NOTES.lock().unwrap();
    notes.get_or_insert_default().insert(note.id.clone(), toast);
    Ok(())
}

pub fn hide_note(id: &str) -> windows::core::Result<()> {
    let toast = NOTES.lock().unwrap().as_mut().and_then(|notes| notes.remove(id));
    match toast {
        // Also takes it out of the notification centre.
        Some(toast) => ToastNotificationManager::CreateToastNotifierWithId(app())?.Hide(&toast),
        None => Ok(()),
    }
}

/// Nobody answers them once the app has ended.
pub fn clear_notes() {
    let ids: Vec<_> = NOTES.lock().unwrap().iter().flat_map(|n| n.keys().cloned()).collect();
    for id in ids {
        let _ = hide_note(&id);
    }
}

//! The one window: what to send, who is nearby, and what is moving.
use crate::theme::{self, Icon};
use crate::{platform, post, Event, Picked, EVENTS};
use eframe::egui::{self, vec2, Align, Color32, Label, Layout, Margin, Rect, RichText, UiBuilder};
use oxidesend_core::{discovery, send, Item, Node, Settings, Source, Status, Transfer};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use tokio::runtime::Runtime;

const ANDROID: bool = cfg!(target_os = "android");
/// From this width on, transfers get their own column.
const WIDE: f32 = 720.0;
const GAP: f32 = 24.0;
const NOTICE_SECONDS: f64 = 5.0;

pub struct App {
    runtime: Runtime,
    node: Arc<Node>,
    tray: Vec<Picked>,
    message: String,
    writing: bool,
    focus_message: bool,
    /// The device that was tapped before anything was chosen. The next pick goes straight to it.
    pick_for: Option<String>,
    dialog: Option<Dialog>,
    notice: Option<(String, f64)>,
    rates: HashMap<String, Rate>,
    scanning: Arc<AtomicBool>,
    insets: [f32; 4],
    /// Where the window was, for when it comes back from the tray.
    place: Place,
}

#[derive(Default)]
struct Place {
    corner: Option<egui::Pos2>,
    size: Option<egui::Vec2>,
    maximized: bool,
}

#[cfg_attr(target_os = "android", allow(dead_code))]
enum Dialog {
    Settings(Settings),
    /// Android uses a system dialog instead, for its keyboard.
    Ask {
        tag: String,
        title: String,
        text: String,
    },
}

struct Rate {
    done: u64,
    at: f64,
    speed: f64,
}

/// A copy of what one transfer shows, so drawing does not hold the lock.
struct Row {
    id: String,
    device: Option<String>,
    incoming: bool,
    peer: String,
    status: Status,
    title: String,
    count: usize,
    total: u64,
    done: u64,
    error: Option<String>,
    text: Option<String>,
}

pub fn size(bytes: u64) -> String {
    let (mut value, mut unit) = (bytes as f64, 0);
    while value >= 1000.0 && unit < 4 {
        value /= 1000.0;
        unit += 1;
    }
    let digits = usize::from(unit > 0 && value < 100.0);
    format!("{value:.digits$} {}", ["B", "KB", "MB", "GB", "TB"][unit])
}

fn time_left(seconds: f64) -> String {
    let minutes = (seconds / 60.0).ceil() as u64;
    match seconds {
        s if s < 60.0 => format!("{:.0} s left", s.ceil()),
        s if s < 3600.0 => format!("{minutes} min left"),
        _ => format!("{} h {} min left", minutes / 60, minutes % 60),
    }
}

pub fn files(count: usize) -> String {
    if count == 1 {
        "1 file".into()
    } else {
        format!("{count} files")
    }
}

pub fn title(t: &Transfer) -> String {
    match (&t.text, t.names.first()) {
        (Some(_), _) => "Message".into(),
        (None, Some(name)) if t.count > 1 => format!("{name} and {} more", t.count - 1),
        (None, name) => name.cloned().unwrap_or_default(),
    }
}

impl Row {
    fn describe(&self, speed: f64) -> String {
        let peer = &self.peer;
        let who = format!("{} {peer}", if self.incoming { "from" } else { "to" });
        let error = self.error.clone();
        match self.status {
            Status::Asking => format!("{peer} is asking"),
            Status::Waiting => format!("Waiting for {peer} to accept"),
            Status::Busy => format!("{peer} is busy. Sending as soon as it's free"),
            Status::Pin => error.unwrap_or_else(|| format!("{peer} asks for a PIN")),
            Status::Active => {
                let who = format!("{} {peer}", if self.incoming { "From" } else { "To" });
                let progress = format!("{} of {}", size(self.done), size(self.total));
                if speed < 1.0 {
                    return format!("{who}\n{progress}");
                }
                let left = time_left(self.total.saturating_sub(self.done) as f64 / speed);
                format!("{who}\n{progress}, {}/s\n{left}", size(speed as u64))
            }
            Status::Done => {
                let verb = if self.incoming { "Received" } else { "Sent" };
                match self.text {
                    Some(_) => format!("{verb} {who}"),
                    None => format!("{verb} {} {who}", size(self.total)),
                }
            }
            Status::Declined if self.incoming => format!("You declined this from {peer}"),
            Status::Declined => format!("{peer} declined"),
            Status::Cancelled => error.unwrap_or_else(|| "Cancelled".into()),
            Status::Failed => {
                let verb = if self.incoming { "received" } else { "sent" };
                format!("Not {verb} {who}. {}", error.unwrap_or_default())
            }
        }
    }

    fn color(&self) -> Color32 {
        match self.status {
            Status::Done => theme::ENGAGED,
            Status::Failed => theme::WARNING,
            Status::Cancelled | Status::Declined => theme::MUTED,
            _ => theme::CAUTION,
        }
    }

    fn action(&self) -> Option<&'static str> {
        match self.status {
            Status::Waiting | Status::Busy | Status::Active => Some("Cancel"),
            Status::Pin => Some("Enter PIN"),
            Status::Failed | Status::Declined | Status::Cancelled if !self.incoming => Some("Send again"),
            Status::Done if self.incoming && self.text.is_some() => Some("Copy"),
            _ => None,
        }
    }
}

fn share(done: u64, total: u64) -> f32 {
    if total > 0 {
        (done as f64 / total as f64) as f32
    } else {
        0.0
    }
}

/// What a device is doing with us right now, and how far along all of it is.
fn activity(rows: &[Row], device: &str) -> Option<(String, Option<f32>)> {
    let with = |status| {
        rows.iter()
            .filter(move |r| r.status == status && r.device.as_deref() == Some(device))
    };
    let (done, total) = with(Status::Active).fold((0, 0), |(d, t), r| (d + r.done, t + r.total));
    if with(Status::Active).next().is_some() {
        let share = share(done, total);
        return Some((format!("{:.0}%", share * 100.0), Some(share)));
    }
    let waiting = with(Status::Waiting).next().map(|_| "Waiting");
    let text = waiting.or(with(Status::Busy).next().map(|_| "Busy"));
    text.map(|t| (t.into(), None))
}

fn scroll(id: &str) -> egui::ScrollArea {
    let area = egui::ScrollArea::vertical().id_salt(id).auto_shrink(false);
    if ANDROID {
        // By default egui ignores the first swipe, until it knows there is a touch screen.
        area.scroll_source(egui::containers::scroll_area::ScrollSource::ALL)
    } else {
        area
    }
}

impl App {
    pub fn new(runtime: Runtime, node: Arc<Node>) -> Self {
        Self {
            runtime,
            node,
            tray: vec![],
            message: String::new(),
            writing: false,
            focus_message: false,
            pick_for: None,
            dialog: None,
            notice: None,
            rates: HashMap::new(),
            scanning: Arc::default(),
            insets: [0.0; 4],
            place: Place::default(),
        }
    }

    /// Prepares for a new window, whose clock starts at zero.
    pub fn reopen(&mut self, mut window: egui::ViewportBuilder) -> egui::ViewportBuilder {
        self.notice = None;
        self.rates.clear();
        if let Some(size) = self.place.size {
            window = window.with_inner_size(size).with_maximized(self.place.maximized);
        }
        if let Some(corner) = self.place.corner {
            window = window.with_position(corner);
        }
        window
    }

    /// Runs even while the window is minimized.
    fn follow_window(&mut self, ctx: &egui::Context) {
        #[cfg(not(target_os = "android"))]
        crate::set_focused(ctx.input(|i| i.focused));
        let window = ctx.input(|i| i.viewport().clone());
        if window.minimized == Some(true) {
            if crate::TRAY.load(Relaxed) && !crate::HIDDEN.load(Relaxed) {
                crate::hide();
            }
            return;
        }
        self.place.maximized = window.maximized == Some(true);
        if !self.place.maximized {
            self.place.corner = window.outer_rect.map(|r| r.min);
            self.place.size = window.inner_rect.map(|r| r.size());
        }
    }

    fn report<T>(&mut self, result: Result<T, String>) {
        if let Err(e) = result {
            post(Event::Notice(e));
        }
    }

    fn receive(&mut self, ctx: &egui::Context) {
        let events = std::mem::take(&mut *EVENTS.lock().unwrap());
        for event in events {
            match event {
                Event::Picked(picked) => match self.pick_for.take() {
                    Some(to) if !picked.is_empty() => self.send(&to, picked),
                    _ => self.tray.extend(picked),
                },
                Event::Shared(shared) => {
                    // An open picker must not send these to the device it was opened for.
                    self.pick_for = None;
                    self.tray.extend(shared);
                }
                Event::Notice(text) => {
                    self.notice = Some((text, ctx.input(|i| i.time)));
                    ctx.request_repaint_after_secs(NOTICE_SECONDS as f32 + 0.1);
                }
                Event::Text { tag, text } => self.answered(&tag, text),
                Event::SaveFolder(folder) => {
                    if let Some(Dialog::Settings(draft)) = &mut self.dialog {
                        draft.save_dir = folder;
                    }
                }
                Event::Back if self.dialog.is_some() => self.dialog = None,
                Event::Back => {
                    #[cfg(target_os = "android")]
                    self.report(platform::leave());
                }
                Event::Insets(insets) => self.insets = insets,
            }
        }
        #[cfg(not(target_os = "android"))]
        {
            let dropped = ctx.input(|i| i.raw.dropped_files.clone());
            let paths: Vec<_> = dropped.into_iter().map(|f| f.path().to_path_buf()).collect();
            if !paths.is_empty() {
                platform::stage(paths, Event::Shared);
            }
        }
    }

    /* ---- actions ---- */

    fn send(&mut self, to: &str, picked: Vec<Picked>) {
        let items: Vec<Item> = picked.into_iter().flat_map(|p| p.items).collect();
        let _runtime = self.runtime.enter();
        let result = send::send(&self.node, to, items);
        self.report(result);
    }

    fn tapped(&mut self, device: &str) {
        let message = self.message.trim().to_string();
        if self.tray.is_empty() && message.is_empty() {
            self.pick(Some(device.into()));
            return;
        }
        if self.node.device(device).is_none() {
            return self.report::<()>(Err("That device is no longer nearby".into()));
        }
        if !self.tray.is_empty() {
            let tray = std::mem::take(&mut self.tray);
            self.send(device, tray);
        }
        if !message.is_empty() {
            let item = Item {
                name: "message.txt".into(),
                size: message.len() as u64,
                source: Source::Text(message.clone()),
            };
            self.send(
                device,
                vec![Picked {
                    name: message,
                    items: vec![item],
                }],
            );
        }
        self.clear_tray();
    }

    fn clear_tray(&mut self) {
        self.tray.clear();
        self.message.clear();
        self.writing = false;
    }

    fn pick(&mut self, to: Option<String>) {
        self.pick_for = to;
        self.report(platform::pick_files());
    }

    fn ask(&mut self, tag: &str, title: &str, text: &str) {
        #[cfg(target_os = "android")]
        self.report(platform::ask_text(tag, title, text));
        #[cfg(not(target_os = "android"))]
        {
            self.dialog = Some(Dialog::Ask {
                tag: tag.into(),
                title: title.into(),
                text: text.into(),
            });
        }
    }

    fn answered(&mut self, tag: &str, text: String) {
        match tag {
            "message" => self.message = text,
            "alias" => {
                if let Some(Dialog::Settings(draft)) = &mut self.dialog {
                    draft.alias = text;
                }
            }
            "address" => {
                let node = self.node.clone();
                self.runtime.spawn(async move {
                    if let Err(e) = discovery::add(&node, &text).await {
                        post(Event::Notice(e));
                    }
                });
            }
            // Everything else is the id of a transfer that needs a PIN.
            id => self.retry(id, Some(text.trim().into())),
        }
    }

    fn retry(&mut self, id: &str, pin: Option<String>) {
        let _runtime = self.runtime.enter();
        let result = send::retry(&self.node, id, pin);
        self.report(result);
    }

    fn act(&mut self, ctx: &egui::Context, row: &Row) {
        match row.status {
            Status::Pin => self.ask(&row.id, &format!("PIN shown on {}", row.peer), ""),
            Status::Done => {
                let copied = platform::copy(ctx, row.text.as_deref().unwrap_or_default());
                let copied = copied.and(Err::<(), _>("Copied".into()));
                self.report(copied);
            }
            Status::Waiting | Status::Busy | Status::Active => {
                let (node, id) = (self.node.clone(), row.id.clone());
                self.runtime.spawn(async move { send::cancel(&node, &id).await });
            }
            _ => self.retry(&row.id, None),
        }
    }

    fn scan(&mut self, ctx: &egui::Context) {
        let (node, scanning, ctx) = (self.node.clone(), self.scanning.clone(), ctx.clone());
        scanning.store(true, Relaxed);
        self.runtime.spawn(async move {
            discovery::scan(&node).await;
            scanning.store(false, Relaxed);
            ctx.request_repaint();
        });
    }

    fn save(&mut self, mut draft: Settings) -> Result<(), String> {
        draft.alias = draft.alias.trim().into();
        if draft.alias.is_empty() {
            return Err("Enter a name for this device".into());
        }
        std::fs::create_dir_all(&draft.save_dir).map_err(|e| format!("Can't save to that folder: {e}"))?;
        #[cfg(not(target_os = "android"))]
        if draft.share_menu != self.node.settings().share_menu {
            crate::share::set_menu(draft.share_menu);
        }
        self.node
            .save_settings(draft)
            .map_err(|e| format!("Could not store the settings: {e}"))
    }

    /* ---- drawing ---- */

    fn rows(&mut self, now: f64) -> Vec<Row> {
        let state = self.node.state();
        let rows: Vec<Row> = state
            .transfers
            .iter()
            .map(|t| Row {
                id: t.id.clone(),
                device: match (&t.job, &t.remote) {
                    (Some(job), _) => Some(job.to.clone()),
                    (_, remote) => remote.as_ref().map(|(device, _)| device.clone()),
                },
                incoming: t.incoming,
                peer: t.peer.clone(),
                status: t.status,
                title: title(t),
                count: t.count,
                total: t.total,
                done: t.done,
                error: t.error.clone(),
                text: t.text.clone(),
            })
            .collect();
        drop(state);
        self.rates
            .retain(|id, _| rows.iter().any(|r| r.id == *id && r.status == Status::Active));
        for row in rows.iter().filter(|r| r.status == Status::Active) {
            let rate = self.rates.entry(row.id.clone()).or_insert_with(|| Rate {
                done: row.done,
                at: now,
                speed: 0.0,
            });
            let seconds = now - rate.at;
            if seconds > 0.5 {
                let speed = row.done.saturating_sub(rate.done) as f64 / seconds;
                let speed = if rate.speed > 0.0 {
                    rate.speed * 0.7 + speed * 0.3
                } else {
                    speed
                };
                *rate = Rate {
                    done: row.done,
                    at: now,
                    speed,
                };
            }
        }
        rows
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        let alias = self.node.settings().alias;
        let name = Label::new(theme::muted(format!("Others see you as {alias}"))).truncate();
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::icon_button(ui, Icon::Settings, "Settings").clicked() {
                    self.dialog = Some(Dialog::Settings(self.node.settings()));
                }
                // Wayland doesn't tell apps that they were minimized, so Linux gets its own button.
                if cfg!(target_os = "linux")
                    && crate::TRAY.load(Relaxed)
                    && theme::icon_button(ui, Icon::Hide, "Hide in the tray").clicked()
                {
                    crate::hide();
                }
                if ui.available_width() < WIDE {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(theme::title("OxideSend"));
                        ui.add(name);
                    });
                } else {
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.label(theme::title("OxideSend"));
                        ui.add(name);
                    });
                }
            });
        });
    }

    fn request(&mut self, ui: &mut egui::Ui, row: &Row) {
        theme::panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let buttons = theme::button_width(ui, "Decline") + theme::button_width(ui, "Accept") + 24.0;
            let wide = ui.available_width() > buttons + 280.0;
            let text = |ui: &mut egui::Ui| {
                let question = format!("{} wants to send you {}", row.peer, files(row.count));
                ui.add(Label::new(theme::strong(question).size(theme::BODY + 2.0)).wrap());
                ui.add(Label::new(theme::muted(format!("{}, {}", row.title, size(row.total)))).truncate());
            };
            let mut answer = None;
            if wide {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(ui.available_width() - buttons);
                        text(ui);
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(theme::primary("Accept")).clicked() {
                            answer = Some(true);
                        }
                        if ui.button("Decline").clicked() {
                            answer = Some(false);
                        }
                    });
                });
            } else {
                text(ui);
                ui.add_space(4.0);
                ui.columns(2, |side| {
                    let size = vec2(side[0].available_width(), side[0].spacing().interact_size.y);
                    if side[0].add_sized(size, egui::Button::new("Decline")).clicked() {
                        answer = Some(false);
                    }
                    if side[1].add_sized(size, theme::primary("Accept")).clicked() {
                        answer = Some(true);
                    }
                });
            }
            if let Some(yes) = answer {
                self.node.answer(&row.id, yes);
            }
        });
    }

    fn ready(&self) -> bool {
        !self.tray.is_empty() || !self.message.trim().is_empty()
    }

    fn tray(&mut self, ui: &mut egui::Ui) {
        theme::panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let ready = self.ready();
            if ready || self.writing {
                let title = if ready { "Ready to send" } else { "New message" };
                theme::heading(ui, title, |ui| {
                    if ui.add(theme::quiet("Clear")).clicked() {
                        self.clear_tray();
                    }
                });
            } else {
                let hint = if ANDROID {
                    "Tap a device to send it files, or prepare something first."
                } else {
                    "Drop files here, or click a device to send it files."
                };
                ui.add(Label::new(RichText::new(hint).size(theme::BODY + 2.0)).wrap());
            }
            self.tray_items(ui);
            if ANDROID && !self.message.is_empty() {
                theme::well().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                        ui.add(Label::new(&self.message).wrap());
                    });
                });
            } else if self.writing {
                let edit = egui::TextEdit::multiline(&mut self.message).hint_text("Type or paste a message");
                let edit = edit
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .margin(Margin::symmetric(12, 10));
                let edit = ui.add(edit);
                if self.focus_message {
                    self.focus_message = false;
                    edit.request_focus();
                }
            }
            if ready {
                let next = if self.node.state().devices.is_empty() {
                    "It can go out as soon as a device shows up below."
                } else if ANDROID {
                    "Tap a device below to send it."
                } else {
                    "Click a device below to send it."
                };
                ui.add(Label::new(theme::muted(next)).wrap());
            }
            ui.horizontal_wrapped(|ui| {
                if ui.button(if ready { "Add files" } else { "Choose files" }).clicked() {
                    self.pick(None);
                }
                #[cfg(not(target_os = "android"))]
                if ui.button(if ready { "Add folder" } else { "Choose folder" }).clicked() {
                    platform::pick_folder(|path| platform::stage(vec![path], Event::Shared));
                }
                let write = match (ANDROID, self.message.is_empty()) {
                    (true, false) => "Edit message",
                    _ => "Write message",
                };
                if (ANDROID || !self.writing) && ui.button(write).clicked() {
                    if ANDROID {
                        let message = self.message.clone();
                        self.ask("message", "Message", &message);
                    } else {
                        self.writing = true;
                        self.focus_message = true;
                    }
                }
            });
        });
    }

    fn tray_items(&mut self, ui: &mut egui::Ui) {
        // Even an empty scroll area would take up space.
        if self.tray.is_empty() {
            return;
        }
        let mut remove = None;
        let list = egui::ScrollArea::vertical().id_salt("tray").max_height(180.0);
        list.show(ui, |ui| {
            for (i, picked) in self.tray.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::icon_button(ui, Icon::Close, &format!("Remove {}", picked.name)).clicked() {
                            remove = Some(i);
                        }
                        let total = size(picked.items.iter().map(|f| f.size).sum());
                        let count = picked.items.len();
                        ui.label(theme::muted(if count == 1 {
                            total
                        } else {
                            format!("{}, {total}", files(count))
                        }));
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(Label::new(&picked.name).truncate());
                        });
                    });
                });
            }
        });
        if let Some(i) = remove {
            self.tray.remove(i);
        }
    }

    fn nearby(&mut self, ui: &mut egui::Ui, rows: &[Row]) {
        theme::heading(ui, "Nearby", |ui| {
            if ui.add(theme::quiet("Add by address")).clicked() {
                self.ask("address", "IP address of the other device", "");
            }
            let scanning = self.scanning.load(Relaxed);
            let search = theme::quiet(if scanning { "Searching" } else { "Search again" });
            if ui.add_enabled(!scanning, search).clicked() {
                self.scan(ui.ctx());
            }
        });
        let mut devices: Vec<_> = self.node.state().devices.values().cloned().collect();
        devices.sort_by_key(|d| (d.info.alias.to_lowercase(), d.info.fingerprint.clone()));
        if devices.is_empty() {
            ui.label("Looking for devices");
            let text = "Open OxideSend or LocalSend on the other device. Both need to be on the same network.";
            ui.add(Label::new(theme::muted(text)).wrap());
            return;
        }
        ui.horizontal_wrapped(|ui| {
            for device in devices {
                let info = &device.info;
                let ip = device.ip.to_string();
                let model = info.device_model.as_deref().filter(|m| *m != info.alias).unwrap_or(&ip);
                let activity = activity(rows, &info.fingerprint);
                let look = theme::Device {
                    id: &info.fingerprint,
                    name: &info.alias,
                    detail: activity.as_ref().map_or(model, |(text, _)| text),
                    kind: info.device_type.as_deref(),
                    target: self.ready(),
                    progress: activity.as_ref().and_then(|(_, share)| *share),
                };
                if theme::device(ui, &look).clicked() {
                    self.tapped(&info.fingerprint);
                }
            }
        });
    }

    fn transfers_heading(&mut self, ui: &mut egui::Ui, rows: &[Row]) {
        theme::heading(ui, "Transfers", |ui| {
            if rows.iter().any(|r| r.status.finished()) && ui.add(theme::quiet("Clear finished")).clicked() {
                self.node.clear_finished();
            }
            let open = if ANDROID { "Downloads" } else { "Open folder" };
            if ui.add(theme::quiet(open)).clicked() {
                self.report(platform::show_folder(&self.node.settings().save_dir));
            }
        });
    }

    fn transfers(&mut self, ui: &mut egui::Ui, rows: &[Row]) {
        let rows: Vec<_> = rows.iter().filter(|r| r.status != Status::Asking).collect();
        if rows.is_empty() {
            ui.add(Label::new(theme::muted("Files you send and receive show up here.")).wrap());
        }
        for (i, row) in rows.into_iter().enumerate() {
            if i > 0 {
                ui.separator();
            }
            ui.push_id(&row.id, |ui| self.transfer(ui, row));
        }
    }

    fn transfer(&mut self, ui: &mut egui::Ui, row: &Row) {
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.horizontal(|ui| {
            let failed = matches!(row.status, Status::Failed | Status::Declined | Status::Cancelled);
            theme::badge(ui, row.incoming, row.color(), failed);
            let button = row.action().map_or(0.0, |text| theme::button_width(ui, text) + 8.0);
            ui.vertical(|ui| {
                ui.set_width(ui.available_width() - button);
                ui.add(Label::new(theme::strong(&row.title)).truncate());
                let speed = self.rates.get(&row.id).map_or(0.0, |r| r.speed);
                let color = if row.status == Status::Failed {
                    theme::WARNING
                } else {
                    theme::MUTED
                };
                ui.add(Label::new(RichText::new(row.describe(speed)).color(color)).wrap());
            });
            if row.action().is_some_and(|text| ui.button(text).clicked()) {
                self.act(ui.ctx(), row);
            }
        });
        if row.status == Status::Active {
            ui.add_space(4.0);
            theme::progress(ui, share(row.done, row.total));
        }
        if let Some(text) = &row.text {
            theme::well().show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                    ui.add(Label::new(text).wrap().selectable(!ANDROID));
                });
            });
        }
    }

    fn body(&mut self, ui: &mut egui::Ui, rows: &[Row]) {
        let area = ui.available_rect_before_wrap();
        if area.width() < WIDE {
            scroll("all").show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 14.0;
                self.tray(ui);
                self.nearby(ui, rows);
                if rows.iter().any(|r| r.status != Status::Asking) {
                    theme::panel().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        self.transfers_heading(ui, rows);
                        self.transfers(ui, rows);
                    });
                }
            });
            return;
        }
        let middle = area.left() + ((area.width() - GAP) * 0.53).round();
        let left = Rect::from_min_max(area.min, egui::pos2(middle, area.bottom()));
        let right = Rect::from_min_max(egui::pos2(middle + GAP, area.top()), area.max);
        ui.scope_builder(UiBuilder::new().max_rect(left), |ui| {
            scroll("left").show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 14.0;
                self.tray(ui);
                self.nearby(ui, rows);
            });
        });
        ui.scope_builder(UiBuilder::new().max_rect(right), |ui| {
            theme::panel().show(ui, |ui| {
                self.transfers_heading(ui, rows);
                scroll("transfers").show(ui, |ui| {
                    // Room for the scroll bar.
                    ui.set_max_width(ui.available_width() - 10.0);
                    self.transfers(ui, rows);
                });
            });
        });
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.dialog else { return };
        let mut done = None;
        let modal = egui::Modal::new(egui::Id::unique("dialog"))
            .frame(theme::dialog())
            .backdrop_color(Color32::from_black_alpha(120))
            .show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 72.0).min(400.0));
                ui.spacing_mut().item_spacing.y = 10.0;
                match dialog {
                    Dialog::Settings(draft) => settings(ui, draft, &self.node),
                    Dialog::Ask { title, text, .. } => {
                        let label = ui.label(title.as_str());
                        let field = ui.add(field(text)).labelled_by(label.id);
                        if ui.memory(|m| m.focused().is_none()) {
                            field.request_focus();
                        }
                    }
                }
                ui.add_space(4.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let ok = match dialog {
                        Dialog::Settings(_) => "Save",
                        Dialog::Ask { .. } => "Continue",
                    };
                    if ui.add(theme::primary(ok)).clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        done = Some(true);
                    }
                    if ui.add(theme::quiet("Cancel")).clicked() {
                        done = Some(false);
                    }
                });
            });
        match done.or(modal.should_close().then_some(false)) {
            None => {}
            Some(false) => self.dialog = None,
            Some(true) => match self.dialog.take() {
                Some(Dialog::Settings(draft)) => {
                    let saved = self.save(draft.clone());
                    if saved.is_err() {
                        self.dialog = Some(Dialog::Settings(draft));
                    }
                    self.report(saved);
                }
                Some(Dialog::Ask { tag, text, .. }) if !text.trim().is_empty() => self.answered(&tag, text),
                _ => {}
            },
        }
    }

    fn show_notice(&mut self, ctx: &egui::Context, bottom: f32) {
        let now = ctx.input(|i| i.time);
        self.notice.take_if(|(_, since)| now - *since > NOTICE_SECONDS);
        let Some((text, _)) = &self.notice else { return };
        egui::Area::new(egui::Id::unique("notice"))
            .order(egui::Order::Tooltip)
            .anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -bottom - 12.0))
            .show(ctx, |ui| {
                theme::well().fill(theme::TEXT).show(ui, |ui| {
                    ui.set_max_width(ctx.content_rect().width() - 72.0);
                    ui.add(Label::new(RichText::new(text).color(theme::SURFACE)).wrap());
                });
            });
    }
}

fn field(text: &mut String) -> egui::TextEdit<'_> {
    egui::TextEdit::singleline(text)
        .desired_width(f32::INFINITY)
        .margin(Margin::symmetric(12, 8))
}

fn settings(ui: &mut egui::Ui, draft: &mut Settings, node: &Node) {
    ui.label(theme::title("Settings"));
    let label = ui.label("Name of this device");
    #[cfg(target_os = "android")]
    if ui.button(&draft.alias).labelled_by(label.id).clicked() {
        if let Err(e) = platform::ask_text("alias", "Name of this device", &draft.alias) {
            post(Event::Notice(e));
        }
    }
    #[cfg(not(target_os = "android"))]
    ui.add(field(&mut draft.alias)).labelled_by(label.id);

    ui.label("Received files go to");
    ui.add(Label::new(theme::muted(draft.save_dir.to_string_lossy())).wrap());
    #[cfg(not(target_os = "android"))]
    if ui.button("Change folder").clicked() {
        platform::pick_folder(|path| post(Event::SaveFolder(path)));
    }

    ui.checkbox(&mut draft.auto_accept, "Accept files without asking");
    let small = |ui: &mut egui::Ui, text: String| ui.add(Label::new(theme::muted(text).size(theme::SMALL)).wrap());
    small(ui, "Anyone on your network can then save files to this device.".into());
    #[cfg(not(target_os = "android"))]
    ui.checkbox(&mut draft.share_menu, "Show OxideSend in the file manager's menu");
    #[cfg(target_os = "android")]
    {
        ui.checkbox(&mut draft.background, "Keep receiving in the background");
        small(ui, "Android shows a permanent notification for this.".into());
    }

    let addresses: Vec<_> = discovery::interfaces()
        .iter()
        .map(|ip| format!("{ip}:{}", node.port))
        .collect();
    let addresses = if addresses.is_empty() {
        "not connected".into()
    } else {
        addresses.join(", ")
    };
    small(ui, format!("Address of this device: {addresses}"));
    if node.port != oxidesend_core::protocol::PORT {
        let note = "Another app, probably LocalSend, uses the usual port. Devices still find you, but typing in your address needs the port shown above.";
        small(ui, note.into());
    }
}

/// The app outlives its window.
pub struct Window<'a>(pub &'a mut App);

impl eframe::App for Window<'_> {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.0.follow_window(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.0.show(ui);
    }
}

impl App {
    fn show(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.receive(&ctx);
        theme::backdrop(ui.painter(), ctx.content_rect());
        let rows = self.rows(ctx.input(|i| i.time));
        let [left, top, right, bottom] = self.insets.map(|v| v / ctx.pixels_per_point());
        let edge = |inset: f32, gap: f32| (inset + gap).min(127.0) as i8;
        let side = if ctx.content_rect().width() < WIDE { 16.0 } else { 24.0 };
        let margin = Margin {
            left: edge(left, side),
            top: edge(top, 14.0),
            right: edge(right, side),
            bottom: edge(bottom, 14.0),
        };
        egui::Frame::new().inner_margin(margin).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 14.0;
            self.header(ui);
            let asking: Vec<_> = rows.iter().filter(|r| r.status == Status::Asking).collect();
            if !asking.is_empty() {
                let limit = ui.available_height() * 0.5;
                egui::ScrollArea::vertical()
                    .id_salt("asking")
                    .max_height(limit)
                    .show(ui, |ui| {
                        for row in asking {
                            self.request(ui, row);
                        }
                    });
            }
            ui.spacing_mut().item_spacing.y = 8.0;
            self.body(ui, &rows);
        });
        self.dialogs(&ctx);
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            theme::drop_target(&ctx);
        }
        self.show_notice(&ctx, bottom);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_times_read_naturally() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(999), "999 B");
        assert_eq!(size(1_500_000), "1.5 MB");
        assert_eq!(size(42_300_000_000), "42.3 GB");
        assert_eq!(time_left(12.2), "13 s left");
        assert_eq!(time_left(90.0), "2 min left");
        assert_eq!(time_left(7000.0), "1 h 57 min left");
    }
}

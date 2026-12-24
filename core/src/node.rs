//! Shared state: who is nearby, what is moving, and the user's settings.
use crate::files::Item;
use crate::protocol::{Info, PORT};
use crate::server::Session;
use crate::tls::Identity;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use std::{fs, io};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

const DEVICE_TTL: Duration = Duration::from_secs(50);
const HISTORY: usize = 100;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub alias: String,
    pub save_dir: PathBuf,
    pub auto_accept: bool,
}

#[derive(Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    /// Incoming, the user has not answered yet.
    Asking,
    /// Outgoing, the other side has not answered yet.
    Waiting,
    /// Outgoing, the other side is in another session; we keep trying.
    Busy,
    /// Outgoing, the other side wants a PIN.
    Pin,
    Active,
    Done,
    Declined,
    Cancelled,
    Failed,
}

impl Status {
    pub fn finished(self) -> bool {
        matches!(
            self,
            Self::Pin | Self::Done | Self::Declined | Self::Cancelled | Self::Failed
        )
    }
}

pub struct Job {
    pub to: String,
    pub items: Vec<Item>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Transfer {
    pub id: String,
    pub incoming: bool,
    pub peer: String,
    pub peer_kind: Option<String>,
    pub status: Status,
    pub names: Vec<String>,
    pub count: usize,
    pub total: u64,
    pub done: u64,
    pub error: Option<String>,
    pub text: Option<String>,
    #[serde(skip)]
    pub cancel: CancellationToken,
    #[serde(skip)]
    pub answer: Option<oneshot::Sender<bool>>,
    #[serde(skip)]
    pub job: Option<Arc<Job>>,
    /// Peer fingerprint and session id, so either side can cancel.
    #[serde(skip)]
    pub remote: Option<(String, String)>,
}

impl Transfer {
    pub fn new(id: String, incoming: bool, peer: &Info, status: Status) -> Self {
        Self {
            id,
            incoming,
            peer: peer.alias.clone(),
            peer_kind: peer.device_type.clone(),
            status,
            names: vec![],
            count: 0,
            total: 0,
            done: 0,
            error: None,
            text: None,
            cancel: CancellationToken::new(),
            answer: None,
            job: None,
            remote: None,
        }
    }

    pub fn describe<'a>(mut self, files: impl Iterator<Item = (&'a str, u64)>) -> Self {
        for (name, size) in files {
            if self.names.len() < 3 {
                self.names.push(name.into());
            }
            self.count += 1;
            self.total = self.total.saturating_add(size);
        }
        self
    }
}

#[derive(Clone)]
pub struct Device {
    pub info: Info,
    pub ip: IpAddr,
    seen: Instant,
    /// Found without multicast, so silence says nothing about whether it is still there.
    sticky: bool,
}

impl Device {
    pub fn url(&self, path: &str) -> String {
        let scheme = if self.info.protocol == "http" {
            "http"
        } else {
            "https"
        };
        format!(
            "{scheme}://{}{path}",
            std::net::SocketAddr::new(self.ip, self.info.port)
        )
    }
}

#[derive(Default)]
pub struct State {
    pub devices: HashMap<String, Device>,
    pub transfers: Vec<Transfer>,
    pub sessions: HashMap<String, Arc<Session>>,
}

impl State {
    pub fn transfer(&mut self, id: &str) -> Option<&mut Transfer> {
        self.transfers.iter_mut().find(|t| t.id == id)
    }
}

pub type Opener = Box<dyn Fn(&str) -> io::Result<fs::File> + Send + Sync>;

pub struct Config {
    pub dir: PathBuf,
    pub defaults: Settings,
    pub device_model: String,
    pub device_type: String,
    /// Opens a `Source::File`; Android needs its content resolver for this.
    pub open: Opener,
}

pub struct Node {
    pub config: Config,
    pub identity: Identity,
    pub port: u16,
    settings: Mutex<Settings>,
    state: Mutex<State>,
    dirty: AtomicBool,
}

impl Node {
    pub fn new(config: Config, port: u16) -> io::Result<Self> {
        fs::create_dir_all(&config.dir)?;
        let identity = Identity::load_or_create(&config.dir.join("identity.json"))?;
        let settings = fs::read(config.dir.join("settings.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_else(|| config.defaults.clone());
        Ok(Self {
            config,
            identity,
            port,
            settings: Mutex::new(settings),
            state: Mutex::default(),
            dirty: AtomicBool::new(true),
        })
    }

    pub fn settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }

    pub fn save_settings(&self, new: Settings) -> io::Result<()> {
        fs::write(
            self.config.dir.join("settings.json"),
            serde_json::to_vec_pretty(&new)?,
        )?;
        *self.settings.lock().unwrap() = new;
        self.touch();
        Ok(())
    }

    pub fn info(&self) -> Info {
        Info {
            alias: self.settings().alias,
            version: "2.1".into(),
            device_model: Some(self.config.device_model.clone()),
            device_type: Some(self.config.device_type.clone()),
            fingerprint: self.identity.fingerprint(),
            port: self.port,
            protocol: "https".into(),
            download: false,
            announce: None,
        }
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    pub fn touch(&self) {
        self.dirty.store(true, Ordering::Relaxed);
    }

    /// True once after every change; the UI polls this instead of getting an event per chunk.
    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::Relaxed)
    }

    /// Everything the UI shows.
    pub fn snapshot(&self) -> serde_json::Value {
        let settings = self.settings();
        let state = self.state();
        let mut devices: Vec<_> = state.devices.values().collect();
        devices.sort_by_key(|d| (d.info.alias.to_lowercase(), d.info.fingerprint.clone()));
        let devices: Vec<_> = devices
            .iter()
            .map(|d| {
                serde_json::json!({
                    "id": d.info.fingerprint, "alias": d.info.alias, "kind": d.info.device_type,
                    "model": d.info.device_model, "ip": d.ip,
                })
            })
            .collect();
        serde_json::json!({
            "settings": settings, "devices": devices, "transfers": state.transfers,
            "defaultPort": self.port == PORT,
        })
    }

    pub fn seen(&self, mut info: Info, ip: IpAddr, sticky: bool) {
        if info.fingerprint.is_empty() || info.fingerprint == self.identity.fingerprint() {
            return;
        }
        if info.port == 0 {
            info.port = PORT;
        }
        let mut state = self.state();
        let sticky = sticky
            || state
                .devices
                .get(&info.fingerprint)
                .is_some_and(|d| d.sticky);
        state.devices.insert(
            info.fingerprint.clone(),
            Device {
                info,
                ip,
                seen: Instant::now(),
                sticky,
            },
        );
        drop(state);
        self.touch();
    }

    pub fn expire_devices(&self) {
        let mut state = self.state();
        let before = state.devices.len();
        state
            .devices
            .retain(|_, d| d.sticky || d.seen.elapsed() < DEVICE_TTL);
        if state.devices.len() != before {
            self.touch();
        }
    }

    pub fn device(&self, fingerprint: &str) -> Option<Device> {
        self.state().devices.get(fingerprint).cloned()
    }

    /// Newest first; old finished entries fall off the end.
    pub fn add_transfer(&self, transfer: Transfer) {
        let mut state = self.state();
        state.transfers.insert(0, transfer);
        while state.transfers.len() > HISTORY {
            match state.transfers.iter().rposition(|t| t.status.finished()) {
                Some(i) => state.transfers.remove(i),
                None => break,
            };
        }
        self.touch();
    }

    pub fn update(&self, id: &str, change: impl FnOnce(&mut Transfer)) {
        if let Some(t) = self.state().transfer(id).filter(|t| !t.status.finished()) {
            change(t);
            self.touch();
        }
    }

    /// The first final status wins. Returns whether this call was the one that ended it.
    pub fn finish(&self, id: &str, status: Status, error: Option<String>) -> bool {
        let mut ended = false;
        self.update(id, |t| {
            t.status = status;
            t.error = error;
            t.answer = None;
            ended = true;
        });
        ended
    }

    pub fn answer(&self, id: &str, accept: bool) {
        self.update(id, |t| {
            if let Some(answer) = t.answer.take() {
                let _ = answer.send(accept);
            }
        });
    }

    /// Ends a transfer locally. Returns what is needed to tell the other side.
    pub fn cancel(&self, id: &str) -> Option<(Device, String)> {
        let mut found = None;
        self.update(id, |t| {
            t.status = Status::Cancelled;
            t.answer = None;
            t.cancel.cancel();
            found = Some(t.remote.clone());
        });
        let (fingerprint, session) = found??;
        Some((self.device(&fingerprint)?, session))
    }

    pub fn clear_finished(&self) {
        self.state().transfers.retain(|t| !t.status.finished());
        self.touch();
    }
}

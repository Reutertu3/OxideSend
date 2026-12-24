//! Sending side. Uploads have no overall time limit; dropped connections resume where they stopped.
use crate::files::{Item, Source};
use crate::node::{Device, Job, Node, Status, Transfer};
use crate::protocol::*;
use crate::tls;
use futures_util::StreamExt;
use reqwest::{Body, Client, StatusCode};
use std::collections::HashMap;
use std::io::{Seek, SeekFrom};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio_util::io::ReaderStream;

const CONNECT: Duration = Duration::from_secs(5);
const STALL: Duration = Duration::from_secs(30);
/// Failed attempts in a row, without a single new byte arriving, before giving up.
const ATTEMPTS: u32 = 8;

type End = (Status, Option<String>);

fn failed(message: impl Into<String>) -> End {
    (Status::Failed, Some(message.into()))
}

/// Starts sending in the background and returns the transfer id.
pub fn send(node: &Arc<Node>, to: &str, items: Vec<Item>) -> Result<String, String> {
    if items.is_empty() {
        return Err("There is nothing to send in that folder".into());
    }
    start(
        node,
        Arc::new(Job {
            to: to.into(),
            items,
        }),
        None,
    )
}

/// Runs a finished job again, for example with the PIN the other side asked for.
pub fn retry(node: &Arc<Node>, id: &str, pin: Option<String>) -> Result<(), String> {
    let job = {
        let mut state = node.state();
        let t = state.transfer(id).filter(|t| t.status.finished());
        t.and_then(|t| t.job.clone())
            .ok_or("That transfer can't be sent again")?
    };
    start(node, job, pin)?;
    node.state().transfers.retain(|t| t.id != id);
    Ok(())
}

fn start(node: &Arc<Node>, job: Arc<Job>, pin: Option<String>) -> Result<String, String> {
    let device = node
        .device(&job.to)
        .ok_or("That device is no longer nearby")?;
    let id = uuid::Uuid::new_v4().to_string();
    let mut transfer = Transfer::new(id.clone(), false, &device.info, Status::Waiting);
    if let [Item {
        source: Source::Text(text),
        ..
    }] = &job.items[..]
    {
        transfer.text = Some(text.clone());
    } else {
        transfer = transfer.describe(job.items.iter().map(|i| (i.name.as_str(), i.size)));
    }
    transfer.job = Some(job.clone());
    let cancelled = transfer.cancel.clone();
    node.add_transfer(transfer);
    let (node, task_id) = (node.clone(), id.clone());
    tokio::spawn(async move {
        tokio::select! {
            _ = cancelled.cancelled() => {}
            result = run(&node, &task_id, &job, device, pin) => {
                let (status, error) = result.err().unwrap_or((Status::Done, None));
                node.finish(&task_id, status, error);
            }
        }
    });
    Ok(id)
}

pub async fn cancel(node: &Node, id: &str) {
    if let Some((device, session)) = node.cancel(id) {
        let request = client(&device)
            .post(device.url("/api/localsend/v2/cancel"))
            .query(&[("sessionId", session)]);
        let _ = request.timeout(CONNECT).send().await;
    }
}

fn client(device: &Device) -> Client {
    tls::client(Some(device.info.fingerprint.clone()), CONNECT)
}

async fn run(
    node: &Node,
    id: &str,
    job: &Job,
    device: Device,
    pin: Option<String>,
) -> Result<(), End> {
    let http = client(&device);
    let files: HashMap<String, FileMeta> = job
        .items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let meta = FileMeta {
                id: i.to_string(),
                file_name: item.name.clone(),
                size: item.size,
                file_type: mime_guess::from_path(&item.name)
                    .first_or_octet_stream()
                    .to_string(),
                sha256: None,
                preview: match &item.source {
                    Source::Text(text) => Some(text.clone()),
                    Source::File(_) => None,
                },
            };
            (i.to_string(), meta)
        })
        .collect();
    let request = PrepareRequest {
        info: node.info(),
        files,
    };
    let pin: Vec<_> = pin.iter().map(|p| ("pin", p)).collect();

    let session: PrepareResponse = loop {
        let url = device.url("/api/localsend/v2/prepare-upload");
        let reply = http.post(url).query(&pin).json(&request).send().await;
        let reply = reply.map_err(|_| {
            failed("Could not reach the device. Check that it's on the same network")
        })?;
        match reply.status() {
            StatusCode::OK => {
                break reply
                    .json()
                    .await
                    .map_err(|_| failed("The device sent an answer we don't understand"))?
            }
            StatusCode::NO_CONTENT => return Ok(()),
            StatusCode::UNAUTHORIZED => {
                return Err((
                    Status::Pin,
                    (!pin.is_empty()).then(|| "That PIN was not correct".into()),
                ));
            }
            StatusCode::FORBIDDEN => return Err((Status::Declined, None)),
            // LocalSend handles one session at a time. Queue instead of making the user try again.
            StatusCode::CONFLICT => {
                node.update(id, |t| t.status = Status::Busy);
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            StatusCode::TOO_MANY_REQUESTS => {
                return Err(failed("Too many attempts. Wait a moment, then try again"))
            }
            other => return Err(failed(format!("The device refused the transfer ({other})"))),
        }
    };
    node.update(id, |t| {
        t.status = Status::Active;
        t.remote = Some((job.to.clone(), session.session_id.clone()));
        // The other side may have picked only some of the files.
        t.total = job
            .items
            .iter()
            .enumerate()
            .filter(|(i, _)| session.files.contains_key(&i.to_string()))
            .map(|(_, f)| f.size)
            .sum();
    });

    let mut base = 0;
    for (i, item) in job.items.iter().enumerate() {
        let key = i.to_string();
        if let Some(token) = session.files.get(&key) {
            let query = [
                ("sessionId", session.session_id.as_str()),
                ("fileId", &key),
                ("token", token),
            ];
            let upload = Upload {
                node,
                id,
                http: &http,
                query,
                item,
                base,
                sent: Default::default(),
            };
            if let Err(message) = upload.run(device.clone()).await {
                // Free the other side right away instead of leaving it waiting.
                let device = node.device(&job.to).unwrap_or(device);
                let url = device.url("/api/localsend/v2/cancel");
                let _ = http
                    .post(url)
                    .query(&query[..1])
                    .timeout(CONNECT)
                    .send()
                    .await;
                return Err(failed(message));
            }
            base += item.size;
        }
    }
    Ok(())
}

enum Failure {
    Retry(String),
    Fatal(String),
}

struct Upload<'a> {
    node: &'a Node,
    id: &'a str,
    http: &'a Client,
    query: [(&'a str, &'a str); 3],
    item: &'a Item,
    /// Bytes of the files before this one.
    base: u64,
    sent: Arc<AtomicU64>,
}

impl Upload<'_> {
    async fn run(&self, mut device: Device) -> Result<(), String> {
        let (mut offset, mut best, mut failures) = (0, 0, 0u32);
        loop {
            let Err(failure) = self.attempt(&device, offset).await else {
                return Ok(());
            };
            let mut why = match failure {
                Failure::Fatal(why) => return Err(why),
                Failure::Retry(why) => why,
            };
            // Find out where to continue before sending anything again.
            offset = loop {
                failures += 1;
                if failures > ATTEMPTS {
                    return Err(format!("{}: {why}", self.item.name));
                }
                tokio::time::sleep(Duration::from_millis(250 << failures.min(6))).await;
                // The device may have come back under a new address.
                device = self.node.device(&device.info.fingerprint).unwrap_or(device);
                let url = device.url("/api/oxidesend/v1/offset");
                match self
                    .http
                    .get(url)
                    .query(&self.query)
                    .timeout(STALL)
                    .send()
                    .await
                {
                    Ok(r) if r.status() == StatusCode::OK => match r.json::<Offset>().await {
                        Ok(o) => break o.offset.min(self.item.size),
                        Err(e) => why = e.to_string(),
                    },
                    Ok(r) if r.status() == StatusCode::FORBIDDEN => {
                        return Err("The other device ended the transfer".into())
                    }
                    // LocalSend itself has no resume; start this file over.
                    Ok(_) => break 0,
                    Err(_) => why = "the connection was lost".into(),
                }
            };
            if offset > best {
                (best, failures) = (offset, 0);
            }
        }
    }

    async fn attempt(&self, device: &Device, offset: u64) -> Result<(), Failure> {
        let length = self.item.size - offset;
        let body = match &self.item.source {
            Source::Text(text) => Body::from(text.as_bytes()[offset as usize..].to_vec()),
            Source::File(path) => {
                let open = || -> std::io::Result<_> {
                    let mut file = (self.node.config.open)(path)?;
                    file.seek(SeekFrom::Start(offset))?;
                    Ok(tokio::fs::File::from_std(file))
                };
                let file = open().map_err(|e| {
                    Failure::Fatal(format!("Could not read {}: {e}", self.item.name))
                })?;
                let sent = self.sent.clone();
                sent.store(offset, Relaxed);
                Body::wrap_stream(
                    ReaderStream::with_capacity(file.take(length), 256 << 10).inspect(
                        move |chunk| {
                            if let Ok(bytes) = chunk {
                                sent.fetch_add(bytes.len() as u64, Relaxed);
                            }
                        },
                    ),
                )
            }
        };
        let mut request = self
            .http
            .post(device.url("/api/localsend/v2/upload"))
            .query(&self.query);
        if offset > 0 {
            request = request.query(&[("offset", offset)]);
        }
        let reply = request
            .header(reqwest::header::CONTENT_LENGTH, length)
            .body(body)
            .send();
        tokio::pin!(reply);

        let mut tick = tokio::time::interval(Duration::from_millis(200));
        let (mut last, mut moved) = (offset, tokio::time::Instant::now());
        let reply = loop {
            tokio::select! {
                reply = &mut reply => break reply,
                _ = tick.tick() => {
                    let sent = self.sent.load(Relaxed);
                    if sent != last {
                        (last, moved) = (sent, tokio::time::Instant::now());
                        self.node.update(self.id, |t| t.done = self.base + sent);
                    }
                    // After the last byte the receiver may still be flushing to a slow disk.
                    let patience = if sent >= self.item.size { STALL * 10 } else { STALL };
                    if moved.elapsed() > patience {
                        return Err(Failure::Retry("the connection stalled".into()));
                    }
                }
            }
        };
        let reply = reply.map_err(|_| Failure::Retry("the connection was lost".into()))?;
        let status = reply.status();
        if status.is_success() {
            self.node
                .update(self.id, |t| t.done = self.base + self.item.size);
            return Ok(());
        }
        let message = reply.text().await.unwrap_or_default();
        let message = if message.is_empty() {
            format!("the device answered {status}")
        } else {
            message
        };
        Err(
            if status == StatusCode::INTERNAL_SERVER_ERROR
                || status == StatusCode::UNPROCESSABLE_ENTITY
            {
                Failure::Retry(message)
            } else {
                Failure::Fatal(message)
            },
        )
    }
}

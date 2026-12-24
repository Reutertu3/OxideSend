//! Receiving side. Every sender gets its own session, so nothing ever blocks the next transfer.
use crate::files::{place, safe_relative};
use crate::node::{Node, Status, Transfer};
use crate::protocol::*;
use axum::body::Body;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::StreamExt;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncSeekExt, AsyncWriteExt, BufWriter};
use tokio::sync::{oneshot, watch};

/// A connection that delivers nothing for this long is dead; the sender may resume.
const STALL: Duration = Duration::from_secs(30);
/// How long an interrupted session stays resumable.
const RESUME_WINDOW: Duration = Duration::from_secs(120);

type Shared = Arc<Node>;

pub struct Session {
    files: HashMap<String, Incoming>,
    active: Mutex<Instant>,
}

struct Incoming {
    meta: FileMeta,
    token: String,
    target: PathBuf,
    part: PathBuf,
    received: AtomicU64,
    complete: AtomicBool,
    /// Held by the connection writing the file.
    writer: tokio::sync::Mutex<()>,
    /// Bumped by each new connection; tells the previous writer to let go.
    epoch: watch::Sender<u64>,
}

pub async fn serve(node: Shared, listener: std::net::TcpListener) -> std::io::Result<()> {
    let tls = node
        .identity
        .server_config()
        .map_err(std::io::Error::other)?;
    let tls = axum_server::tls_rustls::RustlsConfig::from_config(Arc::new(tls));
    let app = Router::new()
        .route(
            "/api/localsend/v2/info",
            get(|State(n): State<Shared>| async move { Json(n.info()) }),
        )
        .route("/api/localsend/v2/register", post(register))
        // Metadata for many thousands of files is larger than axum's 2 MB default.
        .route(
            "/api/localsend/v2/prepare-upload",
            post(prepare).layer(DefaultBodyLimit::max(32 << 20)),
        )
        .route("/api/localsend/v2/upload", post(upload))
        .route("/api/localsend/v2/cancel", post(cancel))
        .route("/api/oxidesend/v1/offset", get(offset))
        .with_state(node);
    axum_server::from_tcp_rustls(listener, tls)
        .serve(app.into_make_service_with_connect_info::<SocketAddr>())
        .await
}

async fn register(
    State(node): State<Shared>,
    ConnectInfo(from): ConnectInfo<SocketAddr>,
    Json(peer): Json<Info>,
) -> Json<Info> {
    node.seen(peer, from.ip(), false);
    Json(node.info())
}

/// Marks an unanswered request as cancelled when the sender hangs up and axum drops the handler.
struct Unanswered<'a>(&'a Node, &'a str);
impl Drop for Unanswered<'_> {
    fn drop(&mut self) {
        let asking = self
            .0
            .state()
            .transfer(self.1)
            .is_some_and(|t| t.status == Status::Asking);
        if asking {
            self.0.finish(
                self.1,
                Status::Cancelled,
                Some("The sender withdrew the request".into()),
            );
        }
    }
}

async fn prepare(
    State(node): State<Shared>,
    ConnectInfo(from): ConnectInfo<SocketAddr>,
    Json(request): Json<PrepareRequest>,
) -> Response {
    let PrepareRequest { info, files } = request;
    if files.is_empty() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    node.seen(info.clone(), from.ip(), false);
    let id = uuid::Uuid::new_v4().to_string();

    if files.len() == 1 {
        let file = files.values().next().unwrap();
        if let Some(text) = file
            .preview
            .clone()
            .filter(|_| file.file_type.starts_with("text"))
        {
            let mut message = Transfer::new(id, true, &info, Status::Done);
            message.text = Some(text);
            node.add_transfer(message);
            return StatusCode::NO_CONTENT.into_response();
        }
    }

    let settings = node.settings();
    let (answer, answered) = oneshot::channel();
    let status = if settings.auto_accept {
        Status::Active
    } else {
        Status::Asking
    };
    let mut transfer = Transfer::new(id.clone(), true, &info, status)
        .describe(files.values().map(|f| (f.file_name.as_str(), f.size)));
    transfer.answer = Some(answer);
    transfer.remote = Some((info.fingerprint.clone(), id.clone()));
    let cancelled = transfer.cancel.clone();
    node.add_transfer(transfer);

    if !settings.auto_accept {
        let guard = Unanswered(&node, &id);
        match answered.await {
            Ok(true) => node.update(&id, |t| t.status = Status::Active),
            Ok(false) => {
                node.finish(&id, Status::Declined, None);
            }
            Err(_) => {}
        }
        drop(guard);
        if cancelled.is_cancelled()
            || node
                .state()
                .transfer(&id)
                .is_none_or(|t| t.status != Status::Active)
        {
            return StatusCode::FORBIDDEN.into_response();
        }
    }

    let files: HashMap<String, Incoming> = files
        .into_iter()
        .map(|(key, meta)| {
            let target = settings.save_dir.join(safe_relative(&meta.file_name));
            let token = uuid::Uuid::new_v4().to_string();
            // Not derived from the token: file names on shared storage are visible to other apps.
            let name = format!(
                "{}.{:.8}.part",
                target.file_name().unwrap_or_default().to_string_lossy(),
                uuid::Uuid::new_v4().simple()
            );
            let file = Incoming {
                part: target.with_file_name(name),
                target,
                token,
                meta,
                received: AtomicU64::new(0),
                complete: AtomicBool::new(false),
                writer: Default::default(),
                epoch: watch::channel(0).0,
            };
            (key, file)
        })
        .collect();
    let response = PrepareResponse {
        session_id: id.clone(),
        files: files
            .iter()
            .map(|(key, f)| (key.clone(), f.token.clone()))
            .collect(),
    };
    let session = Arc::new(Session {
        files,
        active: Mutex::new(Instant::now()),
    });
    node.state().sessions.insert(id.clone(), session.clone());
    tokio::spawn(supervise(node, id, session, cancelled));
    Json(response).into_response()
}

/// Ends sessions whose sender went away, then forgets them and removes partial files.
async fn supervise(
    node: Shared,
    id: String,
    session: Arc<Session>,
    cancelled: tokio_util::sync::CancellationToken,
) {
    loop {
        tokio::select! {
            _ = cancelled.cancelled() => break,
            _ = tokio::time::sleep(Duration::from_secs(5)) => {}
        }
        // Completed sessions linger too, so a sender that missed the last reply can ask again.
        if session.active.lock().unwrap().elapsed() > RESUME_WINDOW {
            break;
        }
    }
    node.finish(
        &id,
        Status::Failed,
        Some("The connection was lost and the sender did not come back".into()),
    );
    node.state().sessions.remove(&id);
    cancelled.cancel();
    for file in session.files.values().filter(|f| !f.complete.load(Relaxed)) {
        let _writer = file.writer.lock().await;
        let _ = tokio::fs::remove_file(&file.part).await;
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileQuery {
    session_id: String,
    file_id: String,
    token: String,
    #[serde(default)]
    offset: u64,
}

impl Session {
    fn file(&self, query: &FileQuery) -> Option<&Incoming> {
        *self.active.lock().unwrap() = Instant::now();
        self.files
            .get(&query.file_id)
            .filter(|f| f.token == query.token)
    }
}

fn session(node: &Node, id: &str) -> Option<Arc<Session>> {
    node.state().sessions.get(id).cloned()
}

async fn offset(State(node): State<Shared>, Query(query): Query<FileQuery>) -> Response {
    let Some(session) = session(&node, &query.session_id) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let Some(file) = session.file(&query) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    file.epoch.send_modify(|e| *e += 1);
    let _writer = file.writer.lock().await;
    let offset = if file.complete.load(Relaxed) {
        file.meta.size
    } else {
        tokio::fs::metadata(&file.part)
            .await
            .map(|m| m.len())
            .unwrap_or(0)
    };
    Json(Offset { offset }).into_response()
}

async fn upload(
    State(node): State<Shared>,
    Query(query): Query<FileQuery>,
    body: Body,
) -> Response {
    let Some(session) = session(&node, &query.session_id) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let Some(file) = session.file(&query) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    match receive(&node, &query, &session, file, body).await {
        Ok(()) => StatusCode::OK.into_response(),
        Err((status, message)) => {
            // Disk problems will not go away on retry; a dropped connection may.
            if status == StatusCode::INSUFFICIENT_STORAGE {
                node.finish(&query.session_id, Status::Failed, Some(message.clone()));
                if let Some(t) = node.state().transfer(&query.session_id) {
                    t.cancel.cancel();
                }
            }
            (status, message).into_response()
        }
    }
}

async fn receive(
    node: &Node,
    query: &FileQuery,
    session: &Session,
    file: &Incoming,
    body: Body,
) -> Result<(), (StatusCode, String)> {
    let disk = |e: std::io::Error| {
        (
            StatusCode::INSUFFICIENT_STORAGE,
            format!("Could not save {}: {e}", file.meta.file_name),
        )
    };
    let retry = |why: &str| (StatusCode::INTERNAL_SERVER_ERROR, why.to_string());

    file.epoch.send_modify(|e| *e += 1);
    let mut newer = file.epoch.subscribe();
    let _writer = file.writer.lock().await;
    if file.complete.load(Relaxed) {
        return Ok(());
    }
    if let Some(dir) = file.part.parent() {
        tokio::fs::create_dir_all(dir).await.map_err(disk)?;
    }
    let mut out = tokio::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&file.part)
        .await
        .map_err(disk)?;
    if out.metadata().await.map_err(disk)?.len() < query.offset {
        return Err(retry("Offset is past the received data"));
    }
    out.set_len(query.offset).await.map_err(disk)?;
    out.seek(std::io::SeekFrom::Start(query.offset))
        .await
        .map_err(disk)?;
    let mut out = BufWriter::with_capacity(1 << 20, out);

    let mut received = query.offset;
    let mut body = body.into_data_stream();
    let interrupted = loop {
        file.received.store(received, Relaxed);
        let done = session
            .files
            .values()
            .map(|f| f.received.load(Relaxed))
            .sum();
        node.update(&query.session_id, |t| t.done = done);
        *session.active.lock().unwrap() = Instant::now();

        let chunk = tokio::select! {
            _ = newer.changed() => break Some("Replaced by a newer connection"),
            chunk = tokio::time::timeout(STALL, body.next()) => chunk,
        };
        match chunk {
            Ok(Some(Ok(bytes))) => {
                received += bytes.len() as u64;
                if received > file.meta.size {
                    return Err((StatusCode::BAD_REQUEST, "More data than announced".into()));
                }
                out.write_all(&bytes).await.map_err(disk)?;
            }
            Ok(None) => break None,
            _ => break Some("Connection lost"),
        }
        if !matches!(node.state().transfer(&query.session_id), Some(t) if t.status == Status::Active)
        {
            break Some("Cancelled");
        }
    };
    out.flush().await.map_err(disk)?;
    drop(out);
    if let Some(why) = interrupted {
        return Err(retry(why));
    }
    if received != file.meta.size {
        return Err(retry("The file ended early"));
    }

    if let Some(want) = file.meta.sha256.clone().filter(|s| !s.is_empty()) {
        let part = file.part.clone();
        let got = tokio::task::spawn_blocking(move || {
            let mut hash = Sha256::new();
            std::io::copy(&mut std::fs::File::open(part)?, &mut hash)
                .map(|_| crate::tls::hex(&hash.finalize()))
        });
        if !got
            .await
            .map_err(std::io::Error::other)
            .and_then(|r| r)
            .map_err(disk)?
            .eq_ignore_ascii_case(&want)
        {
            let _ = tokio::fs::remove_file(&file.part).await;
            return Err((StatusCode::UNPROCESSABLE_ENTITY, "Checksum mismatch".into()));
        }
    }
    place(&file.part, &file.target).map_err(disk)?;
    file.complete.store(true, Relaxed);
    if session.files.values().all(|f| f.complete.load(Relaxed)) {
        node.finish(&query.session_id, Status::Done, None);
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CancelQuery {
    session_id: String,
}

/// Session ids are secret, so knowing one is enough to cancel, whichever side started it.
async fn cancel(State(node): State<Shared>, Query(query): Query<CancelQuery>) -> StatusCode {
    let id = node
        .state()
        .transfers
        .iter()
        .find(|t| {
            t.remote
                .as_ref()
                .is_some_and(|(_, session)| *session == query.session_id)
        })
        .map(|t| t.id.clone());
    if let Some(id) = id {
        let mut token = None;
        node.update(&id, |t| token = Some(t.cancel.clone()));
        node.finish(
            &id,
            Status::Cancelled,
            Some("Cancelled on the other device".into()),
        );
        if let Some(token) = token {
            token.cancel();
        }
    }
    StatusCode::OK
}

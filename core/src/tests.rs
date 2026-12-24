//! Two real nodes talking TLS over loopback.
use crate::node::{Config, Node, Settings, Status};
use crate::protocol::Info;
use crate::{discovery, send, server, Item, Source};
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn node(alias: &str, auto_accept: bool) -> (Arc<Node>, Temp) {
    let dir = std::env::temp_dir().join(format!("oxidesend-{}", uuid::Uuid::new_v4()));
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let config = Config {
        dir: dir.clone(),
        defaults: Settings {
            alias: alias.into(),
            save_dir: dir.join("in"),
            auto_accept,
        },
        device_model: "Test".into(),
        device_type: "desktop".into(),
        open: Box::new(|path| std::fs::File::open(path)),
    };
    let node = Arc::new(Node::new(config, listener.local_addr().unwrap().port()).unwrap());
    tokio::spawn(server::serve(node.clone(), listener));
    (node, Temp(dir))
}

/// Makes `from` aware of `to`, optionally through a proxy port.
fn introduce(from: &Node, to: &Node, port: u16) -> String {
    let info = Info { port, ..to.info() };
    from.seen(info.clone(), Ipv4Addr::LOCALHOST.into(), true);
    info.fingerprint
}

fn file(dir: &Path, name: &str, size: usize) -> (Item, Vec<u8>) {
    let data: Vec<u8> = (0..size).map(|i| (i * 31 + i / 253) as u8).collect();
    let path = dir.join(name.replace('/', "_"));
    std::fs::write(&path, &data).unwrap();
    (
        Item {
            source: Source::File(path.to_str().unwrap().into()),
            name: name.into(),
            size: size as u64,
        },
        data,
    )
}

async fn wait(node: &Node, id: &str, want: Status) {
    for _ in 0..600 {
        let now = node
            .state()
            .transfer(id)
            .map(|t| (t.status, t.error.clone()));
        match now {
            Some((status, _)) if status == want => return,
            Some((status, error)) if status.finished() => panic!("ended as {status:?}: {error:?}"),
            _ => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
    panic!("never became {want:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn transfers_run_side_by_side_without_confirmation() {
    let (a, dir) = node("a", false);
    let (b, _b) = node("b", true);
    let to = introduce(&a, &b, b.port);
    let (one, one_data) = file(&dir.0, "sub/one.bin", 3_000_000);
    let (two, two_data) = file(&dir.0, "two.bin", 0);
    let first = send::send(&a, &to, vec![one.clone(), two]).unwrap();
    let second = send::send(&a, &to, vec![one]).unwrap();
    wait(&a, &first, Status::Done).await;
    wait(&a, &second, Status::Done).await;
    let inbox = b.settings().save_dir;
    assert_eq!(std::fs::read(inbox.join("sub/one.bin")).unwrap(), one_data);
    assert_eq!(
        std::fs::read(inbox.join("sub/one (1).bin")).unwrap(),
        one_data
    );
    assert_eq!(std::fs::read(inbox.join("two.bin")).unwrap(), two_data);
    assert_eq!(
        std::fs::read_dir(inbox.join("sub")).unwrap().count(),
        2,
        "no partial files left"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn asks_first_and_can_decline_or_cancel() {
    let (a, dir) = node("a", false);
    let (b, _b) = node("b", false);
    let to = introduce(&a, &b, b.port);
    let (item, _) = file(&dir.0, "x.bin", 10);
    for (answer, outcome) in [
        (Some(true), Status::Done),
        (Some(false), Status::Declined),
        (None, Status::Cancelled),
    ] {
        b.clear_finished();
        let id = send::send(&a, &to, vec![item.clone()]).unwrap();
        let incoming = loop {
            if let Some(t) = b.state().transfers.first() {
                break t.id.clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        match answer {
            Some(accept) => b.answer(&incoming, accept),
            None => send::cancel(&a, &id).await,
        }
        wait(&a, &id, outcome).await;
        wait(&b, &incoming, outcome).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn messages_arrive_as_text() {
    let (a, _a) = node("a", false);
    let (b, _b) = node("b", false);
    let to = introduce(&a, &b, b.port);
    let text = "héllo".to_string();
    let item = Item {
        name: "message.txt".into(),
        size: text.len() as u64,
        source: Source::Text(text.clone()),
    };
    let id = send::send(&a, &to, vec![item]).unwrap();
    wait(&a, &id, Status::Done).await;
    assert_eq!(b.state().transfers[0].text.as_deref(), Some(text.as_str()));
}

#[tokio::test(flavor = "multi_thread")]
async fn dropped_connection_resumes() {
    const SIZE: usize = 40_000_000;
    let (a, dir) = node("a", false);
    let (b, _b) = node("b", true);
    // A flaky network: the first three connections die after 10 MB each.
    let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = proxy.local_addr().unwrap().port();
    let target = SocketAddr::from((Ipv4Addr::LOCALHOST, b.port));
    let carried = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let total = carried.clone();
    tokio::spawn(async move {
        for n in 0..u32::MAX {
            let (client, _) = proxy.accept().await.unwrap();
            let total = total.clone();
            tokio::spawn(async move {
                let mut server = tokio::net::TcpStream::connect(target).await.unwrap();
                let (client_read, mut client_write) = client.into_split();
                let (mut server_read, mut server_write) = server.split();
                let mut up = client_read.take(if n < 3 { 10_000_000 } else { u64::MAX });
                let up = async {
                    let sent = tokio::io::copy(&mut up, &mut server_write)
                        .await
                        .unwrap_or(0);
                    total.fetch_add(sent, std::sync::atomic::Ordering::Relaxed);
                };
                tokio::select! {
                    _ = up => {}
                    _ = tokio::io::copy(&mut server_read, &mut client_write) => {}
                }
                let _ = client_write.shutdown().await;
            });
        }
    });
    let to = introduce(&a, &b, port);
    let (item, data) = file(&dir.0, "big.bin", SIZE);
    let id = send::send(&a, &to, vec![item]).unwrap();
    wait(&a, &id, Status::Done).await;
    assert!(
        std::fs::read(b.settings().save_dir.join("big.bin")).unwrap() == data,
        "content differs"
    );
    let carried = carried.load(std::sync::atomic::Ordering::Relaxed);
    assert!(carried < SIZE as u64 * 3 / 2, "resent too much: {carried}");
}

#[tokio::test(flavor = "multi_thread")]
async fn impostor_is_rejected() {
    let (a, dir) = node("a", false);
    let (b, _b) = node("b", true);
    let (c, _c) = node("c", true);
    // Someone else answers at b's address.
    let to = introduce(&a, &b, c.port);
    let (item, _) = file(&dir.0, "secret.bin", 10);
    let id = send::send(&a, &to, vec![item]).unwrap();
    wait(&a, &id, Status::Failed).await;
    assert!(c.state().transfers.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn finds_a_device_by_address() {
    let (a, _a) = node("a", false);
    let (b, _b) = node("b", false);
    discovery::add(&a, &format!("127.0.0.1:{}", b.port))
        .await
        .unwrap();
    assert_eq!(a.device(&b.info().fingerprint).unwrap().info.alias, "b");
    assert!(
        b.device(&a.info().fingerprint).is_some(),
        "both sides learn about each other"
    );
    assert!(discovery::add(&a, "not an address").await.is_err());
}

/// Writes 12 GB to disk: `cargo test --release -p oxidesend-core -- --ignored --nocapture`
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn six_gigabytes() {
    use std::io::{Read, Seek, SeekFrom, Write};
    const SIZE: u64 = 6_000_000_000;
    let (a, dir) = node("a", false);
    let (b, _b) = node("b", true);
    let to = introduce(&a, &b, b.port);
    let path = dir.0.join("huge.bin");
    let mut source = std::fs::File::create(&path).unwrap();
    source.set_len(SIZE).unwrap();
    source.seek(SeekFrom::Start(SIZE - 4)).unwrap();
    source.write_all(b"tail").unwrap();
    let item = Item {
        source: Source::File(path.to_str().unwrap().into()),
        name: "huge.bin".into(),
        size: SIZE,
    };
    let start = std::time::Instant::now();
    let id = send::send(&a, &to, vec![item]).unwrap();
    while !a.state().transfer(&id).unwrap().status.finished() {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    println!(
        "{:.0} MB/s",
        SIZE as f64 / 1e6 / start.elapsed().as_secs_f64()
    );
    wait(&a, &id, Status::Done).await;
    let mut got = std::fs::File::open(b.settings().save_dir.join("huge.bin")).unwrap();
    assert_eq!(got.seek(SeekFrom::End(-4)).unwrap(), SIZE - 4);
    let mut tail = [0; 4];
    got.read_exact(&mut tail).unwrap();
    assert_eq!(&tail, b"tail");
}

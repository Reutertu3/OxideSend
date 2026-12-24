//! Finding devices: UDP multicast, with an HTTP sweep of the local /24 where multicast is blocked.
use crate::node::Node;
use crate::protocol::*;
use crate::tls;
use futures_util::StreamExt;
use socket2::{Domain, Protocol, Socket, Type};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::Arc;
use std::time::Duration;

const ANNOUNCE_EVERY: Duration = Duration::from_secs(15);
const PROBE: Duration = Duration::from_millis(1500);

pub fn interfaces() -> Vec<Ipv4Addr> {
    let all = if_addrs::get_if_addrs().unwrap_or_default();
    all.iter()
        .filter(|i| !i.is_loopback())
        .filter_map(|i| match i.ip() {
            IpAddr::V4(ip) => Some(ip),
            IpAddr::V6(_) => None,
        })
        .collect()
}

fn listener() -> io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    // Lets OxideSend and LocalSend run side by side.
    socket.set_reuse_address(true)?;
    #[cfg(unix)]
    socket.set_reuse_port(true)?;
    socket.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, PORT).into())?;
    socket.set_nonblocking(true)?;
    Ok(socket.into())
}

fn multicast(node: &Node, announce: bool) {
    let info = Info {
        announce: Some(announce),
        ..node.info()
    };
    let message = serde_json::to_vec(&info).expect("Info is plain data");
    for ip in interfaces() {
        let send = || -> io::Result<()> {
            let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
            socket.bind(&SocketAddrV4::new(ip, 0).into())?;
            socket.set_multicast_if_v4(&ip)?;
            socket.send_to(&message, &SocketAddrV4::new(MULTICAST, PORT).into())?;
            Ok(())
        };
        // An interface can vanish or lack multicast; the others still count.
        let _ = send();
    }
}

pub async fn run(node: Arc<Node>) {
    let socket = listener().and_then(tokio::net::UdpSocket::from_std);
    if let Ok(socket) = &socket {
        join(socket);
    }
    let mut tick = tokio::time::interval(ANNOUNCE_EVERY);
    let mut buffer = vec![0; 64 << 10];
    let sweep = node.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(4)).await;
        if sweep.state().devices.is_empty() {
            scan(&sweep).await;
        }
    });
    loop {
        tokio::select! {
            _ = tick.tick() => {
                // Networks change while we run, so join again; joining twice is a harmless error.
                if let Ok(socket) = &socket {
                    join(socket);
                }
                multicast(&node, true);
                node.expire_devices();
            }
            Ok((len, from)) = async {
                match &socket {
                    Ok(socket) => socket.recv_from(&mut buffer).await,
                    Err(_) => std::future::pending().await,
                }
            } => heard(&node, &buffer[..len], from),
        }
    }
}

fn join(socket: &tokio::net::UdpSocket) {
    for ip in interfaces() {
        let _ = socket.join_multicast_v4(MULTICAST, ip);
    }
}

fn heard(node: &Arc<Node>, message: &[u8], from: SocketAddr) {
    let Ok(info) = serde_json::from_slice::<Info>(message) else {
        return;
    };
    if info.fingerprint == node.identity.fingerprint() {
        return;
    }
    let fingerprint = info.fingerprint.clone();
    let answer = info.announce == Some(true);
    node.seen(info, from.ip(), false);
    if let Some(device) = node.device(&fingerprint).filter(|_| answer) {
        let node = node.clone();
        tokio::spawn(async move {
            let url = device.url("/api/localsend/v2/register");
            let request = tls::client(Some(fingerprint), PROBE)
                .post(url)
                .json(&node.info())
                .timeout(PROBE * 2);
            if request.send().await.is_err() {
                multicast(&node, false);
            }
        });
    }
}

/// Asks one address who it is. Used for typed-in addresses and the sweep.
/// The claimed fingerprint needs no check here: later connections are pinned to it.
async fn probe(node: &Node, http: &reqwest::Client, to: SocketAddr) -> bool {
    for protocol in ["https", "http"] {
        let url = format!("{protocol}://{to}/api/localsend/v2/register");
        let reply = http
            .post(url)
            .json(&node.info())
            .timeout(PROBE * 2)
            .send()
            .await;
        match reply {
            Ok(reply) => {
                if let Ok(info) = reply.json::<Info>().await {
                    // The reply carries neither port nor protocol, so use what worked.
                    node.seen(
                        Info {
                            port: to.port(),
                            protocol: protocol.into(),
                            ..info
                        },
                        to.ip(),
                        true,
                    );
                    return true;
                }
            }
            Err(e) if e.is_timeout() => return false,
            Err(_) => {}
        }
    }
    false
}

/// `address` is "192.168.1.5" or "192.168.1.5:53317".
pub async fn add(node: &Node, address: &str) -> Result<(), String> {
    let address = address.trim();
    let to = address
        .parse::<SocketAddr>()
        .or_else(|_| {
            address
                .parse::<IpAddr>()
                .map(|ip| SocketAddr::new(ip, PORT))
        })
        .map_err(|_| "Enter an IP address like 192.168.1.5")?;
    if probe(node, &tls::client(None, PROBE), to).await {
        Ok(())
    } else {
        Err(format!(
            "Nothing answered at {address}. Check that the app is open there"
        ))
    }
}

pub async fn scan(node: &Node) {
    multicast(node, true);
    // shortcut: sweeps only the /24 around each address; read the real netmask if larger LANs matter.
    let http = tls::client(None, PROBE);
    let targets = interfaces()
        .into_iter()
        .filter(|ip| ip.is_private())
        .flat_map(|own| {
            let [a, b, c, d] = own.octets();
            (1..255)
                .filter(move |host| *host != d)
                .map(move |host| SocketAddr::from(([a, b, c, host], PORT)))
        });
    futures_util::stream::iter(targets)
        .for_each_concurrent(64, |to| {
            let http = &http;
            async move {
                probe(node, http, to).await;
            }
        })
        .await;
}

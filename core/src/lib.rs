pub mod discovery;
pub mod files;
pub mod node;
pub mod protocol;
pub mod send;
pub mod server;
mod tls;

pub use files::{Item, Source};
pub use node::{Config, Node, Settings, Status, Transfer};

use std::net::{Ipv4Addr, TcpListener};

/// Takes LocalSend's usual port, or any free one when LocalSend is already running on this machine.
pub fn listen() -> std::io::Result<TcpListener> {
    let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, protocol::PORT))
        .or_else(|_| TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)))?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

#[cfg(test)]
mod tests;

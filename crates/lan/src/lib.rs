//! One-use LAN signaling for a pair of MiniRTC peers.
//!
//! Send the invitation privately. It authenticates possession of a short-lived
//! secret, not an OS user or a persistent device. Screen sharing and input
//! still require approval by the host after the handshake.
#![forbid(unsafe_code)]

mod invite;
mod link;

use std::{
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

pub use invite::local_ip;
use invite::{permitted, Invitation};
pub use link::{Link, MAX_MESSAGE};

const TTL: Duration = Duration::from_secs(300);
const HANDSHAKE: Duration = Duration::from_secs(3);
const RETRY: Duration = Duration::from_millis(5);
const AUTH: &str = "局域网认证失败，请检查邀请是否有效";
const CLOSED: &str = "局域网信令已断开";
const CANCELLED: &str = "已取消连接";

pub struct Listener {
    socket: TcpListener,
    invitation: Invitation,
    expires: Instant,
}

impl Listener {
    /// Bind only the selected private IPv4. An explicit localhost address is
    /// supported for transport tests. MiniRTC itself disallows loopback ICE.
    pub fn bind(ip: Ipv4Addr) -> Result<Self, String> {
        if !permitted(ip) {
            return Err("请选择局域网私有 IPv4 地址".into());
        }
        let err = "无法在所选局域网地址监听";
        let socket = TcpListener::bind((ip, 0)).map_err(|_| err)?;
        socket.set_nonblocking(true).map_err(|_| err)?;
        let port = socket.local_addr().map_err(|_| err)?.port();
        let invitation = Invitation::new(SocketAddrV4::new(ip, port))?;
        Ok(Self {
            socket,
            invitation,
            expires: Instant::now() + TTL,
        })
    }

    /// Contains the full secret. Never persist it or pass it to diagnostics.
    pub fn invite(&self) -> String {
        self.invitation.encode()
    }

    pub fn expires_at(&self) -> Instant {
        self.expires
    }

    /// Wait for one authenticated viewer. Scans and failed authentication
    /// attempts cannot consume the invitation or extend its deadline.
    pub fn accept(self, stop: &AtomicBool) -> Result<Link, String> {
        loop {
            if stop.load(Ordering::Acquire) {
                return Err(CANCELLED.into());
            }
            if Instant::now() >= self.expires {
                return Err("共享码已过期，请重新生成".into());
            }
            match self.socket.accept() {
                Ok((stream, SocketAddr::V4(addr))) if permitted(*addr.ip()) => {
                    let deadline = self.expires.min(Instant::now() + HANDSHAKE);
                    if let Ok(link) = authenticate(stream, &self.invitation, false, stop, deadline)
                    {
                        return Ok(link);
                    }
                }
                Ok(_) => {}
                Err(e) if retryable(&e) => {}
                Err(_) => return Err("局域网监听已中断".into()),
            }
            thread::sleep(RETRY);
        }
    }
}

/// Connect to the literal IPv4 in an invitation, without DNS or discovery.
pub fn connect(invite: &str, stop: &AtomicBool) -> Result<Link, String> {
    let invitation = Invitation::parse(invite)?;
    if stop.load(Ordering::Acquire) {
        return Err(CANCELLED.into());
    }
    let stream = TcpStream::connect_timeout(&invitation.endpoint.into(), Duration::from_secs(1))
        .map_err(|_| "无法连接到共享端，请检查局域网和邀请有效期")?;
    authenticate(stream, &invitation, true, stop, Instant::now() + HANDSHAKE)
}

fn retryable(error: &std::io::Error) -> bool {
    matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted)
}

fn authenticate(
    mut socket: TcpStream,
    invitation: &Invitation,
    initiator: bool,
    stop: &AtomicBool,
    deadline: Instant,
) -> Result<Link, String> {
    socket.set_nonblocking(true).map_err(|_| CLOSED)?;
    socket.set_nodelay(true).map_err(|_| CLOSED)?;

    // The whole handshake shares one deadline, even if the peer sends bytes
    // very slowly. No read or write can postpone cancellation indefinitely.
    let check = || {
        if stop.load(Ordering::Acquire) {
            Err(CANCELLED)
        } else if Instant::now() >= deadline {
            Err(AUTH)
        } else {
            Ok(())
        }
    };
    let mut transfer = |outgoing: bool, bytes: &mut [u8]| -> Result<(), String> {
        let mut pos = 0;
        while pos < bytes.len() {
            check()?;
            let result = if outgoing {
                socket.write(&bytes[pos..])
            } else {
                socket.read(&mut bytes[pos..])
            };
            match result {
                Ok(0) => return Err(AUTH.into()),
                Ok(n) => pos += n,
                Err(e) if retryable(&e) => thread::sleep(RETRY),
                Err(_) => return Err(AUTH.into()),
            }
        }
        Ok(())
    };

    let protocol = "Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s"
        .parse()
        .map_err(|_| AUTH)?;
    let prologue = format!("iris-lan-v1/{}", invitation.endpoint);
    let builder = snow::Builder::new(protocol)
        .prologue(prologue.as_bytes())
        .map_err(|_| AUTH)?
        .psk(0, &invitation.key)
        .map_err(|_| AUTH)?;
    let mut handshake = if initiator {
        builder.build_initiator()
    } else {
        builder.build_responder()
    }
    .map_err(|_| AUTH)?;

    // Both handshake messages are an ephemeral public key plus an empty
    // authenticated payload. Bind the MiniRTC session to this transcript.
    let mut hello = [0; 32 + 16];
    while !handshake.is_handshake_finished() {
        if handshake.is_my_turn() {
            handshake.write_message(&[], &mut hello).map_err(|_| AUTH)?;
            transfer(true, &mut hello)?;
        } else {
            transfer(false, &mut hello)?;
            handshake.read_message(&hello, &mut []).map_err(|_| AUTH)?;
        }
    }
    let mut id = [0; 16];
    id.copy_from_slice(&handshake.get_handshake_hash()[..16]);
    let session = format!("{:032x}", u128::from_be_bytes(id));
    let mut cipher = handshake.into_transport_mode().map_err(|_| AUTH)?;

    // Require a fresh transport record from the initiator before accepting.
    // A replayed first flight alone must never prompt the user for approval.
    let mut confirmation = [0; 16];
    for outgoing in [initiator, !initiator] {
        if outgoing {
            cipher
                .write_message(&[], &mut confirmation)
                .map_err(|_| AUTH)?;
            transfer(true, &mut confirmation)?;
        } else {
            transfer(false, &mut confirmation)?;
            cipher
                .read_message(&confirmation, &mut [])
                .map_err(|_| AUTH)?;
        }
    }
    check()?;
    Link::new(socket, cipher, session)
}

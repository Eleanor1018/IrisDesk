//! Device registration and presence use the same unauthenticated challenge.
//! Race up to that boundary only. No losing connection receives a login.
use super::{read, Socket, LIMIT};
use futures_util::{stream::FuturesUnordered, StreamExt};
use iris_protocol::valid_peer_id;
use serde::Deserialize;
use std::{
    collections::{HashSet, VecDeque},
    net::SocketAddr,
    time::Duration,
};
use tokio::{
    net::{lookup_host, TcpStream},
    time::{sleep, timeout},
};
use tokio_native_tls::{native_tls, TlsConnector};
use tokio_tungstenite::{
    client_async_with_config,
    tungstenite::{http::Uri, protocol::WebSocketConfig},
    MaybeTlsStream,
};

const STAGGER: Duration = Duration::from_millis(250);

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Greeting {
    Challenge { nonce: String },
}

// Keep the resolver's preference and each family's order, but don't wait for
// every address of the first family before trying the other one (RFC 8305).
fn candidates(addresses: impl Iterator<Item = SocketAddr>) -> Vec<SocketAddr> {
    let mut addresses = addresses.peekable();
    let prefer_v6 = addresses.peek().is_some_and(SocketAddr::is_ipv6);
    let mut seen = HashSet::new();
    let (mut first, mut other): (VecDeque<_>, VecDeque<_>) = addresses
        .filter(|addr| seen.insert(*addr))
        .partition(|addr| addr.is_ipv6() == prefer_v6);
    let mut ordered = Vec::new();
    while let Some(addr) = first.pop_front() {
        ordered.push(addr);
        std::mem::swap(&mut first, &mut other);
    }
    ordered.extend(other);
    ordered
}

// Brackets delimit a literal in the URI but are not part of the IP SAN.
fn hostname(uri: &Uri) -> Option<&str> {
    let host = uri.host()?;
    Some(
        host.strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(host),
    )
}

pub(super) async fn connect(url: &str) -> Option<(Socket, String)> {
    let uri: Uri = url.parse().ok()?;
    let port = uri.port_u16().unwrap_or(443);
    let addresses = lookup_host((hostname(&uri)?, port)).await.ok()?;
    race(&uri, candidates(addresses)).await
}

async fn race(uri: &Uri, addresses: Vec<SocketAddr>) -> Option<(Socket, String)> {
    let mut addresses = addresses.into_iter();
    let mut pending = FuturesUnordered::new();
    loop {
        if let Some(addr) = addresses.next() {
            let queued = addresses.len() >= 2;
            pending.push(async move {
                let attempt = challenge(uri, addr);
                if queued {
                    // Don't let two stalled sockets starve later DNS answers.
                    timeout(Duration::from_secs(3), attempt).await.ok()?
                } else {
                    // Both clients already cap DNS through login at 10 seconds.
                    attempt.await
                }
            });
        }
        tokio::select! {
            biased;
            result = pending.next() => if let Some(winner) = result? {
                // Dropping pending closes all losers, including late upgrades.
                return Some(winner);
            },
            _ = sleep(STAGGER), if pending.len() < 2 && addresses.len() > 0 => {}
        }
    }
}

async fn challenge(uri: &Uri, addr: SocketAddr) -> Option<(Socket, String)> {
    let stream = TcpStream::connect(addr).await.ok()?;
    stream.set_nodelay(true).ok()?;
    // Only TCP sees the resolved address. Verify the original hostname and
    // keep the full URI for the HTTP Host header and per-device private path.
    let stream = match uri.scheme_str()? {
        "wss" => {
            let tls = TlsConnector::from(native_tls::TlsConnector::new().ok()?);
            MaybeTlsStream::NativeTls(tls.connect(hostname(uri)?, stream).await.ok()?)
        }
        #[cfg(test)]
        "ws" if addr.ip().is_loopback() => MaybeTlsStream::Plain(stream),
        _ => return None,
    };
    let config = WebSocketConfig::default()
        .max_frame_size(Some(LIMIT))
        .max_message_size(Some(LIMIT));
    let (mut socket, _) = client_async_with_config(uri.clone(), stream, Some(config))
        .await
        .ok()?;
    let Greeting::Challenge { nonce } = read(&mut socket).await?;
    valid_peer_id(&nonce).then_some((socket, nonce))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::write;
    use futures_util::SinkExt;
    use serde_json::json;
    use tokio::net::TcpListener;
    use tokio_tungstenite::{
        accept_async, accept_hdr_async,
        tungstenite::{handshake::server::Request, Message},
    };

    #[test]
    fn interleaves_without_duplicating_or_losing_answers() {
        let [a, b, c, x, y] = [
            "127.0.0.1:1",
            "127.0.0.1:2",
            "127.0.0.1:3",
            "[::1]:1",
            "[::1]:2",
        ]
        .map(|s| s.parse::<SocketAddr>().unwrap());
        assert_eq!(candidates([a, b, c, b, x, y].into_iter()), [a, x, b, y, c]);
        assert_eq!(candidates([x, y, x, a, b, c].into_iter()), [x, a, y, b, c]);
        assert_eq!(candidates([x, y].into_iter()), [x, y]);
        assert_eq!(candidates([a].into_iter()), [a]);
        assert!(candidates(std::iter::empty()).is_empty());
    }

    #[test]
    fn tls_names_use_the_requested_authority_without_uri_brackets() {
        for (authority, expected) in [
            ("[2001:db8::5]:8443", "2001:db8::5"),
            ("192.0.2.1:8443", "192.0.2.1"),
            ("desk.example:8443", "desk.example"),
        ] {
            let uri = format!("wss://{authority}/desk-v1").parse().unwrap();
            assert_eq!(hostname(&uri), Some(expected));
            assert_eq!(uri.authority().unwrap().as_str(), authority);
        }
    }

    #[tokio::test]
    async fn slow_challenge_loses_without_a_login_and_path_is_pinned() {
        let fast = TcpListener::bind("127.0.0.1:0").await.unwrap();
        // Keep exercising the delayed handshake even on IPv4-only builders.
        let slow = match TcpListener::bind("[::1]:0").await {
            Ok(listener) => listener,
            Err(_) => TcpListener::bind("127.0.0.1:0").await.unwrap(),
        };
        let route = "/d/private/iris/presence";
        let uri = format!("ws://desk.example:8443{route}").parse().unwrap();
        let addresses = vec![slow.local_addr().unwrap(), fast.local_addr().unwrap()];
        let client = async {
            let (mut socket, nonce) = race(&uri, addresses).await.unwrap();
            assert_eq!(nonce, "a".repeat(64));
            write(&mut socket, json!({"type": "login"})).await.unwrap();
        };
        let stalled = async {
            let mut socket = accept_async(slow.accept().await.unwrap().0).await.unwrap();
            // The other candidate must proceed despite a successful HTTP upgrade.
            assert!(!matches!(socket.next().await, Some(Ok(Message::Text(_)))));
        };
        let ready = async {
            let mut socket = accept_hdr_async(
                fast.accept().await.unwrap().0,
                |request: &Request, response| {
                    assert_eq!(request.headers()["host"], "desk.example:8443");
                    assert_eq!(request.uri().path(), route);
                    Ok(response)
                },
            )
            .await
            .unwrap();
            let msg = json!({"type":"challenge","nonce":"a".repeat(64)});
            socket
                .send(Message::Text(msg.to_string().into()))
                .await
                .unwrap();
            assert_eq!(
                socket.next().await.unwrap().unwrap().into_text().unwrap(),
                r#"{"type":"login"}"#
            );
        };
        timeout(Duration::from_secs(4), async {
            tokio::join!(client, stalled, ready);
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn wss_never_sends_a_plaintext_upgrade() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("wss://{}/desk-v1", listener.local_addr().unwrap());
        let peer = async {
            let stream = listener.accept().await.unwrap().0;
            let mut byte = [0];
            assert_eq!(stream.peek(&mut byte).await.unwrap(), 1);
            assert_eq!(byte[0], 0x16); // TLS handshake record
        };
        let (result, ()) = tokio::join!(connect(&url), peer);
        assert!(result.is_none());
    }
}

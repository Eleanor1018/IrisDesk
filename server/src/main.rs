//! IrisDesk online directory. TLS terminates at the private ingress proxy.
mod directory;
mod limits;
mod protocol;

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        ConnectInfo, State,
    },
    http::{HeaderMap, StatusCode},
    response::Response,
    routing::get,
    Router,
};
use directory::Directory;
use limits::{Admission, Window};
use protocol::{Client, Server};
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::Semaphore,
    time::{sleep_until, timeout, Instant},
};

const LOGIN: Duration = Duration::from_secs(5);
const IDLE: Duration = Duration::from_secs(30);
const WRITE: Duration = Duration::from_secs(3);

struct Broker {
    directory: Directory,
    admission: Mutex<Admission>,
    slots: Arc<Semaphore>,
    behind_proxy: bool,
}

fn router(behind_proxy: bool) -> Router {
    Router::new()
        .route(protocol::PATH, get(upgrade))
        .with_state(Arc::new(Broker {
            directory: Directory::default(),
            admission: Mutex::default(),
            slots: Arc::new(Semaphore::new(256)),
            behind_proxy,
        }))
}

async fn upgrade(
    State(broker): State<Arc<Broker>>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, StatusCode> {
    // Enabled only on the dedicated Caddy-to-broker network. Caddy
    // overwrites this header. Ignore all proxy headers in standalone mode.
    let source = if broker.behind_proxy {
        headers
            .get("x-iris-client-ip")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse().ok())
            .ok_or(StatusCode::BAD_REQUEST)?
    } else {
        remote.ip()
    };
    if !broker.admission.lock().unwrap().allow(source) {
        return Err(StatusCode::TOO_MANY_REQUESTS);
    }
    let permit = broker
        .slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(ws
        .max_frame_size(protocol::MAX_MESSAGE)
        .max_message_size(protocol::MAX_MESSAGE)
        .on_upgrade(move |mut socket| async move {
            let _permit = permit;
            let _ = serve(&mut socket, &broker.directory).await;
            let _ = timeout(WRITE, socket.send(Message::Close(None))).await;
        }))
}

async fn write(socket: &mut WebSocket, event: Server) -> Option<()> {
    let text = serde_json::to_string(&event).ok()?;
    timeout(WRITE, socket.send(Message::Text(text.into())))
        .await
        .ok()?
        .ok()
}

async fn serve(socket: &mut WebSocket, directory: &Directory) -> Option<()> {
    let nonce = protocol::nonce()?;
    write(
        socket,
        Server::Challenge {
            nonce: nonce.clone(),
        },
    )
    .await?;
    let response = timeout(LOGIN, socket.recv()).await.ok().flatten()?;
    let Message::Text(text) = response.ok()? else {
        return None;
    };
    let (id, peers) = protocol::authenticate(&nonce, serde_json::from_str(&text).ok()?)?;
    drop(text);
    let mut session = directory.login(id, peers);
    let online = session.online.borrow_and_update().clone();
    write(socket, Server::Ready { online }).await?;

    let mut messages = Window::<40, 10>::default();
    let mut watches = Window::<5, 10>::default();
    let mut deadline = Instant::now() + IDLE;
    loop {
        if session.replaced() {
            return None;
        }
        let event = tokio::select! {
            _ = sleep_until(deadline) => return None,
            changed = session.online.changed() => {
                changed.ok()?;
                Server::Online { online: session.online.borrow_and_update().clone() }
            }
            incoming = session.inbox.recv() => {
                let envelope = incoming?;
                // A watch may have been withdrawn while this message was queued.
                if !session.online.borrow().contains(&envelope.from) { continue; }
                Server::Message { from: envelope.from, body: envelope.body }
            }
            received = socket.recv() => {
                if !messages.allow() { return None; }
                let text = match received?.ok()? {
                    Message::Text(text) => text,
                    Message::Ping(_) | Message::Pong(_) => continue,
                    _ => return None,
                };
                let request: Client = serde_json::from_str(&text).ok()?;
                deadline = Instant::now() + IDLE;
                match request {
                    Client::Ping => Server::Pong,
                    Client::Watch { peers } if watches.allow() => {
                        session.watch(protocol::watch(&session.id, peers)?);
                        continue;
                    }
                    Client::Send { to, body } if protocol::valid_body(&body) => {
                        if session.route(&to, body) { continue; }
                        Server::Unavailable { id: to }
                    }
                    _ => return None,
                }
            }
        };
        if session.replaced() {
            return None;
        }
        write(socket, event).await?;
    }
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let bind = std::env::var("IRIS_BIND").unwrap_or_else(|_| "127.0.0.1:8787".into());
    let behind_proxy = std::env::var("IRIS_TRUST_PROXY").as_deref() == Ok("1");
    let listener = TcpListener::bind(&bind).await?;
    println!("IrisDesk presence listening on {}", listener.local_addr()?);
    axum::serve(
        listener,
        router(behind_proxy).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
}

#[cfg(test)]
mod tests;

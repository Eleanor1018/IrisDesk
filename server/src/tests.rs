//! End-to-end tests use fresh signing keys and ephemeral loopback sockets only.
use super::*;
use ed25519_dalek::{Signer, SigningKey};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    connect_async, tungstenite::Message as Frame, MaybeTlsStream, WebSocketStream,
};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Fixture {
    url: String,
    task: tokio::task::JoinHandle<()>,
}

impl Fixture {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/iris/presence", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            axum::serve(
                listener,
                router(false).into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });
        Self { url, task }
    }

    async fn open(&self) -> (Socket, String) {
        let (mut socket, _) = connect_async(&self.url).await.unwrap();
        let challenge = read(&mut socket).await;
        assert_eq!(challenge["type"], "challenge");
        let nonce = challenge["nonce"].as_str().unwrap();
        assert_eq!(nonce.len(), 64);
        assert!(nonce
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        (socket, nonce.to_string())
    }

    async fn login(&self, key: &SigningKey, peers: &[&str], expect: &[&str]) -> Socket {
        let (mut socket, nonce) = self.open().await;
        send(&mut socket, login(key, &nonce, peers)).await;
        assert_eq!(
            read(&mut socket).await,
            json!({"type":"ready","online":expect})
        );
        socket
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn device() -> SigningKey {
    SigningKey::from_bytes(&rand::random())
}

fn id(key: &SigningKey) -> String {
    hex::encode(key.verifying_key().to_bytes())
}

fn login(key: &SigningKey, nonce: &str, peers: &[&str]) -> Value {
    let sig = key.sign(format!("IrisDesk/presence/v1/{nonce}").as_bytes());
    json!({"type":"login","id":id(key),"signature":hex::encode(sig.to_bytes()),"peers":peers})
}

async fn send(socket: &mut Socket, message: Value) {
    socket.send(Frame::text(message.to_string())).await.unwrap();
}

async fn next(socket: &mut Socket) -> Frame {
    timeout(Duration::from_secs(3), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
}

async fn read(socket: &mut Socket) -> Value {
    serde_json::from_str(next(socket).await.into_text().unwrap().as_str()).unwrap()
}

async fn closed(socket: &mut Socket) {
    assert!(matches!(next(socket).await, Frame::Close(_)));
}

#[tokio::test]
async fn private_until_mutual_and_immediate_revocation() {
    let server = Fixture::start().await;
    let (alice, bob) = (device(), device());
    let mut a = server.login(&alice, &[&id(&bob)], &[]).await;
    let mut b = server.login(&bob, &[], &[]).await;
    let body = "AQID";
    let message = json!({"type":"send","to":id(&bob),"body":body, "from":id(&device())});
    let unavailable = json!({"type":"unavailable","id":id(&bob)});
    send(&mut a, message.clone()).await;
    assert_eq!(read(&mut a).await, unavailable);
    send(
        &mut b,
        json!({"type":"watch","peers":[id(&alice),id(&alice),id(&bob)]}),
    )
    .await;
    assert_eq!(
        read(&mut b).await,
        json!({"type":"online","online":[id(&alice)]})
    );
    assert_eq!(
        read(&mut a).await,
        json!({"type":"online","online":[id(&bob)]})
    );
    send(&mut a, message.clone()).await;
    assert_eq!(
        read(&mut b).await,
        json!({"type":"message","from":id(&alice),"body":body})
    );
    send(&mut b, json!({"type":"watch","peers":[]})).await;
    for socket in [&mut a, &mut b] {
        assert_eq!(read(socket).await, json!({"type":"online","online":[]}));
    }
    send(&mut a, message).await;
    assert_eq!(read(&mut a).await, unavailable);
}

#[tokio::test]
async fn reconnect_replaces_owner_without_offline_flicker() {
    let server = Fixture::start().await;
    let (alice, bob) = (device(), device());
    let mut a = server.login(&alice, &[&id(&bob)], &[]).await;
    let mut old = server.login(&bob, &[&id(&alice)], &[&id(&alice)]).await;
    assert_eq!(read(&mut a).await["online"], json!([id(&bob)]));
    let mut new = server.login(&bob, &[&id(&alice)], &[&id(&alice)]).await;
    closed(&mut old).await;
    send(&mut a, json!({"type":"ping"})).await;
    assert_eq!(read(&mut a).await, json!({"type":"pong"}));
    send(&mut a, json!({"type":"send","to":id(&bob),"body":"AA"})).await;
    assert_eq!(read(&mut new).await["body"], "AA");
    drop(new);
    assert_eq!(read(&mut a).await, json!({"type":"online","online":[]}));
}

#[tokio::test]
async fn each_challenge_requires_a_fresh_matching_signature() {
    let server = Fixture::start().await;
    let key = device();
    let (mut a, nonce) = server.open().await;
    let first = login(&key, &nonce, &[]);
    send(&mut a, first.clone()).await;
    assert_eq!(read(&mut a).await["type"], "ready");
    let (mut b, different) = server.open().await;
    assert_ne!(nonce, different);
    send(&mut b, first).await;
    closed(&mut b).await;
    let (mut b, nonce) = server.open().await;
    let mut wrong = login(&device(), &nonce, &[]);
    wrong["id"] = json!(id(&key));
    send(&mut b, wrong).await;
    closed(&mut b).await;
    send(&mut a, json!({"type":"ping"})).await;
    assert_eq!(read(&mut a).await["type"], "pong");
}

#[tokio::test]
async fn login_and_heartbeat_expire() {
    let server = Fixture::start().await;
    let (mut pending, _) = server.open().await;
    tokio::time::pause();
    tokio::time::advance(LOGIN + Duration::from_secs(1)).await;
    tokio::time::resume();
    closed(&mut pending).await;
    let mut a = server.login(&device(), &[], &[]).await;
    tokio::time::pause();
    tokio::time::advance(IDLE + Duration::from_secs(1)).await;
    tokio::time::resume();
    closed(&mut a).await;
}

#[tokio::test]
async fn malformed_or_oversized_values_close_the_socket() {
    let server = Fixture::start().await;
    let who = device();
    let (mut first, nonce) = server.open().await;
    let mut too_many = login(&who, &nonce, &[]);
    too_many["peers"] = json!(vec![id(&device()); 129]);
    send(&mut first, too_many).await;
    closed(&mut first).await;
    for payload in [
        json!({"type":"watch","peers":["AB".repeat(32)]}),
        json!({"type":"send","to":id(&device()),"body":"bad="}),
        json!({"type":"send","to":id(&device()),"body":"A".repeat(4100)}),
    ] {
        let mut socket = server.login(&who, &[], &[]).await;
        send(&mut socket, payload).await;
        closed(&mut socket).await;
    }
    assert!(protocol::valid_body(&"A".repeat(4096)));
}

#[tokio::test(start_paused = true)]
async fn sources_have_independent_expiring_quotas() {
    let mut admission = Admission::default();
    let ip = "127.0.0.1".parse().unwrap();
    for _ in 0..30 {
        assert!(admission.allow(ip));
    }
    assert!(!admission.allow(ip));
    assert!(admission.allow("::1".parse().unwrap()));
    tokio::time::advance(Duration::from_secs(60)).await;
    assert!(admission.allow(ip));
}

#[test]
fn bounded_mailbox_and_stale_owner_cannot_send_or_delete() {
    let directory = Directory::default();
    let alice = protocol::Id::try_from(id(&device())).unwrap();
    let bob = protocol::Id::try_from(id(&device())).unwrap();
    let old = directory.login(alice.clone(), [bob.clone()].into());
    let b = directory.login(bob.clone(), [alice.clone()].into());
    let new = directory.login(alice, [bob.clone()].into());
    old.watch(Default::default());
    assert!(!old.route(&bob, "AA".into()));
    drop(old);
    for _ in 0..16 {
        assert!(new.route(&bob, "AA".into()));
    }
    assert!(!new.route(&bob, "AA".into()));
    drop(b);
    assert!(!new.route(&bob, "AA".into()));
}

#[tokio::test]
async fn bounded_subscriptions_and_websocket_frames() {
    let server = Fixture::start().await;
    let mut a = server.login(&device(), &[], &[]).await;
    for _ in 0..6 {
        send(&mut a, json!({"type":"watch","peers":[]})).await;
    }
    closed(&mut a).await;
    let mut b = server.login(&device(), &[], &[]).await;
    send(
        &mut b,
        json!({"type":"ping","ignored":"x".repeat(protocol::MAX_MESSAGE)}),
    )
    .await;
    let reply = timeout(Duration::from_secs(3), b.next()).await.unwrap();
    assert!(!matches!(reply, Some(Ok(Frame::Text(_)))));
}

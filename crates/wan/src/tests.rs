use super::*;
use ed25519_dalek::{Signature, VerifyingKey};
use serde_json::{json, Value};

const ID: &str = "123456789";

fn prepare(user: &str) -> Value {
    json!({
        "type":"login","user_id":user, "ice_config_version":1, "heartbeat_version":1,
        "reconnect_version":1, "reconnect_token":"never-send",
    })
}

fn challenge(user: &str) -> Value {
    json!({
        "type":"login_challenge", "device_key_version":1,
        "user_id":user, "password_required":false, "nonce":"ab".repeat(32),
    })
}

fn accepted(user: &str) -> Value {
    json!({"type":"login","status":"success","device_key_version":1,"user_id":user})
}

fn exchange(login: &mut Login, stage: i32, msg: Value) -> Result<Value, String> {
    let response = login.exchange(stage, msg.to_string().as_bytes())?;
    if response.is_empty() {
        Ok(Value::Null)
    } else {
        parse(&response)
    }
}

fn new_host() -> Login {
    let mut host = Login::new(true).unwrap();
    assert_eq!(host.user_id(), "");
    exchange(&mut host, 0, prepare("")).unwrap();
    exchange(&mut host, 1, challenge("")).unwrap();
    let login = exchange(&mut host, 1, accepted("123456789@secret")).unwrap();
    assert_eq!(login, Value::Null);
    assert_eq!(host.user_id(), ID);
    host
}

fn reply(host: &mut Login) -> Value {
    let request = parse(&host.issue(ID).unwrap()).unwrap();
    assert_eq!(request["mode"], "once");
    assert_eq!(request["action"], "issue");
    json!({
        "type":"device_invite", "action":"issue", "mode":"once", "request_id":request["request_id"],
        "user_id":ID, "code":"ABCDEFGH", "status":"success", "invite_id":"generation",
        "expires_in":600, "remaining_uses":1,
    })
}

#[test]
fn canonicalizes_wss_for_the_native_parser() {
    assert_eq!(
        endpoint("WSS://Signal.Example").unwrap(),
        "wss://signal.example:443"
    );
    assert_eq!(
        endpoint("wss://[::1]:9099/signal").unwrap(),
        "wss://[::1]:9099/signal"
    );
    let path = format!("wss://example.org/{}", "a".repeat(250));
    for url in [
        "",
        "http://host",
        "ws://host",
        "wss:///host",
        "wss://host#secret",
        "wss://host/?token=secret",
        "wss://host:",
        "wss://host:0",
        "wss://host:65536",
        "wss://host:6h",
        "wss://u:p@host",
        "wss://@host",
        "wss://a\\b",
        "wss://host\0",
        "wss://host\r\n",
        "wss://host /",
        "wss://%65xample.com",
        &path,
    ] {
        assert!(endpoint(url).is_err(), "{url:?}");
    }
}

#[test]
fn reconnect_signs_the_expected_transcript_and_drops_the_password() {
    let mut host = new_host();
    let request = exchange(&mut host, 0, prepare("123456789@secret")).unwrap();
    assert_eq!(request["user_id"], ID);
    assert_eq!(request["ice_config_version"], 1);
    assert_eq!(request["heartbeat_version"], 1);
    assert!(!request.to_string().contains("secret"));
    assert!(!request.to_string().contains("reconnect"));
    let signed = exchange(&mut host, 1, challenge(ID)).unwrap();
    let proof = &signed["device_key"];
    let public = proof["public_key"].as_str().unwrap();
    let key_bytes = hex::decode(public).unwrap().try_into().unwrap();
    let key = VerifyingKey::from_bytes(&key_bytes).unwrap();
    let signature = hex::decode(proof["signature"].as_str().unwrap()).unwrap();
    let nonce = "ab".repeat(32);
    let message = format!(r#"["crossdesk.device-login.v1","{ID}","{public}","{nonce}"]"#);
    key.verify_strict(
        message.as_bytes(),
        &Signature::from_slice(&signature).unwrap(),
    )
    .unwrap();
    assert!(exchange(&mut host, 1, accepted("987654321")).is_err());
    assert!(host.issue(ID).is_err());
}

#[test]
fn invalid_challenges_and_downgrades_cannot_authenticate() {
    for (key, invalid) in [
        ("user_id", json!(ID)),
        ("device_key_version", json!(0)),
        ("password_required", json!(true)),
        ("nonce", json!("AA".repeat(32))),
        ("nonce", json!("short")),
    ] {
        let mut host = Login::new(true).unwrap();
        exchange(&mut host, 0, prepare("")).unwrap();
        let mut packet = challenge("");
        packet[key] = invalid;
        assert!(exchange(&mut host, 1, packet).is_err());
        assert!(exchange(&mut host, 1, accepted(ID)).is_err());
        assert!(host.issue(ID).is_err());
    }
    let mut host = Login::new(true).unwrap();
    exchange(&mut host, 0, prepare("")).unwrap();
    exchange(&mut host, 1, challenge("")).unwrap();
    let mut login = accepted(ID);
    login["device_key_version"] = json!(0);
    assert!(exchange(&mut host, 1, login).is_err());
    assert!(host.issue(ID).is_err());
}

#[test]
fn issue_and_consume_a_single_use_invitation() {
    let mut host = new_host();
    assert!(host.issue("987654321").is_err());
    let stale = reply(&mut host);
    let current = reply(&mut host);
    assert!(host
        .receive(stale.to_string().as_bytes())
        .unwrap()
        .is_none());
    let wire = current.to_string();
    let invite = host.receive(wire.as_bytes()).unwrap().unwrap();
    assert_eq!(invite, host.invitation(ID).unwrap());
    assert_eq!(target(&invite).unwrap(), "123456789@invite:ABCDEFGH");
    let used =
        json!({"type":"device_invite","action":"used","user_id":ID,"invite_id":"generation"});
    assert!(host.receive(used.to_string().as_bytes()).unwrap().is_none());
    assert!(host.receive(wire.as_bytes()).unwrap().is_none());
    assert!(host.invitation(ID).is_err());
}

#[test]
fn propagate_server_ttl_and_only_the_current_consumption_notice() {
    use std::time::{Duration, Instant};
    let mut host = new_host();
    let before = Instant::now();
    let mut response = reply(&mut host);
    let sent = Instant::now();
    response["expires_in"] = json!(75);
    let Some(InviteUpdate::Issued { invite, expires }) = host
        .receive_update(response.to_string().as_bytes())
        .unwrap()
    else {
        panic!("missing invitation");
    };
    let ttl = Duration::from_secs(75);
    assert!((before + ttl..=sent + ttl).contains(&expires));
    assert_eq!(host.invitation(ID).unwrap(), invite);

    let mut used = json!({"type":"device_invite","action":"used","user_id":ID,"invite_id":"old"});
    assert!(host
        .receive_update(used.to_string().as_bytes())
        .unwrap()
        .is_none());
    assert_eq!(host.invitation(ID).unwrap(), invite);
    used["invite_id"] = json!("generation");
    let wire = used.to_string();
    assert!(matches!(
        host.receive_update(wire.as_bytes()),
        Ok(Some(InviteUpdate::Used))
    ));
    assert!(host.receive_update(wire.as_bytes()).unwrap().is_none());
    assert!(host.invitation(ID).is_err());
}

#[test]
fn delayed_issue_reply_cannot_extend_a_spent_lifetime() {
    use std::time::{Duration, Instant};
    let mut response = reply(&mut new_host());
    response["expires_in"] = json!(1);
    let mut invites = invite::Invites::Requested {
        id: response["request_id"].as_str().unwrap().into(),
        sent: Instant::now() - Duration::from_secs(2),
    };
    assert!(matches!(invites.receive(ID, &response), Err(e) if e == EXPIRED));
    assert!(invites.current().is_err());
}

#[test]
fn rejects_reusable_or_expired_server_responses() {
    let mut host = new_host();
    for (key, invalid) in [
        ("mode", json!("timed")),
        ("status", json!("failed")),
        ("remaining_uses", json!(2)),
        ("expires_in", json!(0)),
        ("expires_in", json!(601)),
        ("code", json!("password")),
    ] {
        let mut packet = reply(&mut host);
        packet[key] = invalid;
        assert!(host.receive(packet.to_string().as_bytes()).is_err());
        assert!(host.invitation(ID).is_err());
    }
}

#[test]
fn viewers_can_only_join_with_typed_codes() {
    let mut viewer = Login::new(false).unwrap();
    assert_eq!(viewer.user_id(), "cli");
    assert!(viewer.issue(ID).is_err());
    for value in [
        "123456789@secret",
        "123456789@invite:ABCDEFGH",
        "WAN1-123456789-ABCDEF01",
        "WAN1-123456789-ABCDEFGH ",
        "WAN1-123456789-ABCDEFGH\0",
        "WAN1-12345678-ABCDEFGH",
        "WAN1-cli-123456789-ABCDEFGH",
    ] {
        assert!(target(value).is_err());
    }
}

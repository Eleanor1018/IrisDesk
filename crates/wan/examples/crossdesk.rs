//! Exercise registration and one-use admission against the upstream server
//! implementation over stdin/stdout. See the crate README for setup.
use iris_wan::{target, Login};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let binary = std::env::args_os()
        .nth(1)
        .ok_or("expected path to fixture")?;
    let mut server = Command::new(binary)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = server.stdin.take().ok_or("no server stdin")?;
    let mut output = BufReader::new(server.stdout.take().ok_or("no server stdout")?);
    let mut send = |session: usize, data: Value| -> Result<Value, Box<dyn std::error::Error>> {
        writeln!(input, "{}", json!({"session":session, "data":data}))?;
        let mut line = String::new();
        output.read_line(&mut line)?;
        Ok(serde_json::from_str(&line)?)
    };

    let mut host = Login::new(true)?;
    let login = json!({"type":"login", "user_id":host.user_id(), "ice_config_version":1,
                       "heartbeat_version":1, "join_delivery_version":1});
    let req = host.exchange(0, login.to_string().as_bytes())?;
    let challenge = send(0, serde_json::from_slice(&req)?)?;
    assert_eq!(challenge[0]["data"]["type"], "login_challenge");
    let signed = host.exchange(1, challenge[0]["data"].to_string().as_bytes())?;
    let accepted = send(0, serde_json::from_slice(&signed)?)?;
    assert_eq!(accepted[0]["data"]["status"], "success");
    assert!(host
        .exchange(1, accepted[0]["data"].to_string().as_bytes())?
        .is_empty());

    let id = host.user_id().to_owned();
    let response = send(0, serde_json::from_slice(&host.issue(&id)?)?)?;
    let invitation = host
        .receive(response[0]["data"].to_string().as_bytes())?
        .ok_or("no invite")?;
    for index in 1..=2 {
        let viewer = Login::new(false)?;
        let response = send(
            index,
            json!({"type":"login", "user_id":viewer.user_id(),
                                         "ice_config_version":1,"join_delivery_version":1}),
        )?;
        assert_eq!(response[0]["data"]["status"], "success");
        let viewer_id = response[0]["data"]["user_id"]
            .as_str()
            .ok_or("no viewer ID")?;
        assert!(viewer_id.starts_with("cli-"));
        let joined = send(
            index,
            json!({"type":"join_transmission","user_id":viewer_id,
                                         "transmission_id":target(&invitation)?,"request_id":"1"}),
        )?;
        if index == 1 {
            assert_eq!(joined[0]["session"], 0);
            assert_eq!(joined[0]["data"]["action"], "used");
            host.receive(joined[0]["data"].to_string().as_bytes())?;
            assert!(host.invitation(&id).is_err());
            assert_eq!(joined[1]["data"]["status"], "success");
        } else {
            assert_eq!(joined[0]["data"]["status"], "failed");
        }
    }
    drop(input);
    assert!(server.wait()?.success());
    println!("Host authenticated. One viewer admitted. Replay denied.");
    Ok(())
}

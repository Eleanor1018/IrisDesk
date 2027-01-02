//! Interrupt a real mobile worker by exiting its process without Bye or End.
//! Pass only loopback fixture data through a private pipe, never argv or logs.
use super::*;
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
};

pub(super) fn viewer() -> Result<(), String> {
    let mut data = Vec::new();
    std::io::stdin().take(352).read_to_end(&mut data).unwrap();
    let seed: [u8; 32] = data[..32].try_into().unwrap();
    let peer = CString::new(&data[32..96]).unwrap();
    let endpoint = CString::new(&data[96..]).unwrap();
    let origin = desk::origin().ok_or("missing test origin")?;
    assert!(origin
        .strip_prefix("wss://127.0.0.1:")
        .and_then(|n| n.parse::<u16>().ok())
        .is_some());
    assert!(endpoint
        .as_bytes()
        .starts_with(format!("{origin}/d/").as_bytes()));
    let directory = unsafe { iris_mobile_directory(Some(&seed), endpoint.as_ptr(), peer.as_ptr()) };
    let dir = unsafe { directory.as_ref() };
    until("host online in child", || {
        let mut buf = [0u8; 16384];
        let n = unsafe { iris_mobile_snapshot(dir, buf.as_mut_ptr().cast(), buf.len()) };
        assert!(n > 0);
        let s: Value = serde_json::from_slice(&buf[..n as usize]).unwrap();
        s["online"][0] == peer.to_str().unwrap()
    });
    let phone = Phone(unsafe { iris_mobile_dial(dir, peer.as_ptr(), 1, 1) });
    until("child first frame", || phone.present(1));
    until("child streaming", || phone.status()["phase"] == "streaming");
    std::thread::sleep(Duration::from_millis(800));
    std::process::exit(0);
}

pub(super) fn interrupt(
    host: &AppHandle,
    seed: &[u8; 32],
    endpoint: &CString,
    mobile_id: &str,
) -> Result<(), String> {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .arg("mobile-restart")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    {
        let mut input = child.stdin.take().unwrap();
        input.write_all(seed).unwrap();
        input.write_all(host.id().as_bytes()).unwrap();
        input.write_all(endpoint.as_bytes()).unwrap();
    }
    until("approval before exit", || {
        let s = host.snapshot();
        s.phase == Phase::Approval && s.peer_id == mobile_id
    });
    approve(host.snapshot().approval_id, true, false, host.state())?;
    until("control before exit", || {
        let s = host.snapshot();
        s.phase == Phase::Streaming && s.control_granted
    });
    assert!(child.wait().unwrap().success());
    // Redial within one heartbeat, before the old transport times out.
    std::thread::sleep(Duration::from_millis(800));
    Ok(())
}

//! Map MiniRTC's local routing envelopes to its IP-direct wire protocol.
//! Never forward the callback verbatim or accept a change of session/role.

use serde::Deserialize;
use serde_json::json;

const INVALID: &str = "无效的 MiniRTC 直连信令";
const END: &str = "a=end-of-candidates\r\n";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalSignal {
    transmission_id: String,
    user_id: String,
    remote_user_id: String,
    #[serde(rename = "type")]
    kind: String,
    sdp: String,
    ufrag: Option<String>,
}

/// Only the viewer offers. Both peers may emit trickled ICE candidates.
pub fn translate(local: &[u8], sid: &str, viewer: bool) -> Result<Vec<u8>, String> {
    if local.len() > 256 * 1024
        || sid.is_empty()
        || sid.len() > 128
        || !sid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(INVALID.into());
    }
    let message: LocalSignal = serde_json::from_slice(local).map_err(|_| INVALID)?;
    let (src, dst) = if viewer {
        ("viewer", "host")
    } else {
        ("host", "viewer")
    };
    if message.transmission_id != sid || message.user_id != src || message.remote_user_id != dst {
        return Err("信令与本次直连会话不匹配".into());
    }
    if message.sdp.is_empty() || message.sdp.contains('\0') {
        return Err(INVALID.into());
    }

    let wire = match (message.kind.as_str(), viewer) {
        ("offer", true) | ("answer", false) => {
            json!({"type": message.kind, "session_id": sid, "sdp": message.sdp})
        }
        ("new_candidate", _) => {
            let ufrag = message
                .ufrag
                .filter(|s| !s.is_empty() && s.len() <= 256 && !s.contains('\0'))
                .ok_or(INVALID)?;
            let mut candidate = json!({"type":"candidate", "session_id":sid, "ufrag":ufrag});
            if message.sdp == END {
                candidate["end_of_candidates"] = json!(true);
            } else {
                candidate["candidate"] = message.sdp.into();
            }
            candidate
        }
        _ => return Err(INVALID.into()),
    };
    let data = serde_json::to_vec(&wire).map_err(|_| INVALID)?;
    if data.len() > iris_lan::MAX_MESSAGE {
        return Err("MiniRTC 直连信令超出传输上限".into());
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{Event, Frame, Peer};
    use iris_protocol::Lane;
    use serde_json::Value;
    use std::{
        thread,
        time::{Duration, Instant},
    };

    const SID: &str = "9b51c2ab1b4a46ae9190a37a988c53f9";

    fn local(kind: &str, viewer: bool, sdp: &str) -> Value {
        json!({
            "type":kind, "transmission_id":SID,
            "user_id": if viewer {"viewer"} else {"host"},
            "remote_user_id": if viewer {"host"} else {"viewer"},
            "sdp":sdp
        })
    }

    fn wire(v: &Value, viewer: bool) -> Value {
        let data = translate(v.to_string().as_bytes(), SID, viewer).unwrap();
        serde_json::from_slice(&data).unwrap()
    }

    #[test]
    fn descriptions_drop_route_fields() {
        for (kind, viewer) in [("offer", true), ("answer", false)] {
            let sdp = "v=0\r\na=ice-ufrag:abcd\r\n";
            assert_eq!(
                wire(&local(kind, viewer, sdp), viewer),
                json!({"session_id":SID,"type":kind,"sdp":sdp})
            );
        }
    }

    #[test]
    fn trickle_and_end_have_distinct_fields() {
        let sdp = "a=candidate:1 1 UDP 1234 192.168.0.1 50000 typ host\r\n";
        let mut v = local("new_candidate", false, sdp);
        assert!(translate(v.to_string().as_bytes(), SID, false).is_err());
        v["ufrag"] = json!("abcd");
        assert_eq!(
            wire(&v, false),
            json!({"type":"candidate","session_id":SID,
            "ufrag":"abcd","candidate":sdp})
        );
        v["sdp"] = json!(END);
        assert_eq!(
            wire(&v, false),
            json!({"type":"candidate","session_id":SID,
            "ufrag":"abcd","end_of_candidates":true})
        );
    }

    #[test]
    fn rejects_cross_session_misrouted_or_malformed_signals() {
        for field in [
            "transmission_id",
            "user_id",
            "remote_user_id",
            "session_id",
            "type",
        ] {
            let mut v = local("offer", true, "v=0");
            v[field] = json!("stale");
            assert!(translate(v.to_string().as_bytes(), SID, true).is_err());
        }
        for invalid in [
            local("answer", true, "v=0"),
            local("offer", true, ""),
            local("offer", true, "a\0b"),
            local("offer", true, &"x".repeat(iris_lan::MAX_MESSAGE)),
        ] {
            assert!(translate(invalid.to_string().as_bytes(), SID, true).is_err());
        }
        assert!(translate(b"{}", SID, false).is_err());
        assert!(translate(b"not JSON", SID, false).is_err());
    }

    // Four vertical stripes, with neutral NV12 chroma. Sample their centers
    // after decoding so the test tolerates rate adaptation and lossy H.264.
    fn stripes() -> Frame {
        let (w, h) = (640, 384);
        let mut pixels = vec![128; w * h * 3 / 2];
        for line in pixels[..w * h].chunks_exact_mut(w) {
            for (x, stripe) in line.chunks_exact_mut(w / 4).enumerate() {
                stripe.fill(if x % 2 == 0 { 32 } else { 215 });
            }
        }
        Frame {
            width: w as i32,
            height: h as i32,
            bytes: pixels.into(),
        }
    }

    fn check_stripes(frame: &Frame) {
        let (w, h) = (frame.width as usize, frame.height as usize);
        assert_eq!(frame.bytes.len(), w * h * 3 / 2);
        for i in 0..4 {
            let luma = frame.bytes[h / 2 * w + w * (i * 2 + 1) / 8];
            assert!(
                if i % 2 == 0 { luma < 80 } else { luma > 170 },
                "stripe {i}: Y={luma}"
            );
        }
    }

    #[derive(Default, Debug)]
    struct Progress {
        connected: bool,
        secure: bool,
        path: &'static str,
        reliable: bool,
        cursor: bool,
    }

    fn pump(from: &Peer, to: &Peer, viewer: bool, progress: &mut Progress) -> Result<(), String> {
        assert!(from.healthy(), "native callback failed");
        let expected = if viewer { "host" } else { "viewer" };
        for event in from.events.try_iter() {
            match event {
                Event::Outbound(data) => to.signal(&translate(&data, SID, viewer)?)?,
                Event::Connection(code, remote) => {
                    assert_eq!(remote, expected);
                    match code {
                        0 | 2 => {}
                        1 => progress.connected = true,
                        _ => panic!("connection failed on peer facing {expected}: {code}"),
                    }
                }
                Event::Stats {
                    remote,
                    relay,
                    secure,
                    path_detail,
                    ..
                } => {
                    assert_eq!(remote, expected);
                    assert!(!relay);
                    assert!(!progress.secure || secure, "SRTP lost");
                    progress.secure = secure;
                    progress.path = path_detail;
                }
                Event::Data {
                    remote,
                    lane,
                    bytes,
                } => {
                    assert_eq!(remote, expected);
                    if lane == Lane::Motion {
                        assert_eq!(bytes, b"motion");
                        progress.cursor = true;
                    } else {
                        assert_eq!(bytes, b"confirm");
                        progress.reliable = true;
                    }
                }
                Event::Failed => panic!("direct signaling failed on peer facing {expected}"),
                Event::Signal(..) | Event::Message(..) => panic!("unexpected server signaling"),
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "uses a private LAN interface and native SDP callbacks"]
    fn reject_video_only_srtp() -> Result<(), String> {
        let ip = iris_lan::local_ip()?.to_string();
        let host = Peer::new("", true, false, true, false)?;
        let viewer = Peer::new("", false, false, true, false)?;
        host.direct(SID, &ip, &ip, false)?;
        viewer.direct(SID, &ip, &ip, true)?;
        let deadline = Instant::now() + Duration::from_secs(6);
        let mut offered = false;
        while Instant::now() < deadline {
            for e in viewer.events.try_iter() {
                if let Event::Outbound(bytes) = e {
                    let mut msg: Value =
                        serde_json::from_slice(&translate(&bytes, SID, true)?).unwrap();
                    if msg["type"] != "offer" {
                        continue;
                    }
                    let sdp = msg["sdp"].as_str().unwrap();
                    let legacy = sdp.replace("a=x-minirtc-audio-data-srtp:1\r\n", "");
                    assert!(legacy.len() < sdp.len());
                    msg["sdp"] = json!(legacy);
                    offered = true;
                    if host.signal(&serde_json::to_vec(&msg).unwrap()).is_err() {
                        return Ok(());
                    }
                }
            }
            for e in host.events.try_iter() {
                match e {
                    Event::Failed | Event::Connection(3.., _) if offered => return Ok(()),
                    Event::Connection(1, _) | Event::Data { .. } => {
                        panic!("legacy peer was accepted")
                    }
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
        Err("missing explicit SRTP rejection".into())
    }

    /// Exercises actual ICE, DTLS-SRTP, reliable + best-effort streams and H.264.
    /// Uses a private NIC because MiniRTC rejects loopback ICE. All signaling
    /// stays in memory. No real capture, input injection or external servers.
    #[test]
    #[ignore = "requires a private LAN interface and real MiniRTC codec/ICE threads"]
    fn synthetic_media() -> Result<(), String> {
        check_media(&iris_lan::local_ip()?.to_string())
    }

    #[test]
    fn ipv6_loopback_is_not_a_lan_peer() -> Result<(), String> {
        let host = Peer::new("", true, false, true, false)?;
        assert!(host.direct(SID, "::1", "::1", false).is_err());
        Ok(())
    }

    fn check_media(ip: &str) -> Result<(), String> {
        let host = Peer::new("", true, false, true, false)?;
        let viewer = Peer::new("", false, false, true, false)?;
        host.direct(SID, ip, ip, false)?;
        viewer.direct(SID, ip, ip, true)?;
        let mut h = Progress::default();
        let mut v = Progress::default();
        let start = Instant::now();
        let mut next = start;
        let mut sent = false;
        let mut switched = false;
        let mut decoded = false;
        let landscape = stripes();
        let mut pixels = vec![128; 384 * 640 * 3 / 2];
        pixels[..384 * 640].fill(112);
        let portrait = Frame {
            width: 384,
            height: 640,
            bytes: pixels.into(),
        };
        while start.elapsed() < Duration::from_secs(20) {
            pump(&viewer, &host, true, &mut v)?;
            pump(&host, &viewer, false, &mut h)?;
            if h.connected && v.connected && Instant::now() >= next {
                next = Instant::now() + Duration::from_millis(34);
                viewer.accept_frames("host");
                if !sent {
                    sent = viewer.send("host", b"confirm", Lane::Control)?;
                }
                if !v.cursor {
                    host.send("viewer", b"motion", Lane::Motion)?;
                }
                host.frame("viewer", if switched { &portrait } else { &landscape })?;
            }
            if let Some(received) = viewer.take() {
                if !switched {
                    check_stripes(&received);
                    host.reset_video("viewer")?;
                    switched = true;
                } else if received.height > received.width {
                    // Previously transmitted landscape packets can still arrive.
                    // Match the synthetic second monitor after adaptive scaling.
                    let (w, h) = (received.width as usize, received.height as usize);
                    for i in 0..4 {
                        let y = received.bytes[h / 2 * w + w * (2 * i + 1) / 8];
                        assert!(y.abs_diff(112) < 20, "portrait sample {i}: Y={y}");
                    }
                    decoded = true;
                }
            }
            if h.secure && v.secure && h.reliable && v.cursor && decoded {
                let family = if ip.contains(':') { "IPv6" } else { "IPv4" };
                assert_eq!((h.path, v.path), (family, family));
                eprintln!(
                    "P2P + SRTP, display switch, control and cursor verified in {:?}",
                    start.elapsed()
                );
                return Ok(());
            }
            thread::sleep(Duration::from_millis(2));
        }
        Err(format!(
            "MiniRTC timeout: host={h:?} viewer={v:?} switched={switched} decoded={decoded}"
        ))
    }
}

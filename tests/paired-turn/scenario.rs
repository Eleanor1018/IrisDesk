use mock::{probe, CAPTURES, INPUTS, PRESENTED, RECEIVED, STARTS};
use model::{Access, Quality};
use std::{
    sync::atomic::Ordering::SeqCst,
    time::{Duration, Instant},
};
mod desk_live;
mod detail;
mod first_share;
mod latency;

// Only log fixed categories and counters. A Status contains private addresses,
// invitations, device identities and errors returned by platform services.
fn diagnostics(host: &Status, viewer: &Status) -> String {
    fn phase(s: &Status) -> &'static str {
        match s.phase {
            Phase::Idle => "idle",
            Phase::Starting => "starting",
            Phase::Waiting => "waiting",
            Phase::Connecting => "connecting",
            Phase::Approval => "approval",
            Phase::Streaming => "streaming",
            Phase::Error => match s.message.as_str() {
                "对方的会话发生错误，连接已结束" => "error:remote",
                "未按时确认或收到首帧，已断开" => "error:first-frame",
                "连接已中断，按键和权限已释放。请重新邀请" => {
                    "error:interrupted"
                }
                "会话消息与当前授权状态不符" => "error:protocol",
                "会话异常终止，请重新连接" => "error:panic",
                _ => "error:other",
            },
        }
    }
    format!(
        "host={} {}x{} viewer={} {}x{} presented={} repaired={}",
        phase(host),
        host.width,
        host.height,
        phase(viewer),
        viewer.width,
        viewer.height,
        PRESENTED.load(SeqCst),
        detail::REPAIRED.load(SeqCst)
    )
}

fn wait(
    name: &str,
    host: &AppHandle,
    viewer: &AppHandle,
    mut check: impl FnMut(&Status, &Status) -> bool,
) {
    wait_state(name, host, viewer, |h, v| {
        assert!(
            h.invite.is_empty() && v.invite.is_empty(),
            "private invitation exposed"
        );
        check(h, v)
    })
}

fn wait_state(
    name: &str,
    host: &AppHandle,
    viewer: &AppHandle,
    mut check: impl FnMut(&Status, &Status) -> bool,
) {
    let start = Instant::now();
    loop {
        let (h, v) = (host.snapshot(), viewer.snapshot());
        if !mock::clipboard::BUSY.load(SeqCst) && !mock::clipboard::PAIRED.load(SeqCst) {
            assert!(!h.clipboard_granted && !v.clipboard_granted);
        }
        assert!(
            h.phase != Phase::Error && v.phase != Phase::Error,
            "session failed while waiting for {name}: {}",
            diagnostics(&h, &v)
        );
        if check(&h, &v) {
            println!("PASS {name} ({:?})", start.elapsed());
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(55),
            "timeout waiting for {name}: {}",
            diagnostics(&h, &v)
        );
        std::thread::sleep(Duration::from_millis(10))
    }
}

fn main() -> Result<(), String> {
    let benchmark = std::env::args().nth(1);
    if let Some(mode @ ("desk-auto" | "desk-relay" | "desk-handover")) = benchmark.as_deref() {
        return desk_live::run(mode != "desk-auto", mode == "desk-handover")
            .map_err(|_| "desk check failed".into());
    }
    let force = benchmark.as_deref() != Some("auto");
    let server = if let Some(mode) = &benchmark {
        assert!(matches!(mode.as_str(), "auto" | "relay"));
        let mut line = String::new();
        std::io::stdin()
            .read_line(&mut line)
            .map_err(|_| "missing endpoint")?;
        iris_wan::endpoint(line.trim())?
    } else {
        let server = std::env::var("IRIS_WSS_URL").unwrap();
        assert!(server
            .strip_prefix("wss://127.0.0.1:")
            .or_else(|| server.strip_prefix("wss://[::1]:"))
            .unwrap()
            .parse::<u16>()
            .is_ok());
        let path = std::env::var("IRIS_FIXTURE_PROFILE_PATH").unwrap_or_default();
        if !path.is_empty() {
            return first_share::run(&server, &path);
        }
        server
    };
    let (host, viewer) = (AppHandle::new(), AppHandle::new());
    let (hid, vid) = (host.id(), viewer.id());
    host.state::<Devices>().pin(&vid, "viewer", &server)?;
    viewer.state::<Devices>().pin(&hid, "host", &server)?;
    calls::set_directory(host.clone(), server.clone())?;
    calls::set_directory(viewer.clone(), server)?;
    calls::set_access(host.clone(), vid.clone(), Access::Control)?;
    wait("mutual presence", &host, &viewer, |h, v| {
        h.peers[0].online && v.peers[0].online
    });
    let text_test =
        benchmark.is_none() && std::env::var("IRIS_FIXTURE_TEXT_SIZE").is_ok_and(|s| !s.is_empty());
    let hw = std::env::var("IRIS_FIXTURE_SOFTWARE_HOST").as_deref() != Ok("1");
    if text_test {
        if !hw {
            host.state::<Devices>()
                .set_host_media(Quality::Text, false)?;
        }
        println!("DETAIL host hardware preference={hw}");
    }
    detail::ENABLED.store(text_test, SeqCst);
    let latency_mode = std::env::var("IRIS_FIXTURE_LATENCY").unwrap_or_default();
    let measuring = benchmark.is_none() && !latency_mode.is_empty();
    latency::ENABLED.store(measuring, SeqCst);
    calls::dial_peer(
        viewer.clone(),
        hid.clone(),
        if measuring {
            Quality::Smooth
        } else {
            Quality::Text
        },
        true,
        force,
        false,
        None,
    )?;

    let mut interrupted = None::<Instant>;
    for round in 1..=2 {
        wait("both peers streaming", &host, &viewer, |h, v| {
            h.phase == Phase::Streaming
                && v.phase == Phase::Streaming
                && h.peers[0].online
                && v.peers[0].online
                && matches!(h.route.as_str(), "P2P" | "TURN")
                && matches!(v.route.as_str(), "P2P" | "TURN")
                && (!force || (h.route == "TURN" && v.route == "TURN"))
                && PRESENTED.load(SeqCst) == round
        });
        let (h, v) = (host.snapshot(), viewer.snapshot());
        if let Some(start) = interrupted {
            println!(
                "PASS interruption to resumed stream ({:?})",
                start.elapsed()
            );
        }
        assert!(v.timing.connect_ms > 0);
        assert_eq!(v.timing.recovery_ms > 0, round > 1);
        assert_eq!(h.timing.connect_ms, 0);
        println!(
            "TIMING connect={}ms recovery={}ms",
            v.timing.connect_ms, v.timing.recovery_ms
        );
        assert!(h.peer_id == vid && v.peer_id == hid);
        assert!(h.control_granted && v.control_granted);
        assert!(!h.reconnecting && !v.reconnecting);
        assert_eq!(STARTS.load(SeqCst), round);
        assert_eq!(CAPTURES.load(SeqCst), 1);
        assert_eq!(INPUTS.load(SeqCst), 1);
        wait(
            "authorized keyboard, text, mouse and release",
            &host,
            &viewer,
            |_, _| RECEIVED.lock().unwrap().len() >= round * probe().len(),
        );
        let expected: Vec<_> = (0..round).flat_map(|_| probe()).collect();
        assert_eq!(*RECEIVED.lock().unwrap(), expected);
        for status in [&h, &v] {
            match status.route.as_str() {
                "P2P" => assert!(matches!(status.path_detail, "IPv4" | "IPv6")),
                // The other end alone can be relaying in automatic mode.
                "TURN" if !force && status.path_detail.is_empty() => {}
                "TURN" => assert!(matches!(status.path_detail, "UDP" | "TCP" | "TLS")),
                _ => unreachable!(),
            }
        }
        if benchmark.is_some() {
            println!(
                "MEASURE {}/{} {}/{} {}",
                h.route, h.path_detail, v.route, v.path_detail, v.timing.connect_ms
            );
            break;
        }
        if measuring {
            assert_eq!((h.path_detail, v.path_detail), ("TCP", "TCP"));
            latency::run(latency_mode == "slow");
            assert_eq!(STARTS.load(SeqCst), 1);
            assert_eq!(PRESENTED.load(SeqCst), 1);
            break;
        }
        if round == 1 {
            if text_test {
                let mut reported = false;
                wait(
                    "native text detail restored without new captures",
                    &host,
                    &viewer,
                    |h, v| {
                        if !h.hardware.is_empty() {
                            if !reported {
                                println!("DETAIL host encoder={}", h.hardware);
                                reported = true;
                            }
                            if cfg!(target_os = "macos") {
                                let expected = if hw {
                                    "VideoToolbox (H.264 HW)"
                                } else {
                                    "OpenH264"
                                };
                                assert!(
                                    h.hardware.contains(expected),
                                    "expected {expected} encoder"
                                );
                            }
                        }
                        assert!(
                            h.phase == Phase::Streaming && v.phase == Phase::Streaming,
                            "text stream ended: {}",
                            diagnostics(h, v)
                        );
                        reported && detail::refined()
                    },
                );
            }
            interrupted = Some(Instant::now());
            std::fs::write("cut-turn", b"").unwrap();
            let fault = std::env::var("IRIS_FIXTURE_HANDOVER").unwrap_or_default();
            if matches!(fault.as_str(), "directory" | "jitter") {
                let mut saw_offline = false;
                // Observe beyond the full media grace window. A route must
                // recover in place, with the same authorization and capture.
                wait("single continuous stream", &host, &viewer, |h, v| {
                    saw_offline |= !h.peers[0].online && !v.peers[0].online;
                    assert!(h.phase == Phase::Streaming && v.phase == Phase::Streaming);
                    assert!(h.control_granted && v.control_granted);
                    assert!(h.route == "TURN" && v.route == "TURN");
                    assert_eq!(STARTS.load(SeqCst), 1);
                    assert_eq!(PRESENTED.load(SeqCst), 1);
                    assert_eq!(CAPTURES.load(SeqCst), 1);
                    assert_eq!(INPUTS.load(SeqCst), 1);
                    interrupted.unwrap().elapsed() >= Duration::from_secs(9)
                        && h.peers[0].online
                        && v.peers[0].online
                        && v.fps > 0
                });
                assert!(fault != "directory" || saw_offline);
                assert_eq!(*RECEIVED.lock().unwrap(), expected);
                break;
            }
            wait(
                "both peers released old capture and input",
                &host,
                &viewer,
                |h, v| {
                    h.reconnecting
                        && v.reconnecting
                        && INPUTS.load(SeqCst) == 0
                        && CAPTURES.load(SeqCst) == 0
                },
            );
            let side = std::env::var("IRIS_FIXTURE_STOP").unwrap_or_default();
            if !side.is_empty() {
                wait("both directories offline", &host, &viewer, |h, v| {
                    !h.peers[0].online && !v.peers[0].online
                });
                let local = if side == "host" { &host } else { &viewer };
                local.state::<Controller>().shutdown(false);
                wait(
                    "offline stop honored after re-login",
                    &host,
                    &viewer,
                    |h, v| {
                        host.finished()
                            && viewer.finished()
                            && h.peers[0].online
                            && v.peers[0].online
                    },
                );
                assert!(interrupted.unwrap().elapsed() < Duration::from_secs(20));
                assert_eq!(STARTS.load(SeqCst), 1);
                assert_eq!(PRESENTED.load(SeqCst), 1);
                assert_eq!(INPUTS.load(SeqCst), 0);
                assert_eq!(CAPTURES.load(SeqCst), 0);
                host.state::<calls::Hub>().clear();
                viewer.state::<calls::Hub>().clear();
                return Ok(());
            }
        }
    }
    calls::set_access(host.clone(), vid, Access::Ask)?;
    wait(
        "both peers stopped after revocation",
        &host,
        &viewer,
        |_, _| host.finished() && viewer.finished(),
    );
    assert_eq!(INPUTS.load(SeqCst), 0);
    assert_eq!(CAPTURES.load(SeqCst), 0);
    host.state::<calls::Hub>().clear();
    viewer.state::<calls::Hub>().clear();
    Ok(())
}

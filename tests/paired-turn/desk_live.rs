//! Exercise the real short-code registration and desktop session entry points.
//! Only test identities survive between runs. Both app profiles start empty.
use super::*;
use first_share::{confirm, end, manual};
use mock::{HELD_FRAMES, HOLD_PRESENTATION};
use model::{Presence, Role};
use std::{io::Read, path::Path};

pub(super) fn device(dir: &Path, seed: [u8; 32], mode: desk::Mode) -> AppHandle {
    let app = AppHandle::open_seeded(&dir.join("devices.sqlite"), seed);
    let controller = app.state::<Controller>();
    *controller.profile.lock().unwrap() = service::Profile::open(dir);
    let blank = app.snapshot();
    assert!(blank.default_server.is_empty() && blank.directory.is_empty());
    assert!(blank.peers.is_empty() && blank.devices.is_empty());
    desk::reconfigure(&app);
    assert!(app.snapshot().desk_available);
    // An early attempt must never send the user to server settings.
    assert_eq!(
        dial(&app, "123456789", "ABCDEFGHJK", true).unwrap_err(),
        "设备服务尚未连接，请稍后重试"
    );
    desk::configure_desk(app.clone(), mode);
    app
}

pub(super) fn close_device(app: &AppHandle) {
    desk::configure_desk(app.clone(), desk::Mode::Lan);
    let controller = app.state::<Controller>();
    controller.shutdown(true);
    controller.lobby.reset(false);
    app.state::<calls::Hub>().clear();
}

fn reopen(app: AppHandle, dir: &Path, seed: [u8; 32]) -> AppHandle {
    close_device(&app);
    drop(app);
    let app = AppHandle::open_seeded(&dir.join("devices.sqlite"), seed);
    *app.state::<Controller>().profile.lock().unwrap() = service::Profile::open(dir);
    let saved = app.snapshot();
    assert_eq!(saved.peers.len(), 1);
    assert_eq!(saved.peers[0].access, Access::Ask);
    assert!(!saved.directory.is_empty() && saved.directory == saved.default_server);
    desk::reconfigure(&app);
    restore_directory(app.clone());
    desk::configure_desk(app.clone(), desk::Mode::Share);
    app
}

pub(super) fn published(s: &Status) -> bool {
    assert!(s.desk_error.is_empty() && s.service_error.is_empty());
    s.desk_connected
        && s.desk_number.len() == 9
        && s.desk_number.bytes().all(|n| n.is_ascii_digit())
        && s.desk_pin.len() == 10
        && (1..=300).contains(&s.desk_remaining_secs)
        && s.presence == Presence::Online
        && !s.default_server.is_empty()
        && s.directory == s.default_server
}

fn dial(viewer: &AppHandle, number: &str, pin: &str, relay: bool) -> Result<(), String> {
    let mut options = manual(
        Role::Viewer,
        viewer.snapshot().default_server,
        format!("IRIS1-{number}-{pin}"),
    );
    options.relay = relay;
    start(options, viewer.clone())
}

fn reject_code(host: &AppHandle, viewer: &AppHandle, pin: &str, relay: bool) -> Result<(), String> {
    let original = host.snapshot();
    let before = STARTS.load(SeqCst);
    dial(viewer, &original.desk_number, pin, relay)?;
    let started = Instant::now();
    while !viewer.finished() {
        assert!(host.finished() && host.snapshot().phase == Phase::Idle);
        assert!(started.elapsed() < Duration::from_secs(15));
        std::thread::sleep(Duration::from_millis(10));
    }
    let v = viewer.snapshot();
    assert!(v.phase == Phase::Error && v.message == "设备不可用或协助码已失效，请核对后重试");
    assert!(host.finished() && host.snapshot().desk_pin == original.desk_pin);
    assert_eq!(STARTS.load(SeqCst), before);
    assert_eq!(INPUTS.load(SeqCst), 0);
    dismiss_result(v.message, viewer.state());
    Ok(())
}

fn streaming(host: &AppHandle, viewer: &AppHandle, round: usize, relay: bool, control: bool) {
    let (hid, vid) = (host.id(), viewer.id());
    let expected = if control { probe().to_vec() } else { vec![] };
    wait("verified media and contacts", host, viewer, |h, v| {
        for (s, peer) in [(h, &vid), (v, &hid)] {
            if s.phase != Phase::Streaming
                || s.peers.is_empty()
                || !s.peers[0].online
                || !matches!(s.route.as_str(), "P2P" | "TURN")
                || s.fps == 0
            {
                return false;
            }
            assert!(!relay || s.route == "TURN");
            assert!(s.desk_pin.is_empty() && s.control_granted == control);
            assert!(s.peer_id == *peer && s.devices.is_empty() && s.peers.len() == 1);
            assert!(s.server == s.default_server && s.directory == s.default_server);
            let p = &s.peers[0];
            assert!(p.id == *peer && p.access == Access::Ask && p.endpoint == s.directory);
        }
        PRESENTED.load(SeqCst) == round && RECEIVED.lock().unwrap().len() >= expected.len()
    });
    assert_eq!(STARTS.load(SeqCst), round);
    assert_eq!(CAPTURES.load(SeqCst), 1);
    assert_eq!(INPUTS.load(SeqCst), usize::from(control));
    // Consume exactly this round's probe. Late events fail the next check.
    assert_eq!(std::mem::take(&mut *RECEIVED.lock().unwrap()), expected);
    let (h, v) = (host.snapshot(), viewer.snapshot());
    println!("DESK media {} {}", h.route, v.route);
}

fn approval(host: &AppHandle, viewer: &AppHandle, control: bool) -> Result<(), String> {
    wait("explicit short-code approval", host, viewer, |h, v| {
        assert!(h.phase != Phase::Streaming && v.phase != Phase::Streaming);
        h.phase == Phase::Approval && !v.check_code.is_empty()
    });
    assert!(host.snapshot().desk_pin.is_empty() && viewer.snapshot().desk_pin.is_empty());
    confirm(host, viewer, control)
}

fn recover(host: &AppHandle, viewer: &AppHandle) -> Result<(), String> {
    let (h, v) = (host.snapshot(), viewer.snapshot());
    assert!(h.desk_connected && v.desk_connected);
    assert!(v.timing.connect_ms > 0 && v.timing.recovery_ms == 0);
    std::fs::write("cut-turn", b"").unwrap();
    wait("old control and capture released", host, viewer, |a, b| {
        assert!(a.desk_pin.is_empty() && b.desk_pin.is_empty());
        a.reconnecting && b.reconnecting && CAPTURES.load(SeqCst) == 0 && INPUTS.load(SeqCst) == 0
    });
    // No new user dial or PIN. The paired policy still requires approval,
    // and the new round must honor the narrower view-only grant.
    approval(host, viewer, false)?;
    streaming(host, viewer, 4, true, false);
    let resumed = viewer.snapshot();
    assert!(!resumed.reconnecting && !host.snapshot().reconnecting);
    assert_eq!(resumed.timing.connect_ms, v.timing.connect_ms);
    assert!(resumed.timing.recovery_ms > 0);
    Ok(())
}

pub(super) fn identities() -> Result<[[u8; 32]; 2], String> {
    let mut seeds = [[0u8; 32]; 2];
    for seed in &mut seeds {
        std::io::stdin()
            .read_exact(seed)
            .map_err(|_| "missing test identity")?;
    }
    assert!(seeds[0] != seeds[1]);
    Ok(seeds)
}

pub fn run(relay: bool, handover: bool) -> Result<(), String> {
    let origin = desk::origin().ok_or("missing build origin")?;
    assert!(!handover || relay && origin.starts_with("wss://127.0.0.1:"));
    assert!(std::env::var("IRISDESK_DESK_ORIGIN").as_deref() == Ok(origin));
    let seeds = identities()?;
    let root = tempfile::tempdir().unwrap();
    let host = device(&root.path().join("host"), seeds[0], desk::Mode::Share);
    let viewer = device(&root.path().join("viewer"), seeds[1], desk::Mode::Viewer);
    wait("two unconfigured devices", &host, &viewer, |h, v| {
        assert!(v.desk_pin.is_empty() && v.desk_remaining_secs == 0);
        published(h)
            && v.desk_connected
            && v.desk_number.len() == 9
            && v.presence == Presence::Online
            && !v.default_server.is_empty()
    });
    let (h, v) = (host.snapshot(), viewer.snapshot());
    assert!(h.desk_number != v.desk_number && h.default_server != v.default_server);
    for s in [&h, &v] {
        assert!(s.peers.is_empty() && !s.default_server.contains(origin));
        assert!(!s.default_server.contains("/d/"));
    }
    println!("DESK registered");
    let mut wrong = h.desk_pin.clone();
    wrong.replace_range(0..1, if wrong.starts_with('2') { "3" } else { "2" });
    reject_code(&host, &viewer, &wrong, relay)?;
    println!("DESK wrong-code");

    dial(&viewer, &h.desk_number, &h.desk_pin, relay)?;
    HOLD_PRESENTATION.store(true, SeqCst);
    approval(&host, &viewer, true)?;
    wait("no contacts before presentation", &host, &viewer, |h, v| {
        assert!(h.peers.is_empty() && v.peers.is_empty());
        HELD_FRAMES.load(SeqCst) >= 2
    });
    assert_eq!(PRESENTED.load(SeqCst), 0);
    HOLD_PRESENTATION.store(false, SeqCst);
    streaming(&host, &viewer, 1, relay, true);
    end(&host, &viewer, Role::Viewer);
    println!("DESK approved-control");

    assert!(viewer.snapshot().desk_pin.is_empty());
    desk::configure_desk(viewer.clone(), desk::Mode::Share);
    wait("fresh codes after stop", &host, &viewer, |a, b| {
        published(a) && published(b)
    });
    let first_viewer_pin = viewer.snapshot().desk_pin;
    assert!(host.snapshot().desk_pin != h.desk_pin);
    reject_code(&host, &viewer, &h.desk_pin, relay)?;
    println!("DESK replay-denied");

    // Reverse the short-code roles. No previous grant may carry over.
    wait("reverse published", &host, &viewer, |_, b| published(b));
    let reverse = viewer.snapshot();
    assert!(reverse.desk_number == v.desk_number && reverse.desk_pin != first_viewer_pin);
    dial(&host, &reverse.desk_number, &reverse.desk_pin, relay)?;
    approval(&viewer, &host, false)?;
    streaming(&viewer, &host, 2, relay, false);
    end(&viewer, &host, Role::Host);
    println!("DESK reverse-view");

    let (host, viewer) = if handover {
        let host = reopen(host, &root.path().join("host"), seeds[0]);
        let viewer = reopen(viewer, &root.path().join("viewer"), seeds[1]);
        wait("contacts restored", &host, &viewer, |a, b| {
            published(a)
                && published(b)
                && a.desk_number == h.desk_number
                && b.desk_number == v.desk_number
                && a.peers[0].online
                && b.peers[0].online
        });
        println!("DESK restored");
        (host, viewer)
    } else {
        (host, viewer)
    };
    calls::dial_peer(
        viewer.clone(),
        host.id(),
        Quality::Text,
        true,
        relay,
        false,
        None,
    )?;
    approval(&host, &viewer, handover)?;
    streaming(&host, &viewer, 3, relay, handover);
    println!("DESK paired-redial");
    if handover {
        recover(&host, &viewer)?;
    }
    end(&host, &viewer, Role::Viewer);
    assert!(RECEIVED.lock().unwrap().is_empty());
    if handover {
        // A stalled /desk-v1 can time out after media has already resumed.
        // Wait for both registrations to publish fresh codes on the new route.
        wait("IDs republished", &host, &viewer, |a, b| {
            a.desk_connected
                && b.desk_connected
                && published(a)
                && published(b)
                && a.desk_number == h.desk_number
                && b.desk_number == v.desk_number
        });
        println!("DESK paired-recovered");
        // Forgetting a contact must withdraw both direct access and visibility.
        calls::set_access(host.clone(), viewer.id(), Access::Control)?;
        assert_eq!(
            host.state::<Devices>().access(&viewer.id())?,
            Access::Control
        );
        forget_peer(viewer.id(), host.state(), host.state(), host.state())?;
        wait("pairing revoked", &host, &viewer, |a, b| {
            a.peers.is_empty() && b.peers.len() == 1 && !b.peers[0].online
        });
        assert!(host.state::<Devices>().access(&viewer.id()).is_err());
        assert!(calls::dial_peer(
            viewer.clone(),
            host.id(),
            Quality::Text,
            true,
            true,
            false,
            None
        )
        .is_err());
        assert_eq!(STARTS.load(SeqCst), 4);
        println!("DESK revoked");
    }

    for (app, name) in [(&host, "host"), (&viewer, "viewer")] {
        close_device(app);
        let db = std::fs::read(root.path().join(name).join("devices.sqlite")).unwrap();
        for secret in [
            origin,
            "/d/",
            "WAN1-",
            "IRIS1-",
            &h.desk_pin,
            &first_viewer_pin,
            &reverse.desk_pin,
        ] {
            assert!(!db.windows(secret.len()).any(|w| w == secret.as_bytes()));
        }
    }
    println!("DESK complete");
    Ok(())
}

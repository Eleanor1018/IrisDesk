//! Two empty, private profiles. No pre-pinning, access grants or synthetic invites.
use super::*;
use mock::{HELD_FRAMES, HOLD_PRESENTATION};
use model::{Presence, Role};
use std::path::Path;

fn device(dir: &Path, address: &str) -> Result<AppHandle, String> {
    let app = AppHandle::open(&dir.join("devices.sqlite"));
    let mut profile = service::Profile::open(dir);
    profile.save(address)?;
    let alias = profile.name().to_owned();
    assert!(!alias.is_empty() && alias != address);
    *app.state::<Controller>().profile.lock().unwrap() = profile;
    app.state::<calls::Hub>().install(&app, &alias)?;
    Ok(app)
}

fn manual(role: Role, server: String, invite: String) -> Options {
    Options {
        role,
        server,
        invite,
        identity: true,
        expected_peer: String::new(),
        quality: Quality::Text,
        hardware: true,
        relay: true,
        pixel_perfect: false,
        clipboard: false,
    }
}

fn confirm(host: &AppHandle, viewer: &AppHandle, control: bool) -> Result<(), String> {
    let (h, v) = (host.snapshot(), viewer.snapshot());
    assert!(h.phase == Phase::Approval && h.peer_id == viewer.id());
    assert!(!h.approval_id.is_empty() && h.check_code.len() == 6 && h.check_code == v.check_code);
    assert!(h.invite.is_empty() && v.invite.is_empty());
    assert_eq!(CAPTURES.load(SeqCst), 0);
    assert_eq!(INPUTS.load(SeqCst), 0);
    approve(h.approval_id, control, false, host.state())
}

fn end(host: &AppHandle, viewer: &AppHandle, stopped_by: Role) {
    let (local, remote) = match stopped_by {
        Role::Host => (host, viewer),
        Role::Viewer => (viewer, host),
    };
    local.state::<Controller>().shutdown(false);
    wait("clean stop", host, viewer, |_, _| {
        host.finished() && viewer.finished()
    });
    assert_eq!(INPUTS.load(SeqCst), 0);
    assert_eq!(CAPTURES.load(SeqCst), 0);
    assert!(!mock::native::SHARING.load(SeqCst));
    assert!(local.snapshot().message.is_empty());
    assert_eq!(remote.snapshot().message, "对方已结束会话");
}

pub fn run(server: &str, path: &str) -> Result<(), String> {
    assert!(path.starts_with("/fixture-"));
    let url = format!("{server}{path}");
    let root = tempfile::tempdir().unwrap();
    let host = device(&root.path().join("host"), &url)?;
    let viewer = device(&root.path().join("viewer"), &url)?;
    let (hid, vid) = (host.id(), viewer.id());
    let alias = host.snapshot().default_server;
    assert!(!alias.contains(path) && !alias.contains(server));
    let empty = |h: &Status, v: &Status| {
        for s in [h, v] {
            assert!(s.peers.is_empty() && s.devices.is_empty());
            assert!(s.default_server == alias && s.directory == alias);
        }
    };
    wait("empty directories online", &host, &viewer, |h, v| {
        empty(h, v);
        h.presence == Presence::Online && v.presence == Presence::Online
    });
    start(
        manual(Role::Host, alias.clone(), String::new()),
        host.clone(),
    )?;
    wait_state("one-time WSS invitation", &host, &viewer, |h, v| {
        empty(h, v);
        h.phase == Phase::Waiting && h.invite.starts_with("WAN1-")
    });
    assert!(host.snapshot().invite_remaining_secs > 0);
    let invite = host.snapshot().invite;
    start(manual(Role::Viewer, String::new(), invite), viewer.clone())?;
    wait_state("manual approval required", &host, &viewer, |h, v| {
        empty(h, v);
        assert!(v.invite.is_empty() && v.server == alias && h.server == alias);
        h.phase == Phase::Approval
    });
    HOLD_PRESENTATION.store(true, SeqCst);
    confirm(&host, &viewer, true)?;
    wait("no contacts before presentation", &host, &viewer, |h, v| {
        empty(h, v);
        assert!(h.phase != Phase::Streaming && v.phase != Phase::Streaming);
        // Let the first decoded frame finish a full session tick before checking.
        HELD_FRAMES.load(SeqCst) >= 2 && h.peer_id == vid && v.peer_id == hid
    });
    empty(&host.snapshot(), &viewer.snapshot());
    assert_eq!(PRESENTED.load(SeqCst), 0);
    assert!(mock::native::SHARING.load(SeqCst));
    HOLD_PRESENTATION.store(false, SeqCst);
    let connected = |h: &Status, v: &Status| {
        for (s, remote) in [(h, &vid), (v, &hid)] {
            if s.phase != Phase::Streaming || s.peers.is_empty() || !s.peers[0].online {
                return false;
            }
            assert!(s.server == alias && s.directory == alias && s.default_server == alias);
            assert!(s.devices.is_empty() && s.peers.len() == 1);
            let p = &s.peers[0];
            assert!(p.id == *remote && p.endpoint == alias && p.access == Access::Ask);
        }
        true
    };
    wait(
        "mutual contacts after first frame",
        &host,
        &viewer,
        |h, v| {
            connected(h, v)
                && h.control_granted
                && v.control_granted
                && RECEIVED.lock().unwrap().len() == probe().len()
        },
    );
    end(&host, &viewer, Role::Viewer);
    calls::dial_peer(
        viewer.clone(),
        hid.clone(),
        Quality::Text,
        true,
        true,
        false,
        Some(true),
    )?;
    wait(
        "directory redial requires approval",
        &host,
        &viewer,
        |h, _| {
            assert_eq!(STARTS.load(SeqCst), 1);
            h.phase == Phase::Approval && h.clipboard_requested
        },
    );
    confirm(&host, &viewer, false)?;
    wait("confirmed view-only redial", &host, &viewer, |h, v| {
        connected(h, v)
            && !h.control_granted
            && !v.control_granted
            && !v.clipboard_warning.is_empty()
    });
    end(&host, &viewer, Role::Host);
    assert_eq!(PRESENTED.load(SeqCst), 2);

    calls::dial_peer(
        viewer.clone(),
        hid.clone(),
        Quality::Text,
        true,
        true,
        false,
        Some(true),
    )?;
    wait(
        "paired clipboard requires fresh approval",
        &host,
        &viewer,
        |h, _| h.phase == Phase::Approval && h.clipboard_requested,
    );
    let h = host.snapshot();
    assert!(h.approval_remaining_secs > 0 && h.approval_remaining_secs <= 120);
    assert_eq!(h.check_code, viewer.snapshot().check_code);
    mock::clipboard::PAIRED.store(true, SeqCst);
    approve(h.approval_id, false, true, host.state())?;
    wait(
        "paired 16 KiB clipboard in both directions",
        &host,
        &viewer,
        |h, v| {
            connected(h, v)
                && !h.control_granted
                && !v.control_granted
                && h.clipboard_granted
                && v.clipboard_granted
                && mock::clipboard::WRITES.load(SeqCst) == 2
        },
    );
    std::fs::write("cut-turn", b"").unwrap();
    wait(
        "reconnect discards clipboard approval",
        &host,
        &viewer,
        |h, v| {
            if h.phase != Phase::Approval {
                return false;
            }
            assert!(!h.clipboard_requested && !h.clipboard_granted && !v.clipboard_granted);
            true
        },
    );
    mock::clipboard::PAIRED.store(false, SeqCst);
    assert!(approve(host.snapshot().approval_id, false, true, host.state()).is_err());
    confirm(&host, &viewer, false)?;
    wait(
        "screen resumed without clipboard",
        &host,
        &viewer,
        |h, v| connected(h, v) && !v.clipboard_warning.is_empty(),
    );
    assert_eq!(mock::clipboard::WRITES.load(SeqCst), 2);
    end(&host, &viewer, Role::Host);

    calls::set_access(host.clone(), vid.clone(), Access::View)?;
    mock::SLOW_START.store(true, SeqCst);
    calls::dial_peer(
        viewer.clone(),
        hid.clone(),
        Quality::Text,
        true,
        true,
        false,
        Some(true),
    )?;
    wait(
        "slow unattended capture survives wake guard",
        &host,
        &viewer,
        |h, v| {
            h.phase == Phase::Streaming
                && v.phase == Phase::Streaming
                && !h.control_granted
                && !v.control_granted
                && !v.clipboard_warning.is_empty()
                && h.fps > 0
                && v.fps > 0
        },
    );
    end(&host, &viewer, Role::Viewer);
    calls::set_access(host.clone(), vid.clone(), Access::Ask)?;

    mock::clipboard::BUSY.store(true, SeqCst);
    start(
        manual(Role::Host, alias.clone(), String::new()),
        host.clone(),
    )?;
    wait_state("new invitation", &host, &viewer, |h, _| {
        !h.invite.is_empty()
    });
    let mut request = manual(Role::Viewer, String::new(), host.snapshot().invite);
    request.clipboard = true;
    start(request, viewer.clone())?;
    wait_state("clipboard approval", &host, &viewer, |h, _| {
        h.phase == Phase::Approval && h.clipboard_requested
    });
    let h = host.snapshot();
    assert_eq!(h.check_code, viewer.snapshot().check_code);
    approve(h.approval_id, false, true, host.state())?;
    wait("busy clipboard preserves stream", &host, &viewer, |h, v| {
        h.phase == Phase::Streaming
            && v.phase == Phase::Streaming
            && h.clipboard_granted
            && v.clipboard_granted
            && !h.clipboard_warning.is_empty()
            && !v.clipboard_warning.is_empty()
            && h.fps > 0
            && v.fps > 0
    });
    end(&host, &viewer, Role::Host);
    mock::clipboard::BUSY.store(false, SeqCst);
    for paired in [false, true] {
        if paired {
            calls::dial_peer(
                viewer.clone(),
                hid.clone(),
                Quality::Smooth,
                true,
                true,
                false,
                None,
            )?;
        } else {
            start(
                manual(Role::Host, alias.clone(), String::new()),
                host.clone(),
            )?;
            wait_state("manual refusal invitation", &host, &viewer, |h, _| {
                !h.invite.is_empty()
            });
            start(
                manual(Role::Viewer, String::new(), host.snapshot().invite),
                viewer.clone(),
            )?;
        }
        wait_state("pending approval before refusal", &host, &viewer, |h, _| {
            h.phase == Phase::Approval
        });
        assert!(!host.snapshot().clipboard_requested);
        let before = STARTS.load(SeqCst);
        host.state::<Controller>().shutdown(false);
        wait(
            "refusal surfaced without capture",
            &host,
            &viewer,
            |_, v| host.finished() && viewer.finished() && v.phase == Phase::Idle,
        );
        assert_eq!(viewer.snapshot().message, "对方拒绝了连接请求");
        assert_eq!(STARTS.load(SeqCst), before);
        dismiss_result("a different result".into(), viewer.state());
        assert!(!viewer.snapshot().message.is_empty());
        dismiss_result(viewer.snapshot().message, viewer.state());
        assert!(viewer.snapshot().message.is_empty());
    }
    assert_eq!(*RECEIVED.lock().unwrap(), probe());
    for (device, name) in [(&host, "host"), (&viewer, "viewer")] {
        device.state::<calls::Hub>().clear();
        let db = std::fs::read(root.path().join(name).join("devices.sqlite")).unwrap();
        for secret in [path.as_bytes(), b"WAN1-"] {
            assert!(!db.windows(secret.len()).any(|w| w == secret));
        }
    }
    Ok(())
}

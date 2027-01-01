//! Two empty, private profiles. No pre-pinning, access grants or synthetic invites.
use super::*;
use mock::{HELD_FRAMES, HOLD_PRESENTATION};
use model::{Presence, Role};
use protocol::Action;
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

pub(super) fn manual(role: Role, server: String, invite: String) -> Options {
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

pub(super) fn confirm(host: &AppHandle, viewer: &AppHandle, control: bool) -> Result<(), String> {
    let (h, v) = (host.snapshot(), viewer.snapshot());
    assert!(h.phase == Phase::Approval && h.peer_id == viewer.id());
    assert!(!h.approval_id.is_empty() && h.check_code.len() == 6 && h.check_code == v.check_code);
    assert!(h.invite.is_empty() && v.invite.is_empty());
    assert_eq!(CAPTURES.load(SeqCst), 0);
    assert_eq!(INPUTS.load(SeqCst), 0);
    approve(h.approval_id, control, false, host.state())
}

pub(super) fn end(host: &AppHandle, viewer: &AppHandle, stopped_by: Role) {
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

fn hotplug(host: &AppHandle, viewer: &AppHandle) -> Result<(), String> {
    use mock::native::{
        HOLD_SECOND_CAPTURE, MODE_CHANGED, REBOUND, REOPEN_ATTEMPTS, RESIZED, THIRD_ATTACHED,
    };
    let bus = &host.state::<Controller>().tools;
    let before = bus.snapshot().unwrap().token;
    THIRD_ATTACHED.store(true, SeqCst);
    wait(
        "new output invalidates screen grant",
        host,
        viewer,
        |_, _| bus.endpoint(&before).is_err(),
    );
    let expanded = bus.snapshot().unwrap().token;
    THIRD_ATTACHED.store(false, SeqCst);
    wait("removed spare output", host, viewer, |_, _| {
        bus.endpoint(&expanded).is_err()
    });
    assert_eq!(CAPTURES.load(SeqCst), 1);
    assert!(!REBOUND.load(SeqCst));

    // Keep both the replacement capture and presentation pending. Mouse and
    // key events for the previous geometry must not reach the new output.
    let unchanged = bus.snapshot().unwrap().token;
    HOLD_SECOND_CAPTURE.store(true, SeqCst);
    HOLD_PRESENTATION.store(true, SeqCst);
    MODE_CHANGED.store(true, SeqCst);
    wait("released old geometry", host, viewer, |_, _| {
        bus.endpoint(&unchanged).is_err() && REOPEN_ATTEMPTS.load(SeqCst) > 0
    });
    viewer.input(Action::Text("stale".into()));
    wait("retried transient modes", host, viewer, |_, _| {
        REOPEN_ATTEMPTS.load(SeqCst) == 4
    });
    assert!(!REBOUND.load(SeqCst));
    HOLD_SECOND_CAPTURE.store(false, SeqCst);
    wait("remapped second output", host, viewer, |_, _| {
        REBOUND.load(SeqCst)
    });
    let current = bus.endpoint(&bus.snapshot().unwrap().token)?;
    assert!(bus.pause(&current).is_err());
    HOLD_PRESENTATION.store(false, SeqCst);
    wait("resized display presented", host, viewer, |_, _| {
        RESIZED.load(SeqCst) && bus.pause(&current).is_ok()
    });
    assert_eq!(STARTS.load(SeqCst), 1);
    assert_eq!(CAPTURES.load(SeqCst), 1);
    assert_eq!(*RECEIVED.lock().unwrap(), probe());
    Ok(())
}

fn tools_roundtrip(
    host: &AppHandle,
    viewer: &AppHandle,
    root: &Path,
) -> Result<Vec<Action>, String> {
    use tools::Command;
    let h = &host.state::<Controller>().tools;
    let v = &viewer.state::<Controller>().tools;
    let host_tools = h.endpoint(&h.snapshot().unwrap().token)?;
    let viewer_tools = v.endpoint(&v.snapshot().unwrap().token)?;
    host_tools.send(Command::Audio(true))?;
    host_tools.send(Command::AllowSwitch(true))?;
    wait("authenticated audio packets", host, viewer, |_, _| {
        mock::native::audio::PLAYED.load(SeqCst) >= 3
    });
    // A host dialog must not overlap either half of a switch. Hold the
    // replacement capture, then the viewer ACK, without any timing guesses.
    mock::native::HOLD_SECOND_CAPTURE.store(true, SeqCst);
    HOLD_PRESENTATION.store(true, SeqCst);
    viewer_tools.send(Command::Display(1))?;
    wait("replacement capture pending", host, viewer, |_, _| {
        CAPTURES.load(SeqCst) == 2
    });
    let blocked = || {
        assert_eq!(
            h.pause(&host_tools).err().as_deref(),
            Some("正在切换屏幕，请稍后重试")
        );
        assert!(!h.paused());
    };
    blocked();
    mock::native::HOLD_SECOND_CAPTURE.store(false, SeqCst);
    wait(
        "waiting for new display confirmation",
        host,
        viewer,
        |_, _| CAPTURES.load(SeqCst) == 1,
    );
    blocked();
    HOLD_PRESENTATION.store(false, SeqCst);
    wait("viewer-selected second display", host, viewer, |_, _| {
        mock::native::SECOND.load(SeqCst)
    });
    wait(
        "host dialogs available after display confirmation",
        host,
        viewer,
        |_, _| h.pause(&host_tools).is_ok(),
    );
    host_tools.send(Command::Audio(false))?;
    hotplug(host, viewer)?;
    let mut expected = probe().to_vec();
    assert_eq!(*RECEIVED.lock().unwrap(), expected);
    for (i, (source, dest)) in [(v, h), (h, v)].into_iter().enumerate() {
        let path = root.join(format!("文件-{i}.bin"));
        let out = root.join(format!("saved-{i}.bin"));
        // Keep several 75 ms status updates in flight even at the sender's
        // fastest cadence. The partial final chunk still exercises EOF.
        let content = (0..(768 * 1024 + 107))
            .map(|j| (j % 251) as u8)
            .collect::<Vec<_>>();
        std::fs::write(&path, &content).unwrap();
        source
            .endpoint(&source.snapshot().unwrap().token)?
            .send(Command::Send(path))?;
        wait("file offered", host, viewer, |_, _| {
            dest.snapshot()
                .unwrap()
                .file
                .is_some_and(|f| f.incoming && f.phase == "offered")
        });
        assert!(!out.exists());
        let state = dest.snapshot().unwrap();
        let id = state.file.unwrap().id;
        dest.endpoint(&state.token)?
            .send(Command::Accept(id, out.clone()))?;
        wait("file data in progress", host, viewer, |_, _| {
            assert!(!out.exists(), "file completed before input probe");
            dest.snapshot().unwrap().file.is_some_and(|f| {
                f.id == id && f.phase == "transferring" && f.progress > 0 && f.progress < f.size
            })
        });

        // Use the live feedback queue, including when the viewer itself is
        // uploading. The destination becomes visible only after verification.
        let key = 5 + i as u16;
        for action in [
            Action::Key(key, true),
            Action::Key(key, false),
            Action::Release,
        ] {
            viewer.input(action.clone());
            expected.push(action);
        }
        wait("ordered keys before file save", host, viewer, |_, _| {
            let received = RECEIVED.lock().unwrap();
            assert!(
                expected.starts_with(&received),
                "unexpected input: {received:?}"
            );
            assert!(!out.exists(), "file saved before complete input sequence");
            received.len() == expected.len()
        });
        // Do not count a response that only beat the final disk sync. At
        // least one further partial progress update must follow Release.
        let after_release = dest.snapshot().unwrap().file.unwrap().progress;
        wait("more file data after release", host, viewer, |_, _| {
            let file = dest.snapshot().unwrap().file.unwrap();
            assert_eq!(file.id, id);
            assert!(file.progress < file.size && !out.exists());
            file.progress > after_release
        });
        wait("file saved", host, viewer, |_, _| {
            [dest, source].iter().all(|ep| {
                ep.snapshot()
                    .unwrap()
                    .file
                    .is_some_and(|f| f.phase == "complete")
            })
        });
        assert_eq!(std::fs::read(out).unwrap(), content);
    }
    println!("desktop tools: audio packets, screen switch, bidirectional file saves passed");
    use protocol::{Permission, Shortcut};
    let binding = shortcuts::bindings(Some(shortcuts::local_profile(true)))
        .iter()
        .find(|b| b.id == Shortcut::SwitchApp)
        .unwrap();
    let current = v.endpoint(&v.snapshot().unwrap().token)?;
    current.shortcut(binding.id)?;
    expected.extend(binding.codes.iter().map(|k| Action::Key(*k, true)));
    expected.extend(binding.codes.iter().rev().map(|k| Action::Key(*k, false)));
    wait(
        "approved shortcut on the replacement display",
        host,
        viewer,
        |_, _| *RECEIVED.lock().unwrap() == expected,
    );
    h.revoke(&h.snapshot().unwrap().token, Permission::Control)?;
    wait(
        "live keyboard revocation without ending video",
        host,
        viewer,
        |local, remote| {
            local.phase == Phase::Streaming
                && remote.phase == Phase::Streaming
                && !local.control_granted
                && !remote.control_granted
                && INPUTS.load(SeqCst) == 0
        },
    );
    // A command queued by a stale menu must never reach the old injector.
    let _ = current.shortcut(binding.id);
    assert!(v
        .endpoint(&v.snapshot().unwrap().token)?
        .shortcut(binding.id)
        .is_err());
    println!("desktop tools: shortcut and live input revocation passed");
    Ok(expected)
}

fn revoke_during_slow_read(host: &AppHandle, viewer: &AppHandle) -> Result<(), String> {
    let read = mock::clipboard::delay_next_read();
    read.recv_timeout(Duration::from_secs(10))
        .expect("clipboard poll did not start");
    let bus = &host.state::<Controller>().tools;
    bus.revoke(
        &bus.snapshot().unwrap().token,
        protocol::Permission::Clipboard,
    )?;
    let progress = |label: &str| {
        let before = viewer.snapshot().video_timing.codec.decode.samples;
        wait(label, host, viewer, |h, v| {
            h.phase == Phase::Streaming
                && v.phase == Phase::Streaming
                && !h.clipboard_granted
                && !v.clipboard_granted
                && v.video_timing.codec.decode.samples > before
        });
    };
    progress("clipboard revoked and video advancing during blocked read");
    read.recv_timeout(Duration::from_secs(10))
        .expect("clipboard poll did not complete");
    progress("video advancing after slow clipboard read");
    Ok(())
}

fn relay_roundtrip(host: &AppHandle, viewer: &AppHandle) -> Result<(), String> {
    let target = "11".repeat(32);
    for device in [host, viewer] {
        device.state::<Devices>().pin(&target, "Fixture", "")?;
    }
    let setup = |app: &AppHandle, config| {
        wake::save_wake(
            target.clone(),
            config,
            app.state::<Devices>(),
            app.state::<Controller>(),
        )
    };
    setup(
        viewer,
        wake::Config {
            helper: host.id(),
            ..Default::default()
        },
    )?;
    assert!(wake::wake(viewer, target.clone()).is_err());
    assert!(mock::WAKE.lock().unwrap().is_empty());
    setup(
        host,
        wake::Config {
            mac: "02:00:11:22:33:44".into(),
            allow_from: viewer.id(),
            ..Default::default()
        },
    )?;
    wake::wake(viewer, target.clone())?;
    assert_eq!(*mock::WAKE.lock().unwrap(), vec![[2, 0, 17, 34, 51, 68]]);
    for device in [host, viewer] {
        device.state::<Devices>().forget_peer(&target)?;
    }
    println!("desktop tools: unauthorized relay rejected, paired helper acknowledged simulated broadcast");
    Ok(())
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
    let authorized_inputs = tools_roundtrip(&host, &viewer, root.path())?;
    end(&host, &viewer, Role::Viewer);
    mock::native::MODE_CHANGED.store(false, SeqCst);
    relay_roundtrip(&host, &viewer)?;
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
    revoke_during_slow_read(&host, &viewer)?;
    end(&host, &viewer, Role::Host);
    assert!(!mock::clipboard::LATE_WRITE.load(SeqCst));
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
    // Every session after the initial control grant was view-only or declined.
    assert_eq!(*RECEIVED.lock().unwrap(), authorized_inputs);
    for (device, name) in [(&host, "host"), (&viewer, "viewer")] {
        device.state::<calls::Hub>().clear();
        let db = std::fs::read(root.path().join(name).join("devices.sqlite")).unwrap();
        for secret in [path.as_bytes(), b"WAN1-"] {
            assert!(!db.windows(secret.len()).any(|w| w == secret));
        }
    }
    Ok(())
}

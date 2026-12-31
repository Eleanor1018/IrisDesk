use super::*;
#[test]
fn early_recovery_requires_both_media_silence_and_directory_loss() {
    assert!(!Step::Active.expired(HEARTBEAT * 2, || true));
    assert!(!Step::Active.expired(HEARTBEAT * 3, || false));
    assert!(Step::Active.expired(HEARTBEAT * 3, || true));
    assert!(!Step::Approving.expired(HEARTBEAT * 4, || true));
    assert!(Step::Active.expired(GRACE + Duration::from_millis(1), || false));
}

#[test]
fn retry_requires_unopened_ice_or_streaming_and_never_carries_approval() {
    assert!(Step::Connecting.can_start_retry(true));
    assert!(!Step::Connecting.can_start_retry(false));
    for step in [
        Step::Requested,
        Step::Approving,
        Step::Starting,
        Step::Granted,
    ] {
        assert!(!step.can_start_retry(true));
        assert!(!step.can_start_retry(false));
    }
    assert!(Step::Active.can_start_retry(false));
    for step in [Step::Connecting, Step::Requested, Step::Granted] {
        assert!(!step.can_resume(false, false));
        assert!(step.can_resume(true, false));
    }
    for recovering in [false, true] {
        assert!(Step::Active.can_resume(recovering, false));
        assert!(!Step::Approving.can_resume(recovering, true));
        assert!(!Step::Starting.can_resume(recovering, false));
    }
    assert!(Step::Starting.can_resume(true, true));
    assert!(!Step::Starting.can_resume(false, true));
}

#[test]
fn viewer_rejects_escalation_identity_change_and_replayed_grant() {
    let mut step = Step::Connecting;
    let grant = || Message::grant(true, false, 42);
    assert!(step.grant(grant(), "", "", false, false).is_err());
    let (code, request) = step.request(false, false, false).unwrap();
    assert!(code < 1_000_000);
    assert!(matches!(
        request,
        Message::Request {
            report_end: true,
            desktop_tools: false,
            ..
        }
    ));
    assert!(step.request(false, true, false).is_err());
    assert!(step
        .grant(grant(), "saved", "different", false, false)
        .is_err());
    assert!(step
        .grant(Message::grant(true, true, 42), "", "", false, false)
        .is_err());
    let mut elevated = grant();
    if let Message::Grant { desktop_tools, .. } = &mut elevated {
        *desktop_tools = true;
    }
    assert!(step.grant(elevated, "", "", false, false).is_err());
    assert_eq!(
        step.grant(grant(), "saved", "saved", false, false)
            .unwrap()
            .screen,
        42
    );
    assert_eq!(step, Step::Granted);
    assert!(step.grant(grant(), "saved", "saved", false, false).is_err());
}

#[test]
fn shortcut_profiles_require_desktop_tools_and_a_control_grant() {
    let grant = |tools, control, profile| {
        let mut msg = Message::grant(control, true, 99);
        if let Message::Grant {
            desktop_tools,
            live_tools,
            ..
        } = &mut msg
        {
            *desktop_tools = tools;
            *live_tools = profile;
        }
        msg
    };
    for offered in [true, false] {
        let mut step = Step::Connecting;
        let (_, request) = step.request(true, true, offered).unwrap();
        assert!(matches!(request, Message::Request { live_tools, .. } if live_tools == offered));
        for (tools, control) in [(false, true), (true, false)] {
            let invalid = grant(tools, control, Some(DesktopProfile::Mac));
            assert!(step.grant(invalid, "", "", true, offered).is_err());
        }
        let profile = offered.then_some(DesktopProfile::RevokeOnly);
        let valid = grant(offered, false, profile);
        assert_eq!(
            step.grant(valid, "", "", true, offered).unwrap().live_tools,
            profile
        );
    }
}

#[test]
fn a_new_transport_must_negotiate_its_own_shortcut_profile() {
    use iris_protocol::Wire;
    let roundtrip = |profile| {
        let mut viewer = Wire::new(false, [4; 32]);
        let mut host = Wire::new(true, [4; 32]);
        let mut step = Step::Connecting;
        let (_, request) = step.request(true, false, true).unwrap();
        viewer.enqueue(request).unwrap();
        viewer
            .flush(|bytes, lane| {
                assert!(matches!(
                    host.read(bytes, lane)?,
                    Some(Message::Request {
                        live_tools: true,
                        desktop_tools: true,
                        ..
                    })
                ));
                Ok(true)
            })
            .unwrap();
        let mut grant = Message::grant(true, false, 7);
        if let Message::Grant {
            desktop_tools,
            live_tools,
            ..
        } = &mut grant
        {
            *desktop_tools = true;
            *live_tools = profile;
        }
        host.enqueue(grant).unwrap();
        host.flush(|bytes, lane| {
            let msg = viewer.read(bytes, lane)?.unwrap();
            let granted = step.grant(msg, "", "", false, true)?;
            assert_eq!(granted.live_tools, profile);
            Ok(true)
        })
        .unwrap();
        assert_eq!(step, Step::Granted);
    };
    roundtrip(Some(DesktopProfile::Windows));
    roundtrip(None);
}

#[test]
fn heartbeats_wait_for_handshake_and_do_not_extend_receive_deadline() {
    let now = Instant::now();
    let mut clock = Health::new(now);
    assert!(!clock.heartbeat_due(Step::Connecting, now));
    assert!(clock.heartbeat_due(Step::Requested, now));
    assert!(!clock.heartbeat_due(Step::Active, now));
    assert!(clock.heartbeat_due(Step::Active, now + GRACE));
    assert!(!clock.alive(Step::Active, now + GRACE + HEARTBEAT, None));
    clock.received(now + GRACE);
    assert!(clock.alive(Step::Active, now + GRACE + HEARTBEAT, None));
}

use super::*;

#[test]
fn revocation_is_per_call_even_if_the_mailbox_is_full_or_transport_changes() {
    let bus = Bus::default();
    let revoked = Arc::<Revocations>::default();
    let mut host = Tools::open(bus.clone(), None, host_access(false), revoked.clone());
    let token = bus.snapshot().unwrap().token;
    let endpoint = bus.endpoint(&token).unwrap();
    assert!(endpoint.shortcut(Shortcut::SwitchApp).is_err());
    for _ in 0..8 {
        endpoint.send(Command::Cancel(9)).unwrap();
    }
    assert!(endpoint.send(Command::Cancel(9)).is_err());
    bus.revoke(&token, Permission::Control).unwrap();
    assert!(revoked.contains(Permission::Control));
    assert!(!revoked.contains(Permission::Clipboard));
    host.revoked(Permission::Control);
    let state = bus.snapshot().unwrap();
    assert!(state.host && !state.can_revoke_control && state.can_revoke_clipboard);
    assert!(bus.revoke(&token, Permission::Control).is_err());
    drop(host);
    let retry = Tools::open(
        bus.clone(),
        None,
        ToolAccess::Host {
            control: false,
            clipboard: false,
            permissions_only: false,
        },
        revoked.clone(),
    );
    assert!(revoked.contains(Permission::Control));
    assert!(bus.revoke(&token, Permission::Clipboard).is_err());
    assert!(!revoked.contains(Permission::Clipboard));
    assert!(bus.revoke(&retry.state.token, Permission::Control).is_err());
    drop(retry);
    let fresh = Arc::<Revocations>::default();
    let next = Tools::open(bus.clone(), None, host_access(false), fresh.clone());
    assert!(!fresh.contains(Permission::Control));
    bus.revoke(&next.state.token, Permission::Clipboard)
        .unwrap();
    assert!(fresh.contains(Permission::Clipboard));
    assert!(!fresh.contains(Permission::Control));
}

#[test]
fn local_revocation_does_not_enable_unnegotiated_tools() {
    let bus = Bus::default();
    let mut host = Tools::open(bus.clone(), None, host_access(true), Arc::default());
    let state = bus.snapshot().unwrap();
    assert!(state.permissions_only && state.shortcuts.is_empty());
    let ep = bus.endpoint(&state.token).unwrap();
    assert!(ep.send(Command::Audio(true)).is_err());
    assert!(host.command(Command::Cancel(9), 3).is_err());
    assert!(host.receive(Message::Switch(3, 0), 3).is_err());
    bus.revoke(&state.token, Permission::Clipboard).unwrap();
    host.revoked(Permission::Clipboard);
    assert!(!bus.snapshot().unwrap().can_revoke_clipboard);
    assert!(bus.snapshot().unwrap().can_revoke_control);
}

#[test]
fn ipc_snapshot_exposes_descriptions_but_not_scan_codes_or_screen_ids() {
    use tauri::ipc::{InvokeResponseBody, IpcResponse};
    let bus = Bus::default();
    let _viewer = Tools::open(
        bus.clone(),
        None,
        ToolAccess::Viewer {
            profile: Some(DesktopProfile::Windows),
            screen: 123456,
        },
        Arc::default(),
    );
    let Ok(InvokeResponseBody::Json(json)) = bus.snapshot().unwrap().body() else {
        panic!("expected a JSON tool snapshot")
    };
    for entry in [
        r#""canRevokeControl":false"#,
        r#""canRevokeClipboard":false"#,
        r#""permissionsOnly":false"#,
        r#""id":"taskManager""#,
        r#""keys":"Ctrl + Shift + Esc""#,
    ] {
        assert!(json.contains(entry));
    }
    assert!(!json.contains("shortcutScreen") && !json.contains("codes"));
}

#[test]
fn shortcuts_are_target_scoped_and_checked_again_after_dequeue() {
    let bus = Bus::default();
    let mut viewer = Tools::open(
        bus.clone(),
        None,
        ToolAccess::Viewer {
            profile: Some(DesktopProfile::Mac),
            screen: 44,
        },
        Arc::default(),
    );
    let token = viewer.state.token.clone();
    let endpoint = bus.endpoint(&token).unwrap();
    assert!(bus.revoke(&token, Permission::Control).is_err());
    assert!(endpoint.shortcut(Shortcut::TaskManager).is_err());
    let switch = || Command::Shortcut(44, Shortcut::SwitchApp);
    assert_eq!(
        viewer.command(switch(), 44).unwrap(),
        Some(Message::Shortcut(44, Shortcut::SwitchApp))
    );
    bus.dialog.store(true, Ordering::Release);
    assert!(viewer.command(switch(), 44).is_err());
    bus.dialog.store(false, Ordering::Release);
    viewer.revoked(Permission::Clipboard);
    assert!(!bus.snapshot().unwrap().shortcuts.is_empty());
    endpoint.send(switch()).unwrap();
    viewer.revoked(Permission::Control);
    assert!(bus.snapshot().unwrap().shortcuts.is_empty());
    viewer.shortcut_screen(Some(45));
    assert!(bus.snapshot().unwrap().shortcuts.is_empty());
    let queued = viewer.messages().try_recv().unwrap();
    assert!(viewer.command(queued, 44).is_err());
    drop(viewer);
    let mut legacy = viewer_tools(bus.clone());
    assert!(legacy.command(switch(), 44).is_err());
    assert!(endpoint.send(switch()).is_err());
}

#[test]
fn shortcuts_wait_for_presentation_and_cannot_cross_screen_generations() {
    let bus = Bus::default();
    let mut viewer = Tools::open(
        bus.clone(),
        None,
        ToolAccess::Viewer {
            profile: Some(DesktopProfile::Linux),
            screen: 7,
        },
        Arc::default(),
    );
    let token = viewer.state.token.clone();
    bus.endpoint(&token)
        .unwrap()
        .shortcut(Shortcut::SwitchApp)
        .unwrap();
    viewer.shortcut_screen(None);
    assert!(bus.snapshot().unwrap().shortcuts.is_empty());
    assert!(bus
        .endpoint(&token)
        .unwrap()
        .shortcut(Shortcut::SwitchApp)
        .is_err());
    viewer.shortcut_screen(Some(8));
    let old = viewer.messages().try_recv().unwrap();
    assert!(viewer.command(old, 8).is_err());
    bus.endpoint(&token)
        .unwrap()
        .shortcut(Shortcut::SwitchApp)
        .unwrap();
    let fresh = viewer.messages().try_recv().unwrap();
    assert_eq!(
        viewer.command(fresh, 8).unwrap(),
        Some(Message::Shortcut(8, Shortcut::SwitchApp))
    );
}

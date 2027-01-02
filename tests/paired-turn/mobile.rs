//! Same ABI used by Swift and JNI. No real screen, system input or OS keychain.
use super::*;
use iris_mobile::*;
use serde_json::Value;
use std::ffi::{c_void, CString};

#[path = "mobile_restart.rs"]
mod restart;

struct Phone(*mut IrisMobile);
impl Drop for Phone {
    fn drop(&mut self) {
        unsafe { iris_mobile_close(self.0) }
    }
}

impl Phone {
    fn get(&self) -> Option<&IrisMobile> {
        assert!(!self.0.is_null());
        unsafe { self.0.as_ref() }
    }

    fn snapshot(&self) -> Value {
        let mut buf = [0u8; 2048];
        let len = unsafe { iris_mobile_status(self.get(), buf.as_mut_ptr().cast(), buf.len()) };
        assert!(len > 0);
        let status = std::str::from_utf8(&buf[..len as usize]).unwrap();
        assert!(!status.contains("/d/") && !status.contains("IRIS1-"));
        serde_json::from_str(status).unwrap()
    }

    fn status(&self) -> Value {
        let value = self.snapshot();
        assert_ne!(value["phase"], "error", "{}", value["message"]);
        value
    }

    fn route(&self) -> Option<CString> {
        let mut buf = [0u8; 256];
        let n =
            unsafe { iris_mobile_desk_endpoint(self.get(), buf.as_mut_ptr().cast(), buf.len()) };
        (n > 0).then(|| CString::from_vec_with_nul(buf[..=n as usize].to_vec()).unwrap())
    }

    fn text(&self, epoch: u32) -> i32 {
        let command = CString::new(r#"{"Text":"联调"}"#).unwrap();
        unsafe { iris_mobile_input_at(self.get(), epoch, command.as_ptr()) }
    }

    fn check_input(&self, expected: &[iris_protocol::Action]) {
        for action in expected {
            let command = CString::new(serde_json::to_vec(action).unwrap()).unwrap();
            assert_eq!(
                unsafe { iris_mobile_input_at(self.get(), 1, command.as_ptr()) },
                0
            );
        }
        until("authorized input delivered", || {
            RECEIVED.lock().unwrap().len() >= expected.len()
        });
        assert_eq!(std::mem::take(&mut *RECEIVED.lock().unwrap()), expected);
    }

    fn check_paste(&self) {
        use iris_protocol::Action;
        let send =
            |text: &str| unsafe { iris_mobile_text_at(self.get(), 1, text.as_ptr(), text.len()) };
        // A rejected commit must not send its prefix or kill the session.
        assert_eq!(send(&format!("prefix a{}", "\u{301}".repeat(20))), -5);
        assert_eq!(send(&vec!["A"; 130].join("\t")), 0);
        until("mobile paste delivered all 388 actions", || {
            RECEIVED.lock().unwrap().len() >= 388
        });
        let actions = std::mem::take(&mut *RECEIVED.lock().unwrap());
        assert_eq!(actions.len(), 388);
        for (i, action) in actions.iter().enumerate() {
            assert_eq!(
                *action,
                match i % 3 {
                    0 => Action::Text("A".into()),
                    1 => Action::Key(43, true),
                    _ => Action::Key(43, false),
                }
            );
        }
        assert_eq!(self.status()["phase"], "streaming");
    }

    fn present(&self, epoch: u32) -> bool {
        unsafe extern "C" fn render(_: *mut c_void, pixels: *const u8, w: i32, h: i32) {
            assert!(w > 0 && h > 0 && !pixels.is_null());
        }
        let n =
            unsafe { iris_mobile_frame_at(self.get(), epoch, Some(render), std::ptr::null_mut()) };
        if n != 1 {
            return false;
        }
        assert!(self.route().is_none());
        assert_eq!(self.text(epoch), -1);
        assert_eq!(iris_mobile_presented_at(self.get(), epoch), 0);
        true
    }
}

fn until(label: &str, mut predicate: impl FnMut() -> bool) {
    let start = Instant::now();
    while !predicate() {
        assert!(
            start.elapsed() < Duration::from_secs(55),
            "timeout: {label}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    println!("PASS {label} ({:?})", start.elapsed());
}

pub fn run() -> Result<(), String> {
    if std::env::args().nth(1).as_deref() == Some("mobile-restart") {
        return restart::viewer();
    }
    if std::env::args().nth(1).as_deref() == Some("desk-mobile") {
        return short_code();
    }
    let host = AppHandle::new();
    let server = std::env::var("IRIS_WSS_URL").unwrap();
    assert!(server
        .strip_prefix("wss://127.0.0.1:")
        .or_else(|| server.strip_prefix("wss://[::1]:"))
        .unwrap()
        .parse::<u16>()
        .is_ok());
    let seed = rand::random::<[u8; 32]>();
    let phone_id = iris_protocol::DeviceKey::from_seed(&seed).id();
    let endpoint = CString::new(server.clone()).unwrap();
    let hid = CString::new(host.id()).unwrap();
    calls::set_directory(host.clone(), server.clone())?;
    start(
        Options {
            role: model::Role::Host,
            identity: true,
            server,
            expected_peer: String::new(),
            invite: String::new(),
            quality: Quality::Text,
            hardware: true,
            relay: true,
            pixel_perfect: false,
            clipboard: false,
        },
        host.clone(),
    )?;
    until("host invites", || !host.snapshot().invite.is_empty());
    {
        let invite = CString::new(host.snapshot().invite).unwrap();
        let phone = Phone(unsafe {
            iris_mobile_pair(Some(&seed), endpoint.as_ptr(), invite.as_ptr(), 1, 1)
        });
        until("matching check code", || {
            let h = host.snapshot();
            h.phase == Phase::Approval
                && h.peer_id == phone_id
                && h.check_code.len() == 6
                && phone.status()["checkCode"] == h.check_code
        });
        assert!(host.snapshot().peers.is_empty());
        assert_eq!(iris_mobile_presented(phone.get()), -1);
        approve(host.snapshot().approval_id, false, false, host.state())?;
        until("first viewing frame", || phone.present(1));
        until("mutual device proofs after presentation", || {
            let s = phone.status();
            s["phase"] == "streaming"
                && s["peerId"] == host.id()
                && s["control"] == false
                && host.snapshot().peers.iter().any(|p| p.id == phone_id)
        });
        assert_eq!(phone.text(1), -1);
    }
    until("end first share", || host.finished());
    calls::set_access(host.clone(), phone_id, Access::Control)?;
    let directory = unsafe { iris_mobile_directory(Some(&seed), endpoint.as_ptr(), hid.as_ptr()) };
    assert!(!directory.is_null());
    {
        let dir = unsafe { directory.as_ref() };
        wait_online(dir, &host);
        let phone = Phone(unsafe { iris_mobile_dial(dir, hid.as_ptr(), 1, 1) });
        for epoch in 1..=2 {
            until("mobile transport ready for fresh presentation", || {
                let s = phone.status();
                s["epoch"] == epoch && s["phase"] == "granted"
            });
            if epoch == 2 {
                assert_eq!(iris_mobile_presented_at(phone.get(), 1), -2);
                assert_eq!(phone.text(1), -2);
            }
            until("new mobile frame", || phone.present(epoch));
            until("paired control via relay", || {
                let s = phone.status();
                s["control"] == true
                    && s["route"] == "TURN"
                    && host.snapshot().phase == Phase::Streaming
            });
            assert_eq!(phone.text(epoch), 0);
            until("only current epoch delivers text", || {
                RECEIVED
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|a| matches!(a, iris_protocol::Action::Text(_)))
                    .count()
                    == epoch as usize
            });
            if epoch == 1 {
                std::fs::write("cut-turn", b"").unwrap();
            }
        }
    }
    until("mobile disconnect", || host.finished());
    unsafe { iris_mobile_sign_out(directory) };
    Ok(())
}

fn wait_online(dir: Option<&IrisDirectory>, host: &AppHandle) {
    until("saved desktop online", || {
        let mut buf = [0u8; 16384];
        let n = unsafe { iris_mobile_snapshot(dir, buf.as_mut_ptr().cast(), buf.len()) };
        assert!(n > 0);
        let status: Value = serde_json::from_slice(&buf[..n as usize]).unwrap();
        status["online"][0] == host.id()
    });
}

fn approve_mobile(
    host: &AppHandle,
    phone: &Phone,
    mobile_id: &str,
    control: bool,
) -> Result<(), String> {
    until("mobile approval check", || {
        let h = host.snapshot();
        let s = phone.status();
        assert!(s["control"] == false && !h.clipboard_requested);
        h.phase == Phase::Approval
            && h.peer_id == mobile_id
            && h.check_code.len() == 6
            && s["checkCode"] == h.check_code
    });
    assert!(phone.route().is_none());
    assert_eq!(phone.text(1), -1);
    assert_eq!(iris_mobile_presented_at(phone.get(), 1), -1);
    #[cfg(target_os = "macos")]
    let permission = {
        let (tx, rx) = crossbeam_channel::bounded(1);
        *native::PERMISSION.lock().unwrap() = Some(rx);
        tx
    };
    #[cfg(target_os = "macos")]
    let slow = !control && std::env::var_os("IRIS_SLOW_APPROVAL").is_some();
    #[cfg(target_os = "macos")]
    if slow {
        std::thread::sleep(Duration::from_secs(105));
    }
    approve(host.snapshot().approval_id, control, false, host.state())?;
    #[cfg(target_os = "macos")]
    {
        until("approved before recording permission", || {
            let s = phone.status();
            s["phase"] == "waiting" && s["checkCode"] == "" && s["control"] == false
        });
        assert!(!phone.present(1));
        assert_eq!(phone.text(1), -1);
        if slow {
            // Cross both the former 120s client and 180s gateway limits
            // without altering the production clocks or approval policy.
            std::thread::sleep(Duration::from_secs(78));
            assert_eq!(phone.status()["phase"], "waiting");
            assert!(!phone.present(1));
            assert_eq!(phone.text(1), -1);
        }
        permission.send(true).unwrap();
    }
    until("first decoded frame", || {
        let s = phone.status();
        assert!(s["control"] == false && phone.route().is_none());
        if !control {
            assert!(host.snapshot().peers.is_empty());
        }
        phone.present(1)
    });
    until("verified relay stream", || {
        let h = host.snapshot();
        let s = phone.status();
        assert!(!h.clipboard_granted);
        h.phase == Phase::Streaming
            && h.route == "TURN"
            && h.control_granted == control
            && s["phase"] == "streaming"
            && s["route"] == "TURN"
            && s["peerId"] == host.id()
            && s["control"] == control
            && h.peers
                .iter()
                .any(|p| p.id == mobile_id && p.access == Access::Ask)
    });
    Ok(())
}

// The mobile ABI never receives the host's private /d/ URL. It must resolve
// the public number, prove its own key, and export its own route after display.
fn short_code() -> Result<(), String> {
    let origin = desk::origin().ok_or("missing test origin")?;
    assert!(origin
        .strip_prefix("wss://127.0.0.1:")
        .and_then(|port| port.parse::<u16>().ok())
        .is_some());
    assert!(std::env::var("IRISDESK_DESK_ORIGIN").as_deref() == Ok(origin));
    let server = CString::new(origin).unwrap();
    let seeds = desk_live::identities()?;
    let root = tempfile::tempdir().unwrap();
    let host = desk_live::device(&root.path().join("host"), seeds[0], desk::Mode::Share);
    let mobile_id = iris_protocol::DeviceKey::from_seed(&seeds[1]).id();
    until("published ID", || desk_live::published(&host.snapshot()));
    let original = host.snapshot();
    let code = |pin: &str| CString::new(format!("IRIS1-{}-{pin}", original.desk_number)).unwrap();
    let invite = code(&original.desk_pin);
    let no_peer = CString::default();
    let anonymous = Phone(unsafe {
        iris_mobile_open(server.as_ptr(), invite.as_ptr(), no_peer.as_ptr(), 1, 1)
    });
    assert!(anonymous.0.is_null());
    let dial = |invite: &CString| {
        Phone(unsafe { iris_mobile_pair(Some(&seeds[1]), server.as_ptr(), invite.as_ptr(), 1, 1) })
    };
    let reject = |invite: &CString| {
        let before = STARTS.load(SeqCst);
        let pin = host.snapshot().desk_pin;
        let phone = dial(invite);
        until("invalid or consumed PIN denied", || {
            let s = phone.snapshot();
            assert!(host.finished() && host.snapshot().phase == Phase::Idle);
            assert!(s["checkCode"] == "" && s["control"] == false);
            s["phase"] == "error"
        });
        let rejected = phone.snapshot();
        let hint = rejected["message"].as_str().unwrap();
        assert!(hint.contains("电脑在线") && hint.contains("当前的验证码"));
        assert!(!hint.contains(&pin));
        assert!(phone.route().is_none() && host.snapshot().desk_pin == pin);
        assert_eq!(STARTS.load(SeqCst), before);
        assert_eq!(INPUTS.load(SeqCst), 0);
    };
    println!("DESK registered");
    let mut wrong = original.desk_pin.clone();
    wrong.replace_range(0..1, if wrong.starts_with('2') { "3" } else { "2" });
    reject(&code(&wrong));
    println!("DESK wrong-code");

    let endpoint = {
        let phone = dial(&invite);
        approve_mobile(&host, &phone, &mobile_id, false)?;
        assert_eq!(phone.text(1), -1);
        let endpoint = phone.route().ok_or("missing verified mobile endpoint")?;
        assert!(endpoint
            .as_bytes()
            .starts_with(format!("{origin}/d/").as_bytes()));
        // End the first session from the desktop so the phone can verify the
        // remote stop before reusing its route. The second ends on the phone.
        host.state::<Controller>().shutdown(false);
        until("desktop stopped sharing", || {
            let s = phone.snapshot();
            s["phase"] == "error" && s["message"] == "对方已结束会话"
        });
        assert!(phone.route().is_none());
        endpoint
    };
    until("fresh desktop PIN", || {
        let h = host.snapshot();
        host.finished() && desk_live::published(&h) && h.desk_pin != original.desk_pin
    });
    assert!(RECEIVED.lock().unwrap().is_empty());
    println!("DESK mobile-view");
    reject(&invite);
    println!("DESK replay-denied");

    // The phone must get a fresh approval after an unclean process exit.
    restart::interrupt(&host, &seeds[1], &endpoint, &mobile_id)?;

    let peer = CString::new(host.id()).unwrap();
    let directory =
        unsafe { iris_mobile_directory(Some(&seeds[1]), endpoint.as_ptr(), peer.as_ptr()) };
    assert!(!directory.is_null());
    {
        let dir = unsafe { directory.as_ref() };
        wait_online(dir, &host);
        println!("DESK mobile-online");
        let phone = Phone(unsafe { iris_mobile_dial(dir, peer.as_ptr(), 1, 1) });
        approve_mobile(&host, &phone, &mobile_id, true)?;
        println!("DESK mobile-restarted");
        use iris_protocol::Action;
        // Motion and discrete actions have separate lanes. Observe the
        // motion before expecting the ordered click, scroll and key batch.
        phone.check_input(&[Action::Move(4200, 65000)]);
        phone.check_input(&[
            Action::Button(4200, 65000, 2, true),
            Action::Button(4200, 65000, 2, false),
            Action::Wheel(0, -1),
        ]);
        phone.check_input(&probe());
        phone.check_paste();
        println!("DESK mobile-control");
        let bus = &host.state::<Controller>().tools;
        bus.revoke(
            &bus.snapshot().unwrap().token,
            protocol::Permission::Control,
        )?;
        until("viewer and host agree on view-only", || {
            let h = host.snapshot();
            let s = phone.status();
            h.phase == Phase::Streaming
                && !h.control_granted
                && INPUTS.load(SeqCst) == 0
                && s["phase"] == "streaming"
                && s["control"] == false
        });
        assert_eq!(phone.text(1), -1);
        assert!(RECEIVED.lock().unwrap().is_empty());
        println!("DESK mobile-revoked");
    }
    until("mobile control stopped", || host.finished());
    assert_eq!(CAPTURES.load(SeqCst), 0);
    assert_eq!(INPUTS.load(SeqCst), 0);
    unsafe { iris_mobile_sign_out(directory) };
    desk_live::close_device(&host);
    println!("DESK complete");
    Ok(())
}

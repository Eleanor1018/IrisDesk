//! Same ABI used by Swift and JNI. No real screen, system input or OS keychain.
use super::*;
use iris_mobile::*;
use serde_json::Value;
use std::ffi::{c_void, CString};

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

    fn status(&self) -> Value {
        let mut buf = [0u8; 2048];
        let len = unsafe { iris_mobile_status(self.get(), buf.as_mut_ptr().cast(), buf.len()) };
        assert!(len > 0);
        let value: Value = serde_json::from_slice(&buf[..len as usize]).unwrap();
        assert_ne!(value["phase"], "error", "{}", value["message"]);
        value
    }

    fn text(&self, epoch: u32) -> i32 {
        let command = CString::new(r#"{"Text":"联调"}"#).unwrap();
        unsafe { iris_mobile_input_at(self.get(), epoch, command.as_ptr()) }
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
        until("saved desktop online", || {
            let mut buf = [0u8; 16384];
            let n = unsafe { iris_mobile_snapshot(dir, buf.as_mut_ptr().cast(), buf.len()) };
            assert!(n > 0);
            let status: Value = serde_json::from_slice(&buf[..n as usize]).unwrap();
            status["online"][0] == host.id()
        });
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

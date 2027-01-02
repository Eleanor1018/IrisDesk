//! Only the platform boundary is synthetic. No window, device, keychain or clipboard APIs.
use crate::{calls::Hub, latency, protocol::Action, Controller, Devices, Status};
use std::{
    any::Any,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
        Arc, Mutex,
    },
};

pub type State<'a, T> = &'a T;
pub trait Manager {}

#[derive(Clone)]
pub struct AppHandle(Arc<Context>);

struct Context {
    devices: Devices,
    directory: Hub,
    service: Controller,
    viewer: Mutex<Option<crossbeam_channel::Sender<native::Feedback>>>,
    seed: [u8; 32],
}

impl AppHandle {
    pub fn new() -> Self {
        Self::open(std::path::Path::new(":memory:"))
    }

    pub fn open(path: &std::path::Path) -> Self {
        Self::open_seeded(path, rand::random())
    }

    pub fn open_seeded(path: &std::path::Path, seed: [u8; 32]) -> Self {
        Self(Arc::new(Context {
            devices: Devices::open(path).unwrap(),
            directory: Hub::default(),
            service: Controller::default(),
            viewer: Mutex::default(),
            seed,
        }))
    }

    pub fn state<T: Any>(&self) -> &T {
        let state: [&dyn Any; 3] = [&self.0.devices, &self.0.directory, &self.0.service];
        state
            .into_iter()
            .find_map(|s| s.downcast_ref::<T>())
            .unwrap()
    }

    pub fn id(&self) -> String {
        vault::local_key(self, true).unwrap().unwrap().id()
    }

    pub fn snapshot(&self) -> Status {
        crate::status(self.state(), self.state(), self.state()).unwrap()
    }

    pub fn input(&self, action: Action) {
        self.0
            .viewer
            .lock()
            .unwrap()
            .as_ref()
            .expect("viewer window has not opened")
            .try_send(native::Feedback::Input(action))
            .unwrap();
    }

    pub fn finished(&self) -> bool {
        self.0
            .service
            .current
            .lock()
            .unwrap()
            .as_ref()
            .is_none_or(|r| r.task.is_finished())
    }
}

pub mod vault {
    use super::AppHandle;
    use iris_protocol::DeviceKey;
    pub fn local_key(app: &AppHandle, enabled: bool) -> Result<Option<DeviceKey>, String> {
        Ok(enabled.then(|| DeviceKey::from_seed(&app.0.seed)))
    }
}

pub mod clipboard {
    use super::*;
    use crossbeam_channel::{bounded, Receiver, Sender};
    use iris_protocol::Message;
    use std::time::Duration;
    pub static BUSY: AtomicBool = AtomicBool::new(false);
    pub static PAIRED: AtomicBool = AtomicBool::new(false);
    pub static WRITES: AtomicUsize = AtomicUsize::new(0);
    pub static LATE_WRITE: AtomicBool = AtomicBool::new(false);
    const LATE_TEXT: &str = "read before clipboard revocation";
    static SLOW_READ: Mutex<Option<Sender<()>>> = Mutex::new(None);

    pub fn delay_next_read() -> Receiver<()> {
        let (tx, rx) = bounded(0);
        *SLOW_READ.lock().unwrap() = Some(tx);
        rx
    }

    pub struct Clipboard(Option<String>);
    impl Clipboard {
        pub fn new(paired: bool) -> Result<Self, String> {
            if paired {
                assert!(PAIRED.load(SeqCst), "paired clipboard not authorized");
                Ok(Self(Some("文".repeat(Message::CLIPBOARD_LIMIT / 3) + "!")))
            } else {
                assert!(BUSY.load(SeqCst), "manual clipboard not authorized");
                Ok(Self(Some("fixture clipboard".into())))
            }
        }
        pub fn apply(&mut self, text: &str, allowed: impl FnOnce() -> bool) -> Result<(), String> {
            if !allowed() {
                return Err("clipboard permission ended".into());
            }
            if text == LATE_TEXT {
                LATE_WRITE.store(true, SeqCst);
                return Ok(());
            }
            if BUSY.load(SeqCst) {
                assert_eq!(text, "fixture clipboard");
                return Err("clipboard busy".into());
            }
            assert!(PAIRED.load(SeqCst));
            assert_eq!(text.len(), Message::CLIPBOARD_LIMIT);
            WRITES.fetch_add(1, SeqCst);
            Ok(())
        }
        pub fn poll(&mut self) -> Result<Option<Message>, &'static str> {
            let slow = SLOW_READ.lock().unwrap().take();
            if let Some(gate) = slow {
                // Rendezvous twice so revocation must complete while this read
                // is still outstanding, regardless of scheduling or relay RTT.
                gate.send_timeout((), Duration::from_secs(10)).unwrap();
                std::thread::sleep(Duration::from_secs(3));
                gate.send_timeout((), Duration::from_secs(10)).unwrap();
                return Ok(Message::clipboard(LATE_TEXT.into()));
            }
            Ok(self.0.take().and_then(Message::clipboard))
        }
    }
}

pub static CAPTURES: AtomicUsize = AtomicUsize::new(0);
pub static SLOW_START: AtomicBool = AtomicBool::new(false);
pub static STARTS: AtomicUsize = AtomicUsize::new(0);
pub static PRESENTED: AtomicUsize = AtomicUsize::new(0);
pub static HOLD_PRESENTATION: AtomicBool = AtomicBool::new(false);
pub static HELD_FRAMES: AtomicUsize = AtomicUsize::new(0);
pub static INPUTS: AtomicUsize = AtomicUsize::new(0);
pub static RECEIVED: Mutex<Vec<Action>> = Mutex::new(Vec::new());

pub fn probe() -> [Action; 6] {
    [
        Action::Key(4, true),
        Action::Key(4, false),
        Action::Text("中文联调".into()),
        Action::Button(300, 810, 1, true),
        Action::Button(300, 810, 1, false),
        Action::Release,
    ]
}

pub struct Input;
impl Drop for Input {
    fn drop(&mut self) {
        INPUTS.fetch_sub(1, SeqCst);
    }
}
impl Input {
    pub fn new() -> Result<Self, String> {
        assert_eq!(INPUTS.fetch_add(1, SeqCst), 0);
        Ok(Self)
    }
    pub fn set_remote_mac(&mut self, _: bool) {}
    fn record(&self, action: Action) -> Result<(), String> {
        RECEIVED.lock().unwrap().push(action);
        Ok(())
    }
    pub fn text(&mut self, t: &str) -> Result<bool, String> {
        self.record(Action::Text(t.into()))?;
        Ok(true)
    }
    pub fn key(&mut self, k: u16, d: bool) -> Result<(), String> {
        self.record(Action::Key(k, d))
    }
    pub fn button(&mut self, x: u16, y: u16, b: u8, d: bool) -> Result<(), String> {
        if latency::ENABLED.load(SeqCst) {
            latency::applied(x, y, b, d);
        }
        self.record(Action::Button(x, y, b, d))
    }
    pub fn motion(&mut self, x: u16, y: u16) -> Result<(), String> {
        self.record(Action::Move(x, y))
    }
    pub fn scroll(&mut self, x: i32, y: i32) -> Result<(), String> {
        self.record(Action::Wheel(x, y))
    }
    pub fn shortcut(&mut self, keys: &[u16]) -> Result<(), String> {
        for &key in keys {
            self.key(key, true)?;
        }
        for &key in keys.iter().rev() {
            self.key(key, false)?;
        }
        Ok(())
    }
    pub fn pause(&mut self) -> Result<(), String> {
        Ok(())
    }
    pub fn release_all(&mut self) {
        self.record(Action::Release).unwrap();
    }
}

pub static WAKE: Mutex<Vec<[u8; 6]>> = Mutex::new(Vec::new());
pub struct SimulatedBroadcast;
pub fn capture_wake(mac: [u8; 6]) -> SimulatedBroadcast {
    WAKE.lock().unwrap().push(mac);
    SimulatedBroadcast
}
impl SimulatedBroadcast {
    pub fn send(&self) -> Result<(), ()> {
        Ok(())
    }
}

pub mod desktop {
    pub fn revoke_control(_: &super::AppHandle) {}
}

pub mod native {
    pub mod audio {
        use super::super::*;
        pub static PLAYED: AtomicUsize = AtomicUsize::new(0);
        pub struct Sender(std::time::Instant);
        impl Sender {
            pub fn new() -> Result<Self, String> {
                Ok(Self(std::time::Instant::now()))
            }
            pub fn poll(&mut self) -> Result<Option<Vec<u8>>, String> {
                if self.0.elapsed().as_millis() < 20 {
                    return Ok(None);
                }
                self.0 = std::time::Instant::now();
                Ok(Some(vec![0; 160]))
            }
        }
        pub struct Player;
        impl Player {
            pub fn new() -> Result<Self, String> {
                Ok(Self)
            }
            pub fn push(&mut self, packet: &[u8]) -> Result<(), String> {
                assert_eq!(packet, &[0; 160]);
                PLAYED.fetch_add(1, SeqCst);
                Ok(())
            }
        }
    }
    pub fn show_tools(_: &super::AppHandle, _: bool) {}
    pub fn request_attention(_: &super::AppHandle) {}
    pub static SHARING: AtomicBool = AtomicBool::new(false);
    pub struct Sharing;
    pub fn sharing(_: &super::AppHandle, _: bool) -> Sharing {
        assert_eq!(CAPTURES.load(SeqCst), 1);
        assert!(!SHARING.swap(true, SeqCst));
        Sharing
    }
    impl Drop for Sharing {
        fn drop(&mut self) {
            assert!(SHARING.swap(false, SeqCst));
        }
    }
    use super::*;
    use crossbeam_channel::{bounded, Receiver, Sender};
    pub use iris_link::native::{CapturedFrame, Frame};
    use std::{cell::Cell, time::Instant};

    pub struct Display {
        pub id: u64,
        pub width: u32,
        pub height: u32,
        pub primary: bool,
    }
    #[cfg(target_os = "macos")]
    pub static PERMISSION: Mutex<Option<Receiver<bool>>> = Mutex::new(None);
    pub static HOLD_SECOND_CAPTURE: AtomicBool = AtomicBool::new(false);
    pub static SECOND: AtomicBool = AtomicBool::new(false);
    pub static THIRD_ATTACHED: AtomicBool = AtomicBool::new(false);
    pub static MODE_CHANGED: AtomicBool = AtomicBool::new(false);
    pub static REOPEN_ATTEMPTS: AtomicUsize = AtomicUsize::new(0);
    pub static REBOUND: AtomicBool = AtomicBool::new(false);
    pub static RESIZED: AtomicBool = AtomicBool::new(false);
    pub struct Capture(Instant, Cell<Option<u64>>, u64);
    impl Capture {
        pub fn displays() -> Vec<Display> {
            let resized = MODE_CHANGED.load(SeqCst);
            let mut list = vec![
                Display {
                    id: 1,
                    width: 960,
                    height: 540,
                    primary: true,
                },
                Display {
                    id: if resized { 22 } else { 2 },
                    width: if resized { 960 } else { 640 },
                    height: if resized { 640 } else { 480 },
                    primary: false,
                },
            ];
            if THIRD_ATTACHED.load(SeqCst) {
                list.push(Display {
                    id: 3,
                    width: 640,
                    height: 480,
                    primary: false,
                });
            }
            list
        }
        pub fn display_id(&self) -> u64 {
            if self.2 == 21 {
                22
            } else {
                self.2
            }
        }
        pub fn layout_changed(&self) -> Result<bool, String> {
            if self.2 == 21 {
                // The mode was valid at open, then disappeared before a frame.
                return Ok(self.1.replace(Some(0)).is_some());
            }
            Ok(self.2 == 2 && MODE_CHANGED.load(SeqCst))
        }
        pub fn output_id(&self) -> u64 {
            if self.2 == 22 {
                2
            } else {
                self.2
            }
        }
        pub fn reopen(_: bool, output: u64) -> Result<Option<Self>, String> {
            assert_eq!(output, 2, "must not reopen the primary");
            assert!(MODE_CHANGED.load(SeqCst));
            assert_eq!(CAPTURES.load(SeqCst), 0, "old capture must be released");
            let mode = match REOPEN_ATTEMPTS.fetch_add(1, SeqCst) {
                0 => return Ok(None), // transient missing output
                1 => 20,              // capture opened but not yet present in the list
                2 => 21,              // mode changed again before the first frame
                3 => 22,
                _ => panic!("stable output reopened unnecessarily"),
            };
            assert_eq!(CAPTURES.fetch_add(1, SeqCst), 0);
            Ok(Some(Self(Instant::now(), Cell::new(None), mode)))
        }
        pub fn configure_input(&self, _: &mut Input) -> Result<(), String> {
            if self.2 == 22 {
                REBOUND.store(true, SeqCst);
            }
            Ok(())
        }
        pub fn start_on(_: bool, portal: Option<bool>, id: u64) -> Result<Self, String> {
            assert_eq!(id, 2);
            assert!(portal.is_none());
            assert_eq!(CAPTURES.fetch_add(1, SeqCst), 1);
            Ok(Self(Instant::now(), Cell::new(None), id))
        }
        #[cfg(target_os = "macos")]
        pub fn request_permission() -> Result<Option<Receiver<bool>>, String> {
            Ok(PERMISSION.lock().unwrap().take())
        }
        pub fn portal_required() -> bool {
            false
        }
        #[cfg(target_os = "linux")]
        pub fn portal_input_blocked(&self) -> bool {
            false
        }
        #[cfg(target_os = "linux")]
        pub fn pause_portal_input(&self) -> Result<(), String> {
            unreachable!()
        }
        #[cfg(target_os = "linux")]
        pub fn portal_input(&self, _: Action, _: bool) -> Result<(), String> {
            panic!("paired fixture must not dispatch desktop input")
        }
        pub fn start(text: bool, portal_control: Option<bool>) -> Result<Self, String> {
            assert!(
                !latency::ENABLED.load(SeqCst) || !text,
                "expected Smooth on host"
            );
            assert!(portal_control.is_none());
            assert_eq!(CAPTURES.fetch_add(1, SeqCst), 0);
            STARTS.fetch_add(1, SeqCst);
            if SLOW_START.swap(false, SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(2150));
            }
            Ok(Self(Instant::now(), Cell::new(None), 1))
        }
        pub fn check(&self) -> Result<(), String> {
            Ok(())
        }
        pub fn timing(&self) -> iris_link::model::StageTiming {
            Default::default()
        }
        pub fn take(&self) -> Option<CapturedFrame> {
            if self.2 != 1 && HOLD_SECOND_CAPTURE.load(SeqCst) {
                return None;
            }
            if crate::detail::ENABLED.load(SeqCst) && STARTS.load(SeqCst) == 1 {
                return crate::detail::capture(&self.1).map(Into::into);
            }
            let measuring = latency::ENABLED.load(SeqCst);
            let tick = if measuring {
                (self.0.elapsed().as_micros() * 60 / 1_000_000) as u64
            } else {
                (self.0.elapsed().as_millis() / 33) as u64
            };
            if self.1.replace(Some(tick)) == Some(tick) {
                return None;
            }
            let (w, h) = match self.2 {
                1 => (960, 540),
                2 => (640, 480),
                22 => (960, 640),
                _ => panic!("unexpected display capture"),
            };
            let mut pixels = vec![128u8; w * h * 3 / 2];
            pixels[..w * h].fill(218);
            let x = (tick as usize * 9) % (w - 192);
            for line in pixels[..w * h].chunks_mut(w).skip(40).take(180) {
                line[x..x + 192].fill(42);
            }
            if measuring {
                latency::paint(&mut pixels[..w * h], w, h);
            }
            Some(
                Frame {
                    width: w as i32,
                    height: h as i32,
                    bytes: pixels.into(),
                }
                .into(),
            )
        }
    }
    impl Drop for Capture {
        fn drop(&mut self) {
            CAPTURES.fetch_sub(1, SeqCst);
        }
    }

    pub enum Feedback {
        Presented,
        Tools,
        Close,
        Error,
        Input(Action),
    }
    pub struct View {
        pub events: Receiver<Feedback>,
        tx: Sender<Feedback>,
        shown: Cell<bool>,
    }
    impl View {
        pub fn new(app: AppHandle, _: bool) -> Self {
            let (tx, events) = bounded(16);
            *app.0.viewer.lock().unwrap() = Some(tx.clone());
            if latency::ENABLED.load(SeqCst) {
                assert!(latency::VIEW.set(tx.clone()).is_ok());
            }
            Self {
                events,
                tx,
                shown: Cell::new(false),
            }
        }
        pub fn timing(&self) -> iris_link::model::StageTiming {
            Default::default()
        }
        pub fn rearm(&self) {
            self.shown.set(false);
        }
        pub fn tick(&self, frame: Option<Frame>) -> Result<(), String> {
            let Some(frame) = frame else { return Ok(()) };
            if HOLD_PRESENTATION.load(SeqCst) {
                HELD_FRAMES.fetch_add(1, SeqCst);
                return Ok(());
            }
            if crate::detail::ENABLED.load(SeqCst) && STARTS.load(SeqCst) == 1 {
                crate::detail::observe(&frame);
            }
            if latency::ENABLED.load(SeqCst) {
                latency::observe(&frame);
            }
            if frame.width * 3 == frame.height * 4 {
                SECOND.store(true, SeqCst);
            }
            if frame.width * 2 == frame.height * 3 {
                RESIZED.store(true, SeqCst);
            }
            if !self.shown.replace(true) {
                if PRESENTED.load(SeqCst) == 1 && STARTS.load(SeqCst) == 1 {
                    self.tx.send(Feedback::Presented).unwrap();
                    return Ok(());
                }
                let luma = &frame.bytes[..(frame.width * frame.height) as usize];
                assert!(luma.iter().any(|&y| y < 90) && luma.iter().any(|&y| y > 180));
                println!("decoded {} × {}", frame.width, frame.height);
                PRESENTED.fetch_add(1, SeqCst);
                // This action precedes the acknowledgement and must be discarded.
                self.tx
                    .send(Feedback::Input(Action::Text("early".into())))
                    .unwrap();
                self.tx.send(Feedback::Presented).unwrap();
                for action in probe() {
                    self.tx.send(Feedback::Input(action)).unwrap();
                }
            }
            Ok(())
        }
    }
}

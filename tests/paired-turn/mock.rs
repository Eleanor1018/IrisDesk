//! Only the platform boundary is synthetic. No window, device, keychain or clipboard APIs.
use crate::{calls::Hub, protocol::Action, Controller, Devices, Status};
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
    seed: [u8; 32],
}

impl AppHandle {
    pub fn new() -> Self {
        Self::open(std::path::Path::new(":memory:"))
    }

    pub fn open(path: &std::path::Path) -> Self {
        Self(Arc::new(Context {
            devices: Devices::open(path).unwrap(),
            directory: Hub::default(),
            service: Controller::default(),
            seed: rand::random(),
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
    use iris_protocol::Message;
    pub static BUSY: AtomicBool = AtomicBool::new(false);
    pub static PAIRED: AtomicBool = AtomicBool::new(false);
    pub static WRITES: AtomicUsize = AtomicUsize::new(0);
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
        pub fn apply(&mut self, text: &str) -> Result<(), String> {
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
    pub fn text(&mut self, t: &str) -> Result<(), String> {
        self.record(Action::Text(t.into()))
    }
    pub fn key(&mut self, k: u16, d: bool) -> Result<(), String> {
        self.record(Action::Key(k, d))
    }
    pub fn button(&mut self, x: u16, y: u16, b: u8, d: bool) -> Result<(), String> {
        self.record(Action::Button(x, y, b, d))
    }
    pub fn motion(&mut self, x: u16, y: u16) -> Result<(), String> {
        self.record(Action::Move(x, y))
    }
    pub fn scroll(&mut self, x: i32, y: i32) -> Result<(), String> {
        self.record(Action::Wheel(x, y))
    }
    pub fn release_all(&mut self) {
        self.record(Action::Release).unwrap();
    }
}

pub mod native {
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
    pub use iris_link::native::Frame;
    use std::{cell::Cell, time::Instant};

    pub struct Capture(Instant, Cell<Option<u64>>);
    impl Capture {
        pub fn request_permission() -> Result<Option<Receiver<bool>>, String> {
            Ok(None)
        }
        pub fn portal_required() -> bool {
            false
        }
        #[cfg(target_os = "linux")]
        pub fn portal_input(&self, _: Action, _: bool) -> Result<(), String> {
            panic!("paired fixture must not dispatch desktop input")
        }
        pub fn start(_: bool, portal_control: Option<bool>) -> Result<Self, String> {
            assert!(portal_control.is_none());
            assert_eq!(CAPTURES.fetch_add(1, SeqCst), 0);
            STARTS.fetch_add(1, SeqCst);
            if SLOW_START.swap(false, SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(2150));
            }
            Ok(Self(Instant::now(), Cell::new(None)))
        }
        pub fn check(&self) -> Result<(), String> {
            Ok(())
        }
        pub fn take(&self) -> Option<Frame> {
            let tick = (self.0.elapsed().as_millis() / 33) as u64;
            if self.1.replace(Some(tick)) == Some(tick) {
                return None;
            }
            let (w, h) = (960, 540);
            let mut pixels = vec![128u8; w * h * 3 / 2];
            pixels[..w * h].fill(218);
            let x = (tick as usize * 9) % (w - 192);
            for line in pixels[..w * h].chunks_mut(w).skip(40).take(180) {
                line[x..x + 192].fill(42);
            }
            Some(Frame {
                width: w as i32,
                height: h as i32,
                bytes: pixels.into(),
            })
        }
    }
    impl Drop for Capture {
        fn drop(&mut self) {
            CAPTURES.fetch_sub(1, SeqCst);
        }
    }

    pub enum Feedback {
        Presented,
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
        pub fn new(_: AppHandle, _: bool) -> Self {
            let (tx, events) = bounded(16);
            Self {
                events,
                tx,
                shown: Cell::new(false),
            }
        }
        pub fn tick(&self, frame: Option<Frame>) -> Result<(), String> {
            let Some(frame) = frame else { return Ok(()) };
            if HOLD_PRESENTATION.load(SeqCst) {
                HELD_FRAMES.fetch_add(1, SeqCst);
                return Ok(());
            }
            if !self.shown.replace(true) {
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

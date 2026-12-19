use super::{Frame, Latest};
use crate::protocol::Action;
use crossbeam_channel::{bounded, Receiver, Sender};
use std::{
    cell::RefCell,
    ffi::c_void,
    ptr::NonNull,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

#[repr(C)]
struct Raw {
    kind: i32,
    a: i32,
    b: i32,
    c: i32,
    d: i32,
    text: [u8; 256],
}
extern "C" {
    fn iris_view_open(w: i32, h: i32) -> *mut c_void;
    fn iris_view_scale(p: *mut c_void, pixel: i32);
    fn iris_view_present(p: *mut c_void, data: *const u8, w: i32, h: i32) -> i32;
    fn iris_view_poll(p: *mut c_void, event: *mut Raw) -> i32;
    fn iris_view_close(p: *mut c_void);
}

pub enum Feedback {
    Presented,
    Close,
    Error,
    Input(Action),
}
struct Window {
    ptr: NonNull<c_void>,
    owner: u64,
    ready: bool,
}
impl Drop for Window {
    fn drop(&mut self) {
        unsafe { iris_view_close(self.ptr.as_ptr()) }
    }
}
thread_local! {static WINDOW:RefCell<Option<Window>>=const{RefCell::new(None)};}

impl Window {
    fn open(f: &Frame, owner: u64, pixel: bool) -> Option<Self> {
        let ptr = NonNull::new(unsafe { iris_view_open(f.width, f.height) })?;
        unsafe { iris_view_scale(ptr.as_ptr(), pixel.into()) }
        Some(Self {
            ptr,
            owner,
            ready: false,
        })
    }
    fn pump(&mut self, frame: Option<Frame>, tx: &Sender<Feedback>) -> Option<()> {
        let p = self.ptr.as_ptr();
        if let Some(f) = frame {
            if unsafe { iris_view_present(p, f.bytes.as_ptr(), f.width, f.height) } != 0 {
                return None;
            }
            if !self.ready {
                self.ready = true;
                tx.try_send(Feedback::Presented).ok()?;
            }
        }
        for _ in 0..128 {
            let mut e: Raw = unsafe { std::mem::zeroed() };
            if unsafe { iris_view_poll(p, &mut e) } == 0 {
                break;
            }
            let input = match e.kind {
                1 => {
                    tx.try_send(Feedback::Close).ok()?;
                    break;
                }
                2 => Action::Release,
                3 => Action::Move(e.a as u16, e.b as u16),
                4 => Action::Button(e.a as u16, e.b as u16, e.c as u8, e.d != 0),
                5 => Action::Wheel(e.a, e.b),
                6 => Action::Key(e.a as u16, e.b != 0),
                7 => {
                    let end = e.text.iter().position(|&c| c == 0)?;
                    Action::Text(std::str::from_utf8(&e.text[..end]).ok()?.to_owned())
                }
                _ => continue,
            };
            tx.try_send(Feedback::Input(input)).ok()?;
        }
        Some(())
    }
}

/// Post at most one outstanding job to the UI thread. Native pointers stay there.
pub struct View {
    app: tauri::AppHandle,
    id: u64,
    pixel: bool,
    frames: Latest,
    scheduled: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
    tx: Sender<Feedback>,
    pub events: Receiver<Feedback>,
}
impl View {
    pub fn new(app: tauri::AppHandle, pixel: bool) -> Self {
        let (tx, events) = bounded(256);
        Self {
            app,
            id: rand::random(),
            pixel,
            frames: Latest::default(),
            scheduled: Arc::default(),
            failed: Arc::default(),
            tx,
            events,
        }
    }
    pub fn tick(&self, frame: Option<Frame>) -> Result<(), String> {
        if self.failed.load(Ordering::Acquire) {
            return Err("原生会话窗口异常".into());
        }
        if let Some(f) = frame {
            self.frames.put(f)
        }
        if self.scheduled.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let (frames, tx, busy, failed, id, pixel) = (
            self.frames.clone(),
            self.tx.clone(),
            self.scheduled.clone(),
            self.failed.clone(),
            self.id,
            self.pixel,
        );
        self.app
            .run_on_main_thread(move || {
                let ok = WINDOW.with_borrow_mut(|slot| {
                    let next = frames.take();
                    if slot.is_none() {
                        let Some(ref f) = next else { return Some(()) };
                        *slot = Window::open(f, id, pixel);
                    }
                    let window = slot.as_mut()?;
                    if window.owner != id {
                        return None;
                    }
                    window.pump(next, &tx)
                });
                if ok.is_none() {
                    failed.store(true, Ordering::Release);
                    let _ = tx.try_send(Feedback::Error);
                }
                busy.store(false, Ordering::Release);
            })
            .map_err(|_| "窗口事件循环已退出".into())
    }
}
impl Drop for View {
    fn drop(&mut self) {
        let id = self.id;
        let _ = self.app.run_on_main_thread(move || {
            WINDOW.with_borrow_mut(|w| {
                if w.as_ref().is_some_and(|v| v.owner == id) {
                    *w = None
                }
            })
        });
    }
}

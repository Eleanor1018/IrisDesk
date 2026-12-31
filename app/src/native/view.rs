use super::{Frame, Latest};
use crate::protocol::Action;
use crossbeam_channel::{bounded, Receiver, Sender};
use iris_link::model::StageTiming;
use std::{
    cell::RefCell,
    ffi::c_void,
    ptr::NonNull,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Instant,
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

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Layout {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    fullscreen: i32,
    maximized: i32,
    text_mode: i32,
    pixel_perfect: i32,
}

const _: () = assert!(std::mem::size_of::<Layout>() == 8 * std::mem::size_of::<i32>());

extern "C" {
    fn iris_view_open_with_layout_v2(w: i32, h: i32, layout: *const Layout) -> *mut c_void;
    fn iris_view_get_layout_v2(p: *mut c_void, layout: *mut Layout);
    fn iris_view_scale(p: *mut c_void, pixel: i32);
    fn iris_view_present(p: *mut c_void, data: *const u8, w: i32, h: i32) -> i32;
    fn iris_view_poll(p: *mut c_void, event: *mut Raw) -> i32;
    fn iris_view_close(p: *mut c_void);
}

pub enum Feedback {
    Presented,
    Tools,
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
thread_local! {
    static WINDOW: RefCell<Option<Window>> = const { RefCell::new(None) };
    // Each call owns one iris-session thread across all of its transport
    // attempts. Exiting that thread discards its layout, even for the same peer.
    static CALL_LAYOUT: Arc<Mutex<Layout>> = Arc::default();
}

impl Window {
    fn open(f: &Frame, owner: u64, pixel: bool, layout: &Layout) -> Option<Self> {
        let ptr =
            NonNull::new(unsafe { iris_view_open_with_layout_v2(f.width, f.height, layout) })?;
        if layout.width <= 0 || layout.height <= 0 {
            unsafe { iris_view_scale(ptr.as_ptr(), pixel.into()) }
        }
        Some(Self {
            ptr,
            owner,
            ready: false,
        })
    }
    fn pump(
        &mut self,
        frame: Option<Frame>,
        tx: &Sender<Feedback>,
        timing: &Mutex<StageTiming>,
    ) -> Option<()> {
        let p = self.ptr.as_ptr();
        let first = !self.ready && frame.is_some();
        if let Some(f) = frame {
            let start = Instant::now();
            if unsafe { iris_view_present(p, f.bytes.as_ptr(), f.width, f.height) } != 0 {
                return None;
            }
            // Count successful submissions, not queued or replaced frames.
            let elapsed = start.elapsed();
            timing.lock().unwrap().record(elapsed);
        }
        for _ in 0..128 {
            let mut e: Raw = unsafe { std::mem::zeroed() };
            if unsafe { iris_view_poll(p, &mut e) } == 0 {
                // Never stamp events queued for an old image with a new
                // screen ID. A full queue defers the ACK to the next frame.
                if first {
                    self.ready = true;
                    tx.try_send(Feedback::Presented).ok()?;
                }
                break;
            }
            if !self.ready && e.kind != 1 {
                continue;
            }
            if e.kind == 8 {
                tx.try_send(Feedback::Tools).ok()?;
                continue;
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
    layout: Arc<Mutex<Layout>>,
    frames: Latest,
    timing: Arc<Mutex<StageTiming>>,
    scheduled: Arc<AtomicBool>,
    reset: Arc<AtomicBool>,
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
            layout: CALL_LAYOUT.with(Arc::clone),
            frames: Latest::default(),
            timing: Arc::default(),
            scheduled: Arc::default(),
            reset: Arc::default(),
            failed: Arc::default(),
            tx,
            events,
        }
    }
    pub fn timing(&self) -> StageTiming {
        *self.timing.lock().unwrap()
    }
    pub fn rearm(&self) {
        self.frames.take();
        self.reset.store(true, Ordering::Release);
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
        let layout = self.layout.clone();
        let reset = self.reset.clone();
        let timing = self.timing.clone();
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
                    let changed = reset.swap(false, Ordering::AcqRel);
                    let next = frames.take();
                    if slot.is_none() {
                        let Some(ref f) = next else { return Some(()) };
                        // The previous close job runs on this same UI queue.
                        let saved = *layout.lock().unwrap();
                        *slot = Window::open(f, id, pixel, &saved);
                    }
                    let window = slot.as_mut()?;
                    if window.owner != id {
                        return None;
                    }
                    if changed {
                        window.ready = false;
                    }
                    window.pump(next, &tx, &timing)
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
        let layout = self.layout.clone();
        let _ = self.app.run_on_main_thread(move || {
            WINDOW.with_borrow_mut(|w| {
                if let Some(window) = w.as_ref().filter(|v| v.owner == id) {
                    let mut saved = Layout::default();
                    unsafe { iris_view_get_layout_v2(window.ptr.as_ptr(), &mut saved) };
                    *layout.lock().unwrap() = saved;
                    *w = None;
                }
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_lives_only_for_retries_on_the_same_call_thread() {
        let first = std::thread::spawn(|| {
            let view = CALL_LAYOUT.with(Arc::clone);
            view.lock().unwrap().width = 1024;
            let retry = CALL_LAYOUT.with(Arc::clone);
            assert_eq!(retry.lock().unwrap().width, 1024);
            Arc::downgrade(&retry)
        })
        .join()
        .unwrap();
        assert!(first.upgrade().is_none());
        assert_eq!(CALL_LAYOUT.with(Arc::clone).lock().unwrap().width, 0);
    }
}

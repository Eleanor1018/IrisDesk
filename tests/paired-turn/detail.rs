// The final image is captured exactly once. All subsequent submissions must
// come from the production refresh policy. Measure real decoded luma.
use iris_link::native::Frame;
use std::{
    cell::Cell,
    sync::{atomic::AtomicBool, Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

pub static REPAIRED: AtomicBool = AtomicBool::new(false);
pub static ENABLED: AtomicBool = AtomicBool::new(false);
static SOURCE: OnceLock<Source> = OnceLock::new();
static DETAIL: Mutex<Detail> = Mutex::new(Detail {
    size: (0, 0),
    sharp_since: None,
    refined: false,
    motion: None,
});

struct Detail {
    size: (i32, i32),
    sharp_since: Option<Duration>,
    refined: bool,
    motion: Option<Motion>,
}

struct Source {
    image: Frame,
    start: Instant,
    scroll: Option<Scroll>,
}

struct Scroll {
    start: Instant,
    stopped: OnceLock<Instant>,
}

// The same track crosses 720 source pixels on every test desktop.
const TICKS: u64 = 120;
const STEP: usize = 6;

struct Motion {
    first_y: usize,
    last_y: usize,
    last_at: Instant,
    advances: u32,
    max_gap: Duration,
}

impl Motion {
    fn observe(&mut self, y: usize, now: Instant) {
        // Ignore sub-step rounding when the decoder changes resolution.
        if self.last_y.saturating_sub(y) < STEP / 2 {
            return;
        }
        self.max_gap = self.max_gap.max(now.duration_since(self.last_at));
        self.last_at = now;
        self.last_y = y;
        self.advances += 1;
    }

    fn check(&self, stopped: Instant, sharp: Instant) {
        let distance = self.first_y - self.last_y;
        let gap = self.max_gap.max(stopped.duration_since(self.last_at));
        println!(
            "SCROLL displacement={distance}px advances={} max_gap={}ms stop_to_native={}ms",
            self.advances,
            gap.as_millis(),
            sharp.duration_since(stopped).as_millis()
        );
        assert!(
            distance >= 540 && self.advances >= 20,
            "insufficient decoded motion"
        );
        assert!(gap <= Duration::from_secs(1), "decoded scrolling stalled");
    }
}

fn source() -> Source {
    let size = std::env::var("IRIS_FIXTURE_TEXT_SIZE").unwrap();
    let (w, h) = size.split_once('x').unwrap();
    let (width, height): (usize, usize) = (w.parse().unwrap(), h.parse().unwrap());
    assert!((640..=3840).contains(&width) && (480..=2160).contains(&height));
    let start = Instant::now();
    println!("DETAIL source={size}");
    let mut pixels = vec![128; width * height * 3 / 2];
    for (y, line) in pixels[..width * height].chunks_exact_mut(width).enumerate() {
        line.fill(220);
        if y < 32 {
            line[..64].fill(55); // A marker also visible in the first small IDR.
            continue;
        }
        for (x, pixel) in line.iter_mut().enumerate() {
            let (i, j) = (x % 68, y % 33);
            if i < 48
                && j < 15
                && i % 8 != 0
                && (i % 8 == 1 || j == 1 || j == 6 || (j + i) % 13 == 2)
            {
                *pixel = 55;
            }
        }
    }
    let image = Frame {
        width: width as i32,
        height: height as i32,
        bytes: pixels.into(),
    };
    let scroll = (std::env::var("IRIS_FIXTURE_SCROLL").as_deref() == Ok("1")).then(|| Scroll {
        start: Instant::now(),
        stopped: OnceLock::new(),
    });
    Source {
        image,
        start,
        scroll,
    }
}

pub fn capture(previous: &Cell<Option<u64>>) -> Option<Frame> {
    let source = SOURCE.get_or_init(source);
    let Some(scroll) = &source.scroll else {
        return previous
            .replace(Some(0))
            .is_none()
            .then(|| source.image.clone());
    };
    let tick = (scroll.start.elapsed().as_millis() as u64 * 30 / 1000).min(TICKS);
    if previous.replace(Some(tick)) == Some(tick) {
        return None;
    }
    let mut frame = source.image.clone();
    if tick == TICKS {
        scroll.stopped.set(Instant::now()).unwrap();
        return Some(frame);
    }
    // Move the real stroke pattern and a dark marker in its left margin.
    // Only luma changes because the source is monochrome NV12.
    let (w, h) = (frame.width as usize, frame.height as usize);
    let offset = (TICKS - tick) as usize * STEP;
    let luma = &mut Arc::make_mut(&mut frame.bytes)[..w * h];
    luma.rotate_right(offset * w);
    for (y, line) in luma.chunks_exact_mut(w).enumerate() {
        line[..64].fill(if y.abs_diff(h / 5 + offset) < 32 {
            55
        } else {
            220
        });
    }
    Some(frame)
}

impl Scroll {
    fn moving(&self, frame: &Frame, source: &Frame, motion: &mut Option<Motion>) -> bool {
        let (w, h) = (frame.width as usize, frame.height as usize);
        let x = 32 * w / source.width as usize;
        // The final image has a dark top-left corner. Reject queued motion
        // even if its periodic stems happen to line up with the reference.
        if self.stopped.get().is_some() {
            return frame.bytes[x] >= 120;
        }
        let now = Instant::now();
        let mut rows = (0..h).filter(|&y| frame.bytes[y * w + x] < 120);
        if let Some(first) = rows.next() {
            let last = rows.next_back().unwrap_or(first);
            let y = (first + last) * source.height as usize / (2 * h);
            let motion = motion.get_or_insert(Motion {
                first_y: y,
                last_y: y,
                last_at: now,
                advances: 0,
                max_gap: now.duration_since(self.start),
            });
            motion.observe(y, now);
        }
        true
    }
}

pub fn observe(frame: &Frame) {
    let source = SOURCE.get().unwrap();
    let (width, height) = (source.image.width as usize, source.image.height as usize);
    let elapsed = source.start.elapsed();
    let mut state = DETAIL.lock().unwrap();
    let size = (frame.width, frame.height);
    if size != state.size {
        println!("DETAIL {}×{} at {}ms", size.0, size.1, elapsed.as_millis());
        state.size = size;
    }
    let moving = source
        .scroll
        .as_ref()
        .is_some_and(|scroll| scroll.moving(frame, &source.image, &mut state.motion));
    if moving || size != (width as i32, height as i32) {
        state.sharp_since = None;
        state.refined = false;
        return;
    }
    // Sample known one-pixel stems and adjacent background. Upscaling a
    // blurry thumbnail to full dimensions must not satisfy this assertion.
    let mut contrast = 0_i32;
    let mut count = 0;
    for y in (33..height - 16).step_by(33) {
        for x in (0..width - 48).step_by(68) {
            let offset = (y + 3) * width + x;
            contrast += i32::from(frame.bytes[offset]) - i32::from(frame.bytes[offset + 1]);
            count += 1;
        }
    }
    let contrast = (contrast / count).max(0) as usize;
    // A single burst or a transient upgrade followed by rollback must not pass.
    if contrast < 120 {
        state.sharp_since = None;
        state.refined = false;
        return;
    }
    let first = state.sharp_since.is_none();
    let since = *state.sharp_since.get_or_insert(elapsed);
    // The host refines at 400 ms intervals for 2 s. Require another
    // decoded frame in the latter half, even if the stream goes silent.
    let separated = elapsed.saturating_sub(since) >= Duration::from_secs(1);
    if first || (separated && !state.refined) {
        println!(
            "DETAIL native={}ms contrast={contrast}/165",
            elapsed.as_millis()
        );
    }
    state.refined |= separated;
}

pub fn refined() -> bool {
    let state = DETAIL.lock().unwrap();
    let Some(since) = state.sharp_since else {
        return false;
    };
    let source = SOURCE.get().unwrap();
    let sharp = source.start + since;
    if !state.refined || sharp.elapsed() < Duration::from_secs(2) {
        return false;
    }
    if let Some(scroll) = &source.scroll {
        state
            .motion
            .as_ref()
            .expect("no decoded scrolling")
            .check(*scroll.stopped.get().unwrap(), sharp);
    }
    true
}

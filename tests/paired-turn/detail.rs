// A single damage event. All subsequent submissions must come from the
// production refresh policy. Measure real decoded luma, not reported size alone.
use iris_link::native::Frame;
use std::{
    sync::{atomic::AtomicBool, Mutex, OnceLock},
    time::{Duration, Instant},
};

pub static ENABLED: AtomicBool = AtomicBool::new(false);
static SOURCE: OnceLock<Source> = OnceLock::new();
static DETAIL: Mutex<Detail> = Mutex::new(Detail {
    size: (0, 0),
    sharp_since: None,
    refined: false,
});

struct Detail {
    size: (i32, i32),
    sharp_since: Option<Duration>,
    refined: bool,
}

#[derive(Clone, Copy, Debug)]
struct Source {
    width: usize,
    height: usize,
    start: Instant,
}

pub fn source() -> Frame {
    let size = std::env::var("IRIS_FIXTURE_STATIC_TEXT").unwrap();
    let (w, h) = size.split_once('x').unwrap();
    let (width, height): (usize, usize) = (w.parse().unwrap(), h.parse().unwrap());
    assert!((640..=3840).contains(&width) && (480..=2160).contains(&height));
    SOURCE
        .set(Source {
            width,
            height,
            start: Instant::now(),
        })
        .unwrap();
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
    Frame {
        width: width as i32,
        height: height as i32,
        bytes: pixels.into(),
    }
}

pub fn observe(frame: &Frame) {
    let Source {
        width,
        height,
        start,
    } = *SOURCE.get().unwrap();
    let elapsed = start.elapsed();
    let mut state = DETAIL.lock().unwrap();
    let size = (frame.width, frame.height);
    if size != state.size {
        println!("DETAIL {}×{} at {}ms", size.0, size.1, elapsed.as_millis());
        state.size = size;
    }
    if size != (width as i32, height as i32) {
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
    state.refined
        && state.sharp_since.is_some_and(|since| {
            SOURCE.get().unwrap().start.elapsed().saturating_sub(since) >= Duration::from_secs(2)
        })
}

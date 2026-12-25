// A single damage event. All subsequent submissions must come from the
// production refresh policy. Measure real decoded luma, not reported size alone.
use iris_link::native::Frame;
use std::{
    sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    time::Instant,
};

pub static ENABLED: AtomicBool = AtomicBool::new(false);
static LAST_WIDTH: AtomicUsize = AtomicUsize::new(0);
static NATIVE_FRAMES: AtomicUsize = AtomicUsize::new(0);
static CONTRAST: AtomicUsize = AtomicUsize::new(0);
static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
const WIDTH: usize = 1920;
const HEIGHT: usize = 1080;

pub fn source() -> Frame {
    START.set(Instant::now()).unwrap();
    let mut pixels = vec![128; WIDTH * HEIGHT * 3 / 2];
    for (y, line) in pixels[..WIDTH * HEIGHT].chunks_exact_mut(WIDTH).enumerate() {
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
        width: WIDTH as i32,
        height: HEIGHT as i32,
        bytes: pixels.into(),
    }
}

pub fn observe(frame: &Frame) {
    let elapsed = START.get().unwrap().elapsed().as_millis();
    if LAST_WIDTH.swap(frame.width as usize, SeqCst) != frame.width as usize {
        println!("DETAIL {}×{} at {elapsed}ms", frame.width, frame.height);
    }
    if (frame.width, frame.height) != (WIDTH as i32, HEIGHT as i32) {
        return;
    }
    // Sample known one-pixel stems and adjacent background. Upscaling a
    // blurry thumbnail to full dimensions must not satisfy this assertion.
    let mut contrast = 0_i32;
    let mut count = 0;
    for y in (33..HEIGHT - 16).step_by(33) {
        for x in (0..WIDTH - 48).step_by(68) {
            let offset = (y + 3) * WIDTH + x;
            contrast += i32::from(frame.bytes[offset]) - i32::from(frame.bytes[offset + 1]);
            count += 1;
        }
    }
    let contrast = (contrast / count).max(0) as usize;
    CONTRAST.fetch_max(contrast, SeqCst);
    let n = NATIVE_FRAMES.fetch_add(1, SeqCst);
    if n < 2 {
        println!("DETAIL native={elapsed}ms contrast={contrast}/165");
    }
}

pub fn refined() -> bool {
    NATIVE_FRAMES.load(SeqCst) >= 2 && CONTRAST.load(SeqCst) >= 120
}

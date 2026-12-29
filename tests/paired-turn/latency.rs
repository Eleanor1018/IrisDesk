// One process and one Instant clock, from mock viewer event to decoded luma.
// Only one click can be outstanding. Every captured response has a distinct ID
// so a dropped first frame doesn't get counted as encoder/network latency.
use crate::{mock::native::Feedback, protocol::Action};
use crossbeam_channel::{bounded, Sender};
use iris_link::native::Frame;
use std::{
    sync::{atomic::AtomicBool, Mutex, OnceLock},
    time::{Duration, Instant},
};

pub static ENABLED: AtomicBool = AtomicBool::new(false);
pub static VIEW: OnceLock<Sender<Feedback>> = OnceLock::new();
static CURRENT: Mutex<Option<Trial>> = Mutex::new(None);

const WARMUP: u8 = 4;
const SAMPLES: u8 = 40;
const ROW: u16 = 32768;
const BITS: usize = 24;

struct Trial {
    id: u8,
    sent: Instant,
    applied: Option<Instant>,
    captures: Vec<Instant>,
    done: Sender<[Duration; 5]>,
}

pub fn applied(x: u16, y: u16, button: u8, down: bool) {
    if !down || y != ROW {
        return;
    }
    let now = Instant::now();
    let mut current = CURRENT.lock().unwrap();
    let trial = current.as_mut().expect("unexpected synthetic click");
    assert_eq!((x, button), (u16::from(trial.id), 1));
    assert!(trial.applied.replace(now).is_none());
}

fn marker(id: u8, frame: u8) -> u32 {
    u32::from_be_bytes([0, id, frame, id ^ frame ^ 0xa5])
}

pub fn paint(luma: &mut [u8], width: usize, height: usize) {
    let mut current = CURRENT.lock().unwrap();
    let Some(trial) = current.as_mut().filter(|t| t.applied.is_some()) else {
        return;
    };
    let code = marker(trial.id, trial.captures.len().try_into().unwrap());
    // Two complementary rows below the moving block survive resolution changes.
    let start = height * 2 / 3;
    for y in 0..height / 4 {
        let row = &mut luma[(start + y) * width..(start + y + 1) * width];
        for (i, cell) in row.chunks_exact_mut(width / BITS).enumerate() {
            let bright = (code >> i & 1 != 0) ^ (y >= height / 8);
            cell.fill(if bright { 220 } else { 32 });
        }
    }
    trial.captures.push(Instant::now());
}

pub fn observe(frame: &Frame) {
    let now = Instant::now();
    let (w, h) = (frame.width as usize, frame.height as usize);
    let mut code = 0;
    for i in 0..BITS {
        let x = (2 * i + 1) * w / (2 * BITS);
        let y = |row: usize| frame.bytes[(row * h / 48) * w + x];
        let (a, b) = (y(35), y(41));
        if a.abs_diff(b) < 96 {
            return;
        }
        code |= u32::from(a > b) << i;
    }
    let [_, id, index, _] = code.to_be_bytes();
    let mut current = CURRENT.lock().unwrap();
    let Some(trial) = current.as_ref() else {
        return;
    };
    if id != trial.id || code != marker(id, index) {
        return;
    }
    let Some(&captured) = trial.captures.get(index as usize) else {
        return;
    };
    let applied = trial.applied.unwrap();
    let first = trial.captures[0];
    let stages = [
        applied - trial.sent,
        first - applied,
        captured - first,
        now - captured,
        now - trial.sent,
    ];
    assert_eq!(stages[..4].iter().sum::<Duration>(), stages[4]);
    current.take().unwrap().done.try_send(stages).unwrap();
}

pub fn run(slow: bool) {
    let view = VIEW.get().unwrap();
    let (done, visible) = bounded(1);
    let mut samples = Vec::new();
    for id in 1..=WARMUP + SAMPLES {
        // Vary the phase relative to the 60 Hz source without random delays.
        std::thread::sleep(Duration::from_millis(7 + u64::from(id) * 11 % 23));
        *CURRENT.lock().unwrap() = Some(Trial {
            id,
            sent: Instant::now(),
            applied: None,
            captures: Vec::new(),
            done: done.clone(),
        });
        for down in [true, false] {
            let click = Action::Button(id.into(), ROW, 1, down);
            view.try_send(Feedback::Input(click)).unwrap();
        }
        let sample = visible
            .recv_timeout(Duration::from_secs(4))
            .expect("no matching decoded click marker within four seconds");
        if id > WARMUP {
            samples.push(sample);
        }
    }
    println!(
        "LATENCY samples={SAMPLES} warmup={WARMUP} source=960x540@60 relay=TURN/TCP slow={slow}"
    );
    for (index, stage) in ["input", "capture", "skipped", "video", "total"]
        .iter()
        .enumerate()
    {
        let mut times: Vec<_> = samples.iter().map(|s| s[index]).collect();
        times.sort_unstable();
        let percentile =
            |p: usize| times[(p * times.len()).div_ceil(100) - 1].as_secs_f64() * 1000.0;
        println!(
            "LATENCY stage={stage} p50_ms={:.2} p95_ms={:.2}",
            percentile(50),
            percentile(95)
        );
        if slow && matches!(*stage, "input" | "video") {
            assert!(percentile(50) >= 280.0, "expected 290 ms delayed relay leg");
        }
    }
}

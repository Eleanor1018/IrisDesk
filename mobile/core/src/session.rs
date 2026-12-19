use crate::{Action, Options, Ordering, Phase, State};
use crossbeam_channel::Receiver;
use iris_link::transport::Transport;
use iris_protocol::Message;
use std::time::{Duration, Instant};

enum Stage {
    Connecting,
    Waiting,
    Granted,
    Streaming,
}

pub(super) fn run(state: &State, options: Options, input: Receiver<Action>) -> Result<(), String> {
    let mut link = Transport::new(&options, state.status.clone(), &state.stop, None)?;
    let mut pending = Vec::new();
    let mut stage = Stage::Connecting;
    let mut screen = 0;
    let mut control = false;
    let mut report = false;
    let mut last_size = None;
    let mut heartbeat = Instant::now();
    let mut deadline = heartbeat + Duration::from_secs(50);
    let mut seen = heartbeat;
    let mut previous = std::time::SystemTime::now();
    while !state.stop.load(Ordering::Acquire) {
        let tick = std::time::SystemTime::now();
        if tick.duration_since(previous).unwrap_or_default() > Duration::from_secs(2) {
            // Never replay outstanding touch/key events after suspension.
            if link.ready() {
                link.goodbye()
            }
            return Err("应用已挂起，请重新连接".into());
        }
        previous = tick;
        pending.extend(link.poll()?);
        if pending.len() > 256 {
            return Err("消息队列已满".into());
        }
        let now = Instant::now();
        if !matches!(stage, Stage::Streaming) && now > deadline {
            return Err("连接超时，请重新邀请".into());
        }
        if link.ready() {
            if matches!(stage, Stage::Connecting) {
                let check = rand::random_range(0..1_000_000u32);
                link.send(Message::request(cfg!(target_os = "ios"), false, check))?;
                let mut s = state.status.lock().unwrap();
                s.set(Phase::Waiting, "等待电脑确认");
                s.show_check(check)?;
                stage = Stage::Waiting;
                deadline = now + Duration::from_secs(120);
                seen = now;
            }
            if now.duration_since(seen) > Duration::from_secs(8) {
                return Err("连接已中断".into());
            }
            for msg in pending.drain(..) {
                seen = now;
                match msg {
                    Message::Alive => {}
                    Message::Bye => return Ok(()),
                    Message::Grant {
                        control: allow,
                        clipboard: false,
                        screen: id,
                        report_size,
                        ..
                    } if matches!(stage, Stage::Waiting) => {
                        screen = id;
                        control = allow;
                        report = report_size;
                        let mut s = state.status.lock().unwrap();
                        s.set(Phase::Approval, "等待首帧");
                        s.peer_id = link.wire.verified_peer().unwrap_or_default().to_owned();
                        link.peer.accept_frames(&link.remote);
                        stage = Stage::Granted;
                        deadline = now + Duration::from_secs(20);
                    }
                    _ => return Err("会话权限不匹配".into()),
                }
            }
            if let Some(f) = link.peer.take() {
                state.frames.put(f);
            }
            if matches!(stage, Stage::Granted) && state.presented.load(Ordering::Acquire) {
                link.send(Message::Presented(screen))?;
                let mut s = state.status.lock().unwrap();
                s.set(Phase::Streaming, "已连接");
                s.control_granted = control;
                stage = Stage::Streaming;
            }
            if matches!(stage, Stage::Streaming) {
                if report {
                    let size = *state.delivered.lock().unwrap();
                    if size != last_size {
                        if let Some((w, h)) = size {
                            link.send(Message::Decoded(screen, w, h))?;
                        }
                        last_size = size;
                    }
                }
                if control {
                    for a in input.try_iter().take(64) {
                        if state.stop.load(Ordering::Acquire) {
                            break;
                        }
                        link.send(Message::Input(screen, a))?;
                    }
                }
            }
            if now >= heartbeat {
                link.send(Message::Alive)?;
                heartbeat = now + Duration::from_secs(1);
            }
            if !state.stop.load(Ordering::Acquire) {
                link.flush()?
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    if link.ready() {
        link.goodbye()
    }
    Ok(())
}

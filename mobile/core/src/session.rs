use crate::{Action, Options, Ordering, Phase, Seed, State};
use crossbeam_channel::Receiver;
use iris_link::transport::Transport;
use iris_protocol::{DeviceKey, Message, Permission};
use iris_session::{call::Call, Grant, Health, Step};
use std::time::{Duration, Instant};

// Include time asleep without treating adjustments to the wall clock as
// suspension. Platforms also stop the session on entering the background.
#[cfg(any(target_os = "ios", target_os = "android"))]
fn continuous_time() -> Result<Duration, String> {
    #[cfg(target_os = "ios")]
    let clock = libc::CLOCK_MONOTONIC_RAW;
    #[cfg(target_os = "android")]
    let clock = libc::CLOCK_BOOTTIME;
    let mut t = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: t is writable and clock_gettime never retains the pointer.
    if unsafe { libc::clock_gettime(clock, &mut t) } != 0 {
        return Err("无法确认设备唤醒时间".into());
    }
    Ok(Duration::new(t.tv_sec as u64, t.tv_nsec as u32))
}

// Desktop builds exercise the same session worker in tests.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn continuous_time() -> Result<Duration, String> {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    Ok(START.get_or_init(Instant::now).elapsed())
}

pub(super) fn run(
    state: &State,
    mut options: Options,
    input: Receiver<(u32, Action)>,
    seed: Option<Seed>,
    mut call: Option<Call>,
    dial: Option<crate::desk::Dial>,
) -> Result<(), String> {
    let desk = match dial {
        Some(dial) => Some(dial.resolve(
            &mut options,
            seed.as_deref().ok_or("缺少本机设备身份")?,
            state,
        )?),
        None => None,
    };
    let mut epoch = 1u32;
    loop {
        let key = seed.as_ref().map(|bytes| DeviceKey::from_seed(bytes));
        let login = if let Some(c) = &mut call {
            c.check_key(key.as_ref())?;
            c.prepare(&mut options, &state.status, &state.stop)?
        } else {
            None
        };
        if state.stop.load(Ordering::Acquire) {
            return Ok(());
        }
        let mut link = Transport::open(&options, state.status.clone(), &state.stop, key, login)?;
        let mut attempt = Attempt {
            state,
            desk: desk.as_ref(),
            confirmation: None,
            epoch,
            step: Step::Connecting,
            interrupted: false,
            grant: None,
            decoded: None,
        };
        let result = attempt.drive(&mut link, call.as_mut(), &input, &options.expected_peer);
        if result.is_err() && attempt.interrupted && !state.stop.load(Ordering::Acquire) {
            if let Some(c) = &mut call {
                if c.retry_open()
                    && (attempt
                        .step
                        .can_start_retry(link.checking_ice() || c.has_pending_dial())
                        || attempt.step.can_resume(c.recovering(), false))
                {
                    c.recheck_directory();
                    epoch = epoch.checked_add(1).ok_or("连接次数超出限制")?;
                    state.begin(epoch);
                    // Stop old input, callbacks and GPU acknowledgements before
                    // opening another transport. Only the call survives.
                    drop(link);
                    while input.try_recv().is_ok() {}
                    c.advance()?;
                    continue;
                }
            }
        }
        if link.ready() {
            link.goodbye()
        }
        return result;
    }
}

struct Attempt<'a> {
    state: &'a State,
    desk: Option<&'a crate::desk::Introduction>,
    confirmation: Option<crate::desk::Confirmation>,
    epoch: u32,
    step: Step,
    interrupted: bool,
    grant: Option<Grant>,
    decoded: Option<(i32, i32)>,
}

impl Attempt<'_> {
    fn drive(
        &mut self,
        link: &mut Transport,
        mut call: Option<&mut Call>,
        input: &Receiver<(u32, Action)>,
        expected: &str,
    ) -> Result<(), String> {
        let state = self.state;
        let mut pending = Vec::new();
        let mut health = Health::new(Instant::now());
        let mut deadline = Instant::now() + Duration::from_secs(50);
        let mut preparing = false;
        let mut previous = continuous_time()?;
        while !state.stop.load(Ordering::Acquire) {
            let tick = continuous_time()?;
            if tick.saturating_sub(previous) > Duration::from_secs(2) {
                return Err("应用已挂起，请重新连接".into());
            }
            previous = tick;
            // Losing desk-v1 invalidates the offer even if the media socket
            // is still waiting for approval or the very first frame.
            if self.step != Step::Active && self.desk.is_some_and(|desk| !desk.connected()) {
                return Err(crate::desk::REPAIR.into());
            }
            pending.extend(
                link.poll()
                    .inspect_err(|_| self.interrupted = link.interrupted())?,
            );
            if pending.len() > 256 {
                return Err("消息队列已满".into());
            }
            if let Some(reason) = pending.iter().find_map(Message::end_reason) {
                *state.remote_end.lock().unwrap() = Some(reason);
                return Ok(());
            }
            let now = Instant::now();
            if let Some(c) = call.as_deref_mut() {
                if !link.ready() {
                    c.check_deadline(now)
                        .map_err(|why| format!("{why}（{}）", link.timeout_reason()))?;
                }
                if pending.is_empty()
                    && c.retry_requested(
                        self.step.can_start_retry(!link.ready()),
                        link.gathering_stalled(),
                    )
                {
                    self.interrupted = true;
                    return Err("连接已中断".into());
                }
            }
            // A late first frame must still leave the full pairing round trip.
            let expires = self.confirmation.as_ref().map_or(deadline, |c| c.deadline);
            if self.step != Step::Active && now > expires {
                self.interrupted = self.step == Step::Granted;
                return Err(match self.step {
                    Step::Requested if preparing => "电脑已批准，但屏幕准备超时",
                    Step::Requested => "等待电脑确认或准备屏幕超时",
                    Step::Granted if self.confirmation.is_some() => crate::desk::REPAIR,
                    Step::Granted => "已获批准，但未能显示首帧",
                    _ => link.timeout_reason(),
                }
                .into());
            }
            if link.ready() {
                if self.step == Step::Connecting {
                    let (check, mut msg) =
                        self.step.request(cfg!(target_os = "ios"), false, false)?;
                    if let Message::Request {
                        session_updates, ..
                    } = &mut msg
                    {
                        *session_updates = true;
                    }
                    link.send(msg)?;
                    let mut s = state.status.lock().unwrap();
                    s.set(Phase::Waiting, "等待电脑确认");
                    s.show_check(check)?;
                    // Legacy hosts send only Grant after capture is ready.
                    // Allow their entire approval + OS prompt + startup budget.
                    // The host still expires unapproved requests at 120 s.
                    deadline = now + Duration::from_secs(120 + 100 + 20 + 5);
                    health.received(now);
                }
                if !health.alive(self.step, now, call.as_deref()) {
                    self.interrupted = true;
                    return Err("连接已中断".into());
                }
                for msg in pending.drain(..) {
                    if state.stop.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    health.received(now);
                    match msg {
                        Message::Alive => continue,
                        Message::PreparingScreen if self.step == Step::Requested && !preparing => {
                            // A single bounded extension. Keep waiting for a
                            // verified Grant before accepting any frame.
                            preparing = true;
                            deadline = now + Duration::from_secs(100 + 20 + 5);
                            state
                                .status
                                .lock()
                                .unwrap()
                                .set(Phase::Waiting, "电脑已批准，正在准备屏幕");
                            continue;
                        }
                        Message::Revoke(Permission::Control)
                            if matches!(self.step, Step::Granted | Step::Active) =>
                        {
                            let grant = self.grant.as_mut().ok_or("尚未获得授权")?;
                            grant.control = false;
                            state.status.lock().unwrap().control_granted = false;
                            link.wire.discard(Permission::Control);
                            while input.try_recv().is_ok() {}
                            continue;
                        }
                        _ => {}
                    }
                    let peer = link.wire.verified_peer().unwrap_or_default();
                    self.grant = Some(self.step.grant(msg, expected, peer, false, false)?);
                    let mut s = state.status.lock().unwrap();
                    s.set(Phase::Approval, "等待首帧");
                    s.peer_id = peer.to_owned();
                    link.peer.accept_frames(&link.remote);
                    deadline = now + Duration::from_secs(20);
                }
                if self.grant.is_some() {
                    self.present(link, call.as_deref_mut(), input)?;
                }
                if health.heartbeat_due(self.step, now) {
                    link.send(Message::Alive)?;
                }
                if !state.stop.load(Ordering::Acquire) {
                    link.flush()?;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    fn present(
        &mut self,
        link: &mut Transport,
        call: Option<&mut Call>,
        input: &Receiver<(u32, Action)>,
    ) -> Result<(), String> {
        let grant = self.grant.as_ref().ok_or("尚未获得授权")?;
        let next = link.peer.take();
        let (presented, size) = {
            let mut d = self.state.display.lock().unwrap();
            if let Some(frame) = next {
                d.pending = Some(frame);
            }
            (d.presented, d.delivered)
        };
        if !presented {
            return Ok(());
        }
        if self.step == Step::Granted {
            if self.confirmation.is_none() {
                link.send(Message::Presented(grant.screen))?;
                // The platform may persist the peer as soon as it sees
                // Streaming, so flush the presentation before publishing it.
                link.flush()?;
                if let Some(c) = call {
                    c.presented();
                }
                if let Some(desk) = self.desk {
                    let peer = self.state.status.lock().unwrap().peer_id.clone();
                    self.confirmation = Some(desk.confirm(&peer)?);
                }
            }
            if let Some(confirmation) = &self.confirmation {
                if !confirmation.publish_if_ready(self.state)? {
                    return Ok(());
                }
            }
            let mut s = self.state.status.lock().unwrap();
            s.set(Phase::Streaming, "已连接");
            s.control_granted = grant.control;
            self.step = Step::Active;
        }
        if grant.report_size && size != self.decoded {
            if let Some((w, h)) = size {
                link.send(Message::Decoded(grant.screen, w, h))?;
            }
            self.decoded = size;
        }
        if grant.control {
            let mut motion_pending = false;
            for (epoch, action) in input.try_iter().take(64) {
                if self.state.stop.load(Ordering::Acquire) {
                    break;
                }
                if self.epoch == epoch {
                    // Wheels carry no coordinates. Flush the latest move before
                    // the reliable lane gets a chance to overtake it locally.
                    match action {
                        Action::Move(..) => motion_pending = true,
                        Action::Wheel(..) if motion_pending => {
                            link.flush()?;
                            motion_pending = false;
                        }
                        _ => {}
                    }
                    link.send(Message::Input(grant.screen, action))?;
                }
            }
        }
        Ok(())
    }
}

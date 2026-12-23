//! One serial owner for one invitation. No input or capture capability is shared
//! with Tauri commands. Dropping the session releases keys before joining capture.
use crate::{
    calls::{Call, Hub},
    clipboard::Clipboard,
    devices::Devices,
    model::{Access, Approval, Options, Phase, Shared},
    native::{Capture, Feedback, Frame, View},
    protocol::{Action, EndReason, Message},
    tools::{Bus, Command, Tools},
    transport::{Transport, ViewerLogin},
    Controller,
};
use crossbeam_channel::Receiver;
use iris_input::Input;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant, SystemTime},
};
use tauri::Manager;

const UNEXPECTED: &str = "会话消息与当前授权状态不符";
const LOST: &str = "连接已中断，按键和权限已释放。请重新邀请";
const HEARTBEAT: Duration = Duration::from_secs(1);
const GRACE: Duration = Duration::from_secs(8);

// A desktop can stop issuing damage notifications immediately. Give the
// encoder a few more chances to restore detail after a small keyframe.
struct Refresh {
    frame: Frame,
    captured: Instant,
    sent: Instant,
}

impl Refresh {
    fn next(
        slot: &mut Option<Self>,
        now: Instant,
        awaiting_ack: bool,
        decoded: Option<(i32, i32)>,
    ) -> Option<&Frame> {
        let sample = slot.as_ref()?;
        // Give a native-size frame a few refinement passes. A downscaled
        // decoder may still be waiting for MiniRTC's next upgrade window.
        let (seconds, interval_ms) = match decoded {
            Some(size) if size == (sample.frame.width, sample.frame.height) => (2, 400),
            // MiniRTC needs several samples per upgrade. Stop as soon as
            // detail returns, even if the retry budget has not expired.
            Some(_) => (24, 100),
            None => (6, 400),
        };
        if !awaiting_ack && now.duration_since(sample.captured) >= Duration::from_secs(seconds) {
            *slot = None;
            return None;
        }
        let interval = Duration::from_millis(if awaiting_ack { 140 } else { interval_ms });
        let sample = slot.as_mut()?;
        if now.duration_since(sample.sent) < interval {
            return None;
        }
        sample.sent = now;
        Some(&sample.frame)
    }
}

#[derive(PartialEq, Debug)]
enum Step {
    Connecting,
    Requested,
    Approving,
    Starting,
    Granted,
    Active,
}

impl Step {
    fn expired(&self, silent: Duration, directory_lost: impl FnOnce() -> bool) -> bool {
        silent > GRACE || (*self == Self::Active && silent >= HEARTBEAT * 3 && directory_lost())
    }

    // Approval and OS permission prompts belong to one attempt only. A
    // queued approval must never be consumed by a replacement transport.
    fn can_start_retry(&self, negotiating: bool) -> bool {
        *self == Self::Active || (*self == Self::Connecting && negotiating)
    }

    fn can_resume(&self, recovering: bool, automatic_capture: bool) -> bool {
        match self {
            Self::Active => true,
            Self::Approving => false,
            Self::Starting => recovering && automatic_capture,
            Self::Connecting | Self::Requested | Self::Granted => recovering,
        }
    }
}

#[derive(PartialEq)]
pub enum Exit {
    Finished,
    Remote(EndReason),
    Network,
}

struct Session<'a> {
    call: Option<&'a mut Call>,
    portal: bool,
    network_lost: bool,
    report_end: bool,
    bus: Bus,
    tools_enabled: bool,
    tools: Option<Tools>,
    switching: Option<(Capture, u8, Instant)>,
    first_frame: Option<Frame>,
    awaiting_screen: Option<Instant>,
    remote_end: Option<EndReason>,
    #[cfg(target_os = "macos")]
    permission: Option<Receiver<bool>>,
    input: Option<Input>,
    capture: Option<Capture>,
    clipboard: Option<Clipboard>,
    view: Option<View>,
    transport: Transport,
    options: Options,
    status: Shared,
    step: Step,
    screen: u64,
    control: bool,
    remote_mac: bool,
    share_clipboard: bool,
    clipboard_warning: &'static str,
    last_seen: Instant,
    deadline: Instant,
    refresh: Option<Refresh>,
    frames: u32,
    dimensions: (i32, i32),
    // Last decoder size received (host) or reported (viewer). Never used for input.
    decoded: Option<(i32, i32)>,
}

pub fn run(
    app: tauri::AppHandle,
    mut options: Options,
    status: Shared,
    stop: Arc<AtomicBool>,
    commands: Receiver<Approval>,
    call: Option<&mut Call>,
    login: Option<ViewerLogin>,
) -> Result<Exit, String> {
    if app.state::<Controller>().tools.paused() {
        return Err("请先关闭上次会话的系统对话框".into());
    }
    let identity = crate::vault::local_key(options.identity)?;
    if let Some(c) = call.as_ref() {
        c.check_key(identity.as_ref())?;
    }
    let portal = Capture::portal_required();
    let mut clipboard_warning = "";
    if !options.host()
        && options.clipboard
        && (portal || call.as_ref().is_some_and(|c| !c.peer_accepts_clipboard))
    {
        options.clipboard = false;
        clipboard_warning = "本次连接未开启剪贴板同步";
    }
    let local_id = identity.as_ref().map(|key| key.id());
    let transport = Transport::open(&options, status.clone(), &stop, identity, login)?;
    let now = Instant::now();
    let mut session = Session {
        call,
        portal: options.host() && portal,
        network_lost: false,
        report_end: false,
        bus: app.state::<Controller>().tools.clone(),
        tools_enabled: false,
        tools: None,
        switching: None,
        first_frame: None,
        awaiting_screen: None,
        remote_end: None,
        #[cfg(target_os = "macos")]
        permission: None,
        input: None,
        capture: None,
        clipboard: None,
        view: None,
        transport,
        options,
        status,
        step: Step::Connecting,
        screen: 0,
        control: false,
        remote_mac: false,
        share_clipboard: false,
        clipboard_warning,
        last_seen: now,
        deadline: now,
        refresh: None,
        frames: 0,
        dimensions: (0, 0),
        decoded: None,
    };
    let result = session.drive(app, &stop, commands, local_id);
    session.input.take();
    session.tools.take();
    session.switching.take();
    session.clipboard.take();
    // Wayland's input queue is part of its capture. Revoke it before any
    // network cleanup, even while the user is still in the portal picker.
    if session.portal {
        session.capture.take();
    }
    // The old peer, permissions, frames, window and event queues must all
    // be destroyed before the outer call can negotiate another round.
    if result.is_err()
        && session.call.as_ref().is_some_and(|call| {
            // macOS creates Capture only after its prompt completes.
            // A Wayland Capture can still own a pending portal picker.
            let automatic =
                call.access != Access::Ask && session.capture.is_some() && !session.portal;
            let negotiating = session.transport.checking_ice() || call.has_pending_dial();
            call.retry_open()
                && (session.step.can_start_retry(negotiating)
                    || session.step.can_resume(call.recovering(), automatic))
        })
        && !stop.load(Ordering::Acquire)
        && session.network_lost
    {
        // Teardown can block while TURN closes. Reconnect the directory in
        // parallel, but keep the next invitation behind full media teardown.
        if let Some(call) = &session.call {
            call.recheck_directory();
        }
        let mut status = session.status.lock().unwrap();
        if !session.options.host() {
            status.timing.start(Instant::now());
        }
        status.route.clear();
        status.rtt = 0;
        status.fps = 0;
        status.set(Phase::Connecting, "正在重新连接");
        status.reconnecting = true;
        return Ok(Exit::Network);
    }
    session.capture.take();
    session.view.take();
    if let Some(reason) = session.remote_end {
        if session.transport.ready() {
            session.transport.goodbye();
        }
        return Ok(Exit::Remote(reason));
    }
    let reason = if stop.load(Ordering::Acquire) && session.step == Step::Approving {
        Some(EndReason::Declined)
    } else if result.is_err() && !stop.load(Ordering::Acquire) {
        Some(EndReason::Failed)
    } else {
        None
    };
    if let Some(call) = session.call.as_mut() {
        call.end_reason = reason;
    }
    if session.transport.ready() {
        // Legacy and mobile viewers do not understand the typed end message.
        session.transport.close_with(
            session
                .report_end
                .then_some(reason.unwrap_or(EndReason::Stopped)),
        );
    }
    result.map(|()| Exit::Finished)
}

// A saved control preference cannot replace this attempt's local approval
// on Wayland. A view-only contact must never see a control-capable request.
fn automatic_approval(access: Access, portal: bool) -> Option<Approval> {
    let control = match access {
        Access::View => false,
        Access::Control if !portal => true,
        _ => return None,
    };
    Some(Approval {
        control,
        clipboard: false,
    })
}

impl Session<'_> {
    fn phase(&self, phase: Phase, text: &str) {
        self.status.lock().unwrap().set(phase, text)
    }

    fn record_stream(
        &self,
        app: &tauri::AppHandle,
        stop: &Arc<AtomicBool>,
        local: &str,
    ) -> Result<(), String> {
        let Some(peer) = self
            .transport
            .wire
            .verified_peer()
            .filter(|&id| id != local)
        else {
            return Ok(());
        };
        // Serialize with forget_peer and shutdown. An invitation can reveal
        // its peer after that peer was removed, before revoke could match it.
        let service = app.state::<Controller>();
        let current = service.current.lock().unwrap();
        let Some(run) = current.as_ref() else {
            return Ok(());
        };
        if !Arc::ptr_eq(&run.halt, stop)
            || stop.load(Ordering::Acquire)
            || run.forgotten.contains(peer)
        {
            return Ok(());
        }
        // Only the public alias may be stored. options.server is private.
        let server = self
            .status
            .lock()
            .unwrap()
            .verified_endpoint(peer)?
            .to_owned();
        let hub = app.state::<Hub>();
        if server.is_empty() || !hub.matches(local, &server) {
            return Ok(());
        }
        let devices = app.state::<Devices>();
        let allow_new = self.call.is_none() && self.options.expected_peer.is_empty();
        if devices.record_stream(peer, &server, allow_new)? {
            hub.refresh(&devices)?;
        }
        Ok(())
    }

    fn drive(
        &mut self,
        app: tauri::AppHandle,
        stop: &Arc<AtomicBool>,
        commands: Receiver<Approval>,
        mut local_id: Option<String>,
    ) -> Result<(), String> {
        // Scope the system activity guard to the currently presented stream.
        let mut sharing = None;
        let mut clipboard_at = Instant::now();
        let mut stats_at = Instant::now();
        let mut heartbeat = Instant::now();
        let mut check_at = Instant::now();
        let mut pending = Vec::new();
        let mut started = false;
        let mut probing = false;
        let mut last_tick = SystemTime::now();
        while !stop.load(Ordering::Acquire) {
            // On macOS Instant can pause during sleep. Check elapsed wall time
            // before draining callbacks so a queued click cannot survive a wake.
            let tick = SystemTime::now();
            let gap = tick.duration_since(last_tick).unwrap_or_default();
            last_tick = tick;
            if gap > Duration::from_secs(2) {
                if self.step == Step::Active || self.capture.is_some() {
                    return Err(LOST.into());
                }
                self.transport.resume()?;
            }
            let messages = self.transport.poll().inspect_err(|_| {
                self.network_lost = self.transport.interrupted();
            })?;
            pending.extend(messages);
            if let Some(call) = self.call.as_mut() {
                if !self.transport.ready() {
                    call.check_deadline(Instant::now())?;
                }
                call.publish(self.transport.take_private_invite(), self.transport.ready());
            }
            if pending.len() > 256 {
                return Err(UNEXPECTED.into());
            }
            // An explicit close in the same batch wins over a network timeout
            // or a directory request, even before the first secure stats sample.
            if let Some(reason) = pending.iter().find_map(Message::end_reason) {
                self.remote_end = Some(reason);
                return Ok(());
            }
            // Poll before honoring a directory hint: rejection, identity,
            // TLS and close events must win even if a new Dial is queued.
            if pending.is_empty()
                && self.call.as_deref_mut().is_some_and(|call| {
                    call.retry_requested(
                        // A peer may begin gathering before we do. Follow its
                        // authenticated next Dial only before media is ready.
                        self.step.can_start_retry(!self.transport.ready()),
                        self.transport.gathering_stalled(),
                    )
                })
            {
                self.network_lost = true;
                return Err(LOST.into());
            }
            if self.transport.ready() {
                let now = Instant::now();
                if !started {
                    started = true;
                    self.last_seen = now;
                    self.deadline = now + Duration::from_secs(120);
                    if !self.options.host() {
                        let check = rand::random_range(0..1_000_000u32);
                        self.status.lock().unwrap().show_check(check)?;
                        let mut request = Message::request(
                            cfg!(target_os = "macos"),
                            self.options.clipboard,
                            check,
                        );
                        if let Message::Request {
                            report_end,
                            desktop_tools,
                            ..
                        } = &mut request
                        {
                            *desktop_tools = true;
                            *report_end = true;
                        }
                        self.transport.send(request)?;
                        self.step = Step::Requested;
                    }
                }
                if self.step != Step::Active && now > self.deadline {
                    self.network_lost = self.step == Step::Granted;
                    return Err("未按时确认或收到首帧，已断开".into());
                }
                if let Some(c) = &self.capture {
                    if now >= check_at {
                        c.check()?;
                        check_at = now + Duration::from_millis(200)
                    }
                }
                // Never execute stale input after liveness expires.
                let silent = now.saturating_duration_since(self.last_seen);
                if self.step.expired(silent, || {
                    self.call
                        .as_ref()
                        .is_some_and(|call| call.directory_lost_since(self.last_seen))
                }) {
                    self.network_lost = true;
                    return Err(LOST.into());
                }
                // Revalidate a possibly stale presence socket while media still
                // has time to recover. This check alone never restarts a call.
                if self.step == Step::Active && silent >= HEARTBEAT * 2 && !probing {
                    if let Some(call) = &self.call {
                        call.recheck_directory();
                        probing = true;
                    }
                }
                for msg in pending.drain(..) {
                    if stop.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    self.last_seen = now;
                    probing = false;
                    let before = self.capture.is_some();
                    self.receive(msg, &app)?;
                    // An unattended Request can synchronously initialize the
                    // capture too. Rebase only across that transition, never on
                    // ordinary input or heartbeats (the wake guard still applies).
                    if !before && self.capture.is_some() {
                        last_tick = SystemTime::now();
                    }
                }
                if let Ok(approval) = commands.try_recv() {
                    if let Some(call) = &self.call {
                        call.check_access(&app)?;
                    }
                    if stop.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    self.approve(approval)?;
                    // Capture initialization can take time even after OS approval.
                    last_tick = SystemTime::now();
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                }
                #[cfg(target_os = "macos")]
                if let Some(prompt) = &self.permission {
                    match prompt.try_recv() {
                        Ok(true) => {
                            self.permission = None;
                            if let Some(call) = &self.call {
                                call.check_access(&app)?;
                            }
                            if stop.load(Ordering::Acquire) {
                                return Ok(());
                            }
                            self.start_capture()?;
                            last_tick = SystemTime::now();
                        }
                        Err(crossbeam_channel::TryRecvError::Empty) => {}
                        _ => return Err("请先允许屏幕录制".into()),
                    }
                }
                if self.step == Step::Active
                    && self.tools.is_some()
                    && self.tick_tools(now, stop, &app)?
                {
                    last_tick = SystemTime::now();
                }
                if self.options.host() {
                    if self.step == Step::Starting && self.capture.is_some() {
                        if let Some(call) = &self.call {
                            call.check_access(&app)?;
                        }
                    }
                    if stop.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    // Surface the stop action before any pixels can leave this
                    // machine, including while waiting for presentation feedback.
                    if self.capture.is_some() && sharing.is_none() {
                        sharing = Some(crate::native::sharing(&app, self.control));
                    }
                    if self.bus.paused() {
                        // Do not transmit a host's file picker or reuse its
                        // pending still image once the modal closes.
                        if let Some(capture) = &self.capture {
                            capture.take();
                        }
                        self.refresh = None;
                    } else {
                        self.upload(now, stop)?
                    }
                } else if !self.present(&app)? {
                    return Ok(());
                }
                // The host waits for the authenticated request. Sending Alive
                // first can race the viewer's connected callback on slow routes.
                if self.step != Step::Connecting && now >= heartbeat {
                    self.transport.send(Message::Alive)?;
                    heartbeat = now + HEARTBEAT;
                }
                if self.step == Step::Active && !self.bus.paused() && now >= clipboard_at {
                    self.poll_clipboard()?;
                    clipboard_at = now + Duration::from_millis(450);
                }
                if now.duration_since(stats_at) >= HEARTBEAT {
                    let mut s = self.status.lock().unwrap();
                    s.fps = (self.frames as f32 / now.duration_since(stats_at).as_secs_f32())
                        .round() as u32;
                    // Show what arrived instead of the original monitor size.
                    (s.width, s.height) = if self.options.host() {
                        self.decoded.unwrap_or(self.dimensions)
                    } else {
                        self.dimensions
                    };
                    self.frames = 0;
                    stats_at = now;
                }
                if stop.load(Ordering::Acquire) {
                    return Ok(());
                }
                self.transport.flush()?;
                // The viewer has presented the first frame and flushed its
                // acknowledgement, or the host has received that acknowledgement.
                if self.step == Step::Active {
                    if let Some(local) = local_id.take() {
                        if self.record_stream(&app, stop, &local).is_err() {
                            self.status.lock().unwrap().message =
                                "串流已建立，未能更新最近设备".into();
                        }
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(if self.view.is_some() {
                6
            } else {
                4
            }));
        }
        Ok(())
    }
    fn approve(&mut self, approval: Approval) -> Result<(), String> {
        if !self.options.host() || self.step != Step::Approving {
            return Err(UNEXPECTED.into());
        }
        if approval.clipboard && (self.portal || !self.share_clipboard) {
            return Err(UNEXPECTED.into());
        }
        self.step = Step::Starting;
        self.phase(
            Phase::Connecting,
            if self.portal && approval.control {
                "等待系统授权选屏和键鼠控制"
            } else if self.portal {
                "等待系统选屏"
            } else {
                "正在启动主屏幕采集"
            },
        );
        self.control = approval.control;
        self.share_clipboard &= approval.clipboard;
        #[cfg(target_os = "macos")]
        if let Some(prompt) = Capture::request_permission()? {
            self.permission = Some(prompt);
            self.deadline = Instant::now() + Duration::from_secs(100);
            self.phase(Phase::Connecting, "等待屏幕录制授权");
            return Ok(());
        }
        self.start_capture()
    }

    fn poll_clipboard(&mut self) -> Result<(), String> {
        let Some(clipboard) = &mut self.clipboard else {
            return Ok(());
        };
        let warning = match clipboard.poll() {
            Ok(None) => return Ok(()),
            Ok(Some(message)) => {
                self.transport.send(message)?;
                ""
            }
            Err(warning) => warning,
        };
        // A successful outbound copy must not erase an inbound write error.
        let mut status = self.status.lock().unwrap();
        if !warning.is_empty() || status.clipboard_warning == self.clipboard_warning {
            status.clipboard_warning = warning.into();
        }
        self.clipboard_warning = warning;
        Ok(())
    }

    fn open_clipboard(&mut self) {
        match Clipboard::new(self.call.is_some()) {
            Ok(clipboard) => self.clipboard = Some(clipboard),
            Err(_) => self.clipboard_warning = "无法访问本机剪贴板，本次连接未开启同步",
        }
    }

    fn start_capture(&mut self) -> Result<(), String> {
        if self.control && !self.portal {
            let mut input = Input::new()?;
            input.set_remote_mac(self.remote_mac);
            self.input = Some(input);
        }
        if self.share_clipboard {
            self.open_clipboard();
            // If the baseline could not be read, do not grant synchronization.
            self.share_clipboard = self.clipboard.is_some();
        }
        if self.options.text() {
            self.transport.peer.text_quality(&self.transport.remote)?
        }
        self.capture = Some(Capture::start(
            self.options.text(),
            self.portal.then_some(self.control),
        )?);
        if let (Some(capture), Some(input)) = (&self.capture, &mut self.input) {
            capture.configure_input(input)?;
        }
        // An asynchronous system picker shares the original invitation deadline.
        // Heartbeats, cancellations and permission checks continue in drive().
        if !self.portal {
            self.deadline = Instant::now() + Duration::from_secs(20);
        }
        Ok(())
    }
    fn receive(&mut self, msg: Message, app: &tauri::AppHandle) -> Result<(), String> {
        let host = self.options.host();
        match msg {
            Message::Alive => {}
            Message::Request {
                mac,
                clipboard,
                check,
                report_end,
                desktop_tools,
                ..
            } if host && self.step == Step::Connecting => {
                self.report_end = report_end;
                self.tools_enabled = desktop_tools;
                self.step = Step::Approving;
                self.remote_mac = mac;
                self.share_clipboard = clipboard && !self.portal;
                let id = self
                    .transport
                    .wire
                    .verified_peer()
                    .unwrap_or_default()
                    .to_owned();
                self.status.lock().unwrap().peer_id = id.clone();
                if let Some(call) = &self.call {
                    if id.is_empty() || id != self.options.expected_peer || check >= 1_000_000 {
                        return Err(UNEXPECTED.into());
                    }
                    call.check_access(app)?;
                    self.share_clipboard &= call.accepts_clipboard();
                    if let Some(approval) = automatic_approval(call.access, self.portal) {
                        return self.approve(approval);
                    }
                }
                {
                    let mut status = self.status.lock().unwrap();
                    status.request(self.share_clipboard, check)?;
                    status.approval_expires = Some(self.deadline);
                }
                crate::native::request_attention(app);
            }
            Message::Grant {
                control,
                clipboard,
                screen,
                report_size,
                desktop_tools,
                ..
            } if !host && self.step == Step::Requested => {
                if clipboard && !self.options.clipboard {
                    return Err(UNEXPECTED.into());
                }
                let peer = self.transport.wire.verified_peer().unwrap_or_default();
                if !self.options.expected_peer.is_empty() && peer != self.options.expected_peer {
                    return Err("设备身份不匹配".into());
                }
                self.status.lock().unwrap().peer_id = peer.to_owned();
                self.screen = screen;
                self.tools_enabled = desktop_tools;
                self.decoded = report_size.then_some((0, 0));
                self.control = control;
                self.share_clipboard = clipboard;
                if clipboard {
                    self.open_clipboard();
                } else if self.options.clipboard {
                    self.clipboard_warning = "对方未开启本次剪贴板同步";
                }
                self.view = Some(View::new(app.clone(), self.options.pixel_perfect));
                self.transport.peer.accept_frames(&self.transport.remote);
                self.step = Step::Granted;
                self.deadline = Instant::now() + Duration::from_secs(20);
                self.phase(Phase::Connecting, "对方已批准，正在等待首帧");
            }
            Message::Presented(screen)
                if host && self.step == Step::Granted && screen == self.screen =>
            {
                self.activate();
            }
            Message::Presented(screen)
                if host && self.awaiting_screen.is_some() && screen == self.screen =>
            {
                self.awaiting_screen = None;
            }
            Message::Decoded(screen, w, h)
                if host
                    && self.step == Step::Active
                    && screen == self.screen
                    && Frame::size(w, h).is_some() =>
            {
                self.decoded = Some((w, h));
            }
            // The old reliable queue and the lossy input lane may overlap a
            // monitor change. They must never affect the new monitor.
            Message::Decoded(..) if host && self.step == Step::Active && self.tools_enabled => {}
            Message::Input(screen, action) if host && self.control => {
                // Cursor packets can overtake the reliable first-presentation ACK.
                if self.step != Step::Active
                    || screen != self.screen
                    || self.awaiting_screen.is_some()
                    || self.bus.paused()
                {
                    return Ok(());
                }
                self.inject(action)?;
            }
            msg @ (Message::File(_)
            | Message::Layout { .. }
            | Message::Switch(..)
            | Message::Sound(_)
            | Message::Audio(..))
                if self.step == Step::Active =>
            {
                let tools = self.tools.as_mut().ok_or(UNEXPECTED)?;
                if let Some(screen) = tools.receive(msg, self.screen)? {
                    self.screen = screen;
                    self.awaiting_screen = Some(Instant::now());
                    self.decoded = Some((0, 0));
                    self.transport.peer.take();
                    self.view.as_ref().ok_or(UNEXPECTED)?.rearm();
                }
            }
            Message::Clipboard(text) if self.step == Step::Active && self.share_clipboard => {
                // Local clipboard failures must not interrupt the media/input
                // channel. Discard the failed write rather than overwriting a
                // later local copy. Unsolicited messages remain invalid.
                if let Some(clipboard) = &mut self.clipboard {
                    let warning = if clipboard.apply(&text).is_ok() {
                        self.clipboard_warning
                    } else {
                        "本次剪贴板同步失败"
                    };
                    self.status.lock().unwrap().clipboard_warning = warning.into();
                }
            }
            _ => return Err(UNEXPECTED.into()),
        }
        Ok(())
    }
    fn activate(&mut self) {
        self.step = Step::Active;
        if self.tools_enabled {
            self.tools = Some(Tools::open(self.bus.clone(), self.capture.as_ref()));
        }
        if let Some(call) = self.call.as_mut() {
            call.presented();
        }
        let mut status = self.status.lock().unwrap();
        if !self.options.host() {
            status.timing.presented(Instant::now());
        }
        status.reconnecting = false;
        status.set(
            Phase::Streaming,
            match (self.options.host(), self.control) {
                (true, false) if self.portal => "正在共享所选屏幕，仅观看",
                (true, true) if self.portal => "正在共享所选屏幕，对方可以使用键鼠",
                (true, true) => "正在共享主屏幕，对方可以使用键鼠",
                (true, false) => "正在共享主屏幕，对方只能观看",
                (false, true) => "已连接，可使用键鼠控制",
                (false, false) => "已连接，仅观看",
            },
        );
        status.control_granted = self.control;
        status.tools_available = self.tools_enabled;
        status.clipboard_granted = self.clipboard.is_some();
        status.clipboard_warning = self.clipboard_warning.into();
    }
    fn inject(&mut self, action: Action) -> Result<(), String> {
        #[cfg(target_os = "linux")]
        if self.portal {
            return self
                .capture
                .as_ref()
                .ok_or(UNEXPECTED)?
                .portal_input(action, self.remote_mac);
        }
        let input = self.input.as_mut().ok_or(UNEXPECTED)?;
        match action {
            Action::Release => {
                input.release_all();
                Ok(())
            }
            Action::Move(x, y) => input.motion(x, y),
            Action::Button(x, y, b, d) => input.button(x, y, b, d),
            Action::Wheel(x, y) => input.scroll(x, y),
            Action::Key(code, d) => input.key(code, d),
            Action::Text(text) => input.text(&text),
        }
    }
    fn pause_input(&mut self) -> Result<(), String> {
        if !self.control || !self.options.host() {
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        if self.portal {
            return self
                .capture
                .as_ref()
                .ok_or(UNEXPECTED)?
                .pause_portal_input();
        }
        self.input.as_mut().ok_or(UNEXPECTED)?.pause()
    }
    fn tick_tools(
        &mut self,
        now: Instant,
        stop: &AtomicBool,
        app: &tauri::AppHandle,
    ) -> Result<bool, String> {
        let mut started_capture = false;
        if self
            .awaiting_screen
            .is_some_and(|t| t.elapsed() > Duration::from_secs(20))
        {
            return Err("切换屏幕后未收到画面确认".into());
        }
        let mut tools = self.tools.take().ok_or(UNEXPECTED)?;
        while let Ok(cmd) = tools.messages().try_recv() {
            if let Command::Pause(ack) = cmd {
                let _ = ack.try_send(self.pause_input());
                continue;
            }
            if matches!(cmd, Command::AllowSwitch(false)) {
                self.switching = None;
            }
            match tools.command(cmd, self.screen) {
                Ok(Some(msg)) => self.transport.send(msg)?,
                Ok(None) => {}
                Err(e) => tools.warn(e),
            }
        }
        if self.awaiting_screen.is_none() && self.switching.is_none() && !self.bus.paused() {
            if let Some((index, id)) = tools.take_switch() {
                if self.capture.as_ref().is_some_and(|c| c.display_id() != id) {
                    started_capture = true;
                    match Capture::start_on(self.options.text(), None, id) {
                        Ok(c) => self.switching = Some((c, index, Instant::now())),
                        Err(e) => tools.warn(e),
                    }
                }
            }
        }
        if stop.load(Ordering::Acquire) {
            self.tools = Some(tools);
            return Ok(started_capture);
        }
        // Keep sending the previous approved display until a viable replacement
        // has a frame. A failed picker must never fall back to another screen.
        if let Some((next, index, since)) = self.switching.take() {
            if since.elapsed() > Duration::from_secs(8) || next.check().is_err() {
                tools.warn("无法采集所选屏幕，仍在共享原屏幕".into());
            } else if let Some(frame) = next.take() {
                if let Some(input) = &mut self.input {
                    next.configure_input(input)?;
                }
                self.transport.peer.reset_video(&self.transport.remote)?;
                self.refresh = None;
                self.decoded = None;
                self.screen = rand::random();
                self.awaiting_screen = Some(now);
                self.dimensions = (frame.width, frame.height);
                self.capture = Some(next);
                // Drop of the previous capture may block. Send the first
                // image only in upload(), after drive rechecks revocation.
                started_capture = true;
                self.first_frame = Some(frame);
                self.transport.send(tools.switched(index, self.screen))?;
                self.status.lock().unwrap().message = format!("正在共享屏幕 {}", index + 1);
            } else {
                self.switching = Some((next, index, since));
            }
        }
        if tools.tick(&mut self.transport, now)? {
            crate::native::show_tools(app, false);
        }
        self.tools = Some(tools);
        Ok(started_capture)
    }
    fn upload(&mut self, now: Instant, stop: &AtomicBool) -> Result<(), String> {
        let Some(capture) = &self.capture else {
            return Ok(());
        };
        if let Some(frame) = self.first_frame.take().or_else(|| capture.take()) {
            // Wayland checks a worker-owned atomic, without a portal round trip.
            if self.portal {
                capture.check()?;
            }
            let dims = (frame.width, frame.height);
            if self.step == Step::Starting {
                self.dimensions = dims;
                self.screen = rand::random();
                let mut grant = Message::grant(self.control, self.share_clipboard, self.screen);
                if let Message::Grant { desktop_tools, .. } = &mut grant {
                    *desktop_tools = self.tools_enabled;
                }
                self.transport.send(grant)?;
                self.phase(Phase::Connecting, "正在共享屏幕，等待对方显示首帧");
                self.step = Step::Granted;
                self.deadline = now + Duration::from_secs(20);
            }
            if self.dimensions != dims {
                return Err("屏幕尺寸变化，已停止共享".into());
            }
            if stop.load(Ordering::Acquire) {
                return Ok(());
            }
            self.transport.peer.frame(&self.transport.remote, &frame)?;
            self.refresh = Some(Refresh {
                frame,
                captured: now,
                sent: now,
            });
            self.frames += 1;
        } else if let Some(frame) = Refresh::next(
            &mut self.refresh,
            now,
            self.step == Step::Granted || self.awaiting_screen.is_some(),
            self.decoded.filter(|_| self.options.text()),
        ) {
            if self.portal {
                capture.check()?;
            }
            if stop.load(Ordering::Acquire) {
                return Ok(());
            }
            self.transport.peer.frame(&self.transport.remote, frame)?;
        }
        Ok(())
    }
    fn present(&mut self, app: &tauri::AppHandle) -> Result<bool, String> {
        let Some(view) = &self.view else {
            return Ok(true);
        };
        let next = self.transport.peer.take();
        if let Some(f) = &next {
            self.frames += 1;
            self.dimensions = (f.width, f.height);
        }
        view.tick(next)?;
        let events = view.events.clone();
        for e in events.try_iter() {
            match e {
                Feedback::Close => return Ok(false),
                Feedback::Tools => crate::native::show_tools(app, true),
                Feedback::Error => return Err("无法显示远程画面".into()),
                Feedback::Presented => {
                    self.transport.send(Message::Presented(self.screen))?;
                    if self.awaiting_screen.take().is_none() {
                        self.activate();
                    }
                }
                Feedback::Input(a)
                    if self.control
                        && self.step == Step::Active
                        && self.awaiting_screen.is_none() =>
                {
                    self.transport.send(Message::Input(self.screen, a))?
                }
                _ => {}
            }
        }
        if self.step == Step::Active
            && self.awaiting_screen.is_none()
            && self.decoded.is_some_and(|last| last != self.dimensions)
        {
            let (w, h) = self.dimensions;
            self.transport.send(Message::Decoded(self.screen, w, h))?;
            self.decoded = Some(self.dimensions);
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn early_recovery_requires_both_media_silence_and_directory_loss() {
        assert!(!Step::Active.expired(HEARTBEAT * 2, || true));
        assert!(!Step::Active.expired(HEARTBEAT * 3, || false));
        assert!(Step::Active.expired(HEARTBEAT * 3, || true));
        assert!(!Step::Approving.expired(HEARTBEAT * 4, || true));
        assert!(Step::Active.expired(GRACE + Duration::from_millis(1), || false));
    }

    #[test]
    fn retry_requires_unopened_ice_or_streaming_and_never_carries_approval() {
        assert!(Step::Connecting.can_start_retry(true));
        assert!(!Step::Connecting.can_start_retry(false));
        for step in [
            Step::Requested,
            Step::Approving,
            Step::Starting,
            Step::Granted,
        ] {
            assert!(!step.can_start_retry(true));
            assert!(!step.can_start_retry(false));
        }
        assert!(Step::Active.can_start_retry(false));
        for step in [Step::Connecting, Step::Requested, Step::Granted] {
            assert!(!step.can_resume(false, false));
            assert!(step.can_resume(true, false));
        }
        for recovering in [false, true] {
            assert!(Step::Active.can_resume(recovering, false));
            assert!(!Step::Approving.can_resume(recovering, true));
            assert!(!Step::Starting.can_resume(recovering, false));
        }
        assert!(Step::Starting.can_resume(true, true));
        assert!(!Step::Starting.can_resume(false, true));
    }

    #[test]
    fn portal_control_always_requires_this_attempts_local_confirmation() {
        assert!(automatic_approval(Access::Ask, true).is_none());
        assert!(automatic_approval(Access::Control, true).is_none());
        for portal in [true, false] {
            let watch = automatic_approval(Access::View, portal).unwrap();
            assert!(!watch.control && !watch.clipboard);
        }
        let direct = automatic_approval(Access::Control, false).unwrap();
        assert!(direct.control && !direct.clipboard);
    }

    #[test]
    fn decoder_feedback_shortens_or_extends_the_bounded_retry_window() {
        let start = Instant::now();
        for (size, limit) in [((4, 4), 2), ((2, 2), 24)] {
            let mut sample = Some(Refresh {
                frame: Frame {
                    width: 4,
                    height: 4,
                    bytes: vec![128; 24].into(),
                },
                captured: start,
                sent: start,
            });
            let delay = if size == (4, 4) { 400 } else { 100 };
            let first = start + Duration::from_millis(delay);
            assert!(Refresh::next(
                &mut sample,
                first - Duration::from_millis(1),
                false,
                Some(size)
            )
            .is_none());
            assert!(Refresh::next(&mut sample, first, false, Some(size)).is_some());
            let end = start + Duration::from_secs(limit);
            assert!(
                Refresh::next(&mut sample, end - Duration::from_secs(1), false, Some(size))
                    .is_some()
            );
            assert!(Refresh::next(&mut sample, end, false, Some(size)).is_none());
            assert!(sample.is_none());
        }
    }

    #[test]
    fn still_frame_retries_slow_after_ack_and_release_the_sample() {
        let start = Instant::now();
        let mut sample = Some(Refresh {
            frame: Frame {
                width: 2,
                height: 2,
                bytes: vec![128; 6].into(),
            },
            captured: start,
            sent: start,
        });
        let mut due = |ms, pending| {
            Refresh::next(
                &mut sample,
                start + Duration::from_millis(ms),
                pending,
                None,
            )
            .is_some()
        };
        assert!(!due(139, true));
        assert!(due(140, true));
        assert!(!due(539, false));
        assert!(due(540, false));
        assert!(!due(6000, false));
        assert!(sample.is_none());
    }
}

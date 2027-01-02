//! One serial owner for one invitation. No input or capture capability is shared
//! with Tauri commands. Dropping the session releases keys before joining capture.
use crate::{
    calls::{Call, Hub},
    clipboard_worker::{Event as ClipboardEvent, Worker as ClipboardWorker},
    devices::Devices,
    model::{Access, Approval, Options, Phase, Shared},
    native::{Capture, CapturedFrame, Feedback, Frame, View},
    protocol::{Action, DesktopProfile, Detail, EndReason, Message, Permission, Shortcut},
    refresh::Refresh,
    shortcuts,
    tools::{Bus, Command, Revocations, ToolAccess, Tools},
    transport::{Transport, ViewerLogin},
    Controller,
};
use crossbeam_channel::Receiver;
use iris_input::Input;
use iris_link::detail;
use iris_session::{Health, Step, HEARTBEAT};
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

#[derive(PartialEq)]
pub enum Exit {
    Finished,
    Remote(EndReason),
    Network,
}

struct Reopening {
    output: u64,
    deadline: Instant,
    retry_at: Instant,
}

impl Reopening {
    fn new(output: u64, now: Instant) -> Self {
        Self {
            output,
            deadline: now + Duration::from_secs(10),
            retry_at: now + Duration::from_millis(250),
        }
    }

    fn check_deadline(&self, now: Instant) -> Result<(), String> {
        if now >= self.deadline {
            return Err("无法恢复原显示器，已停止共享".into());
        }
        Ok(())
    }

    fn defer(&mut self, now: Instant) {
        self.retry_at = now + Duration::from_millis(400);
    }
}

struct Session<'a> {
    call: Option<&'a mut Call>,
    incoming: Option<iris_directory::desk::Incoming>,
    introduced: bool,
    portal: bool,
    network_lost: bool,
    report_end: bool,
    session_updates: bool,
    bus: Bus,
    tools_enabled: bool,
    live_tools: Option<DesktopProfile>,
    revoked: Arc<Revocations>,
    tools: Option<Tools>,
    holding_video: bool,
    switching: Option<(Capture, u8, Instant)>,
    reopening: Option<Reopening>,
    first_frame: Option<CapturedFrame>,
    awaiting_screen: Option<Instant>,
    remote_end: Option<EndReason>,
    #[cfg(target_os = "macos")]
    permission: Option<Receiver<bool>>,
    input: Option<Input>,
    capture: Option<Capture>,
    stop: Arc<AtomicBool>,
    clipboard: Option<ClipboardWorker>,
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
    deadline: Instant,
    refresh: Option<Refresh>,
    detail_source: detail::Source,
    detail_viewer: detail::Viewer,
    #[cfg(target_os = "linux")]
    repeats: crate::refresh::Repeats,
    frames: u32,
    dimensions: (i32, i32),
    // Last decoder size received (host) or reported (viewer). Never used for input.
    decoded: Option<(i32, i32)>,
}

pub struct Setup {
    pub login: Option<ViewerLogin>,
    pub introduction: Option<crate::desk::Introduction>,
    pub revoked: Arc<Revocations>,
}

pub fn run(
    app: tauri::AppHandle,
    mut options: Options,
    status: Shared,
    stop: Arc<AtomicBool>,
    commands: Receiver<Approval>,
    call: Option<&mut Call>,
    setup: Setup,
) -> Result<Exit, String> {
    if app.state::<Controller>().tools.paused() {
        return Err("请先关闭上次会话的系统对话框".into());
    }
    let introduced = setup.introduction.is_some();
    let incoming = if let Some(intro) = setup.introduction {
        intro.prepare(&mut options, &stop)?
    } else {
        None
    };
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
    let mut transport = Transport::open(&options, status.clone(), &stop, identity, setup.login)?;
    if options.text() {
        transport.wire.enable_text_tiles();
    }
    let now = Instant::now();
    let mut session = Session {
        call,
        introduced,
        incoming,
        portal: options.host() && portal,
        network_lost: false,
        report_end: false,
        session_updates: false,
        bus: app.state::<Controller>().tools.clone(),
        tools_enabled: false,
        live_tools: None,
        revoked: setup.revoked,
        tools: None,
        holding_video: false,
        switching: None,
        reopening: None,
        first_frame: None,
        awaiting_screen: None,
        remote_end: None,
        #[cfg(target_os = "macos")]
        permission: None,
        input: None,
        capture: None,
        stop: stop.clone(),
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
        deadline: now,
        refresh: None,
        detail_source: Default::default(),
        detail_viewer: Default::default(),
        #[cfg(target_os = "linux")]
        repeats: Default::default(),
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
        status.path_detail = "";
        status.rtt = -1;
        status.fps = 0;
        status.video_timing = Default::default();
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
fn automatic_approval(access: Access, portal: bool, control_revoked: bool) -> Option<Approval> {
    let control = match access {
        Access::View => false,
        Access::Control if !portal => !control_revoked,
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
        let allow_new =
            self.call.is_none() && (self.introduced || self.options.expected_peer.is_empty());
        if devices.record_stream(peer, &server, allow_new)? {
            hub.refresh(&devices)?;
        }
        if self.introduced {
            service.lobby.paired(&server, peer);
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
        let mut stats_at = Instant::now();
        let mut health = Health::new(Instant::now());
        let mut check_at = Instant::now();
        let mut pending = Vec::new();
        let mut started = false;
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
            if self.incoming.is_some() {
                if let Some(invite) = self.transport.take_private_invite() {
                    let request = self.incoming.take().ok_or(UNEXPECTED)?;
                    request.offer(invite)?;
                }
            }
            pending.extend(messages);
            if let Some(call) = self.call.as_mut() {
                if !self.transport.ready() {
                    call.check_deadline(Instant::now()).map_err(|context| {
                        format!("{context}（{}）", self.transport.timeout_reason())
                    })?;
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
                    health.received(now);
                    self.deadline = now + Duration::from_secs(120);
                    if !self.options.host() {
                        let (check, request) = self.step.request(
                            cfg!(target_os = "macos"),
                            self.options.clipboard,
                            true,
                        )?;
                        self.status.lock().unwrap().show_check(check)?;
                        self.transport.send(request)?;
                    }
                }
                if self.step != Step::Active && now > self.deadline {
                    self.network_lost = self.step == Step::Granted;
                    return Err("未按时确认或收到首帧，已断开".into());
                }
                if now >= check_at {
                    if self.check_capture(now)? {
                        // Releasing a native capture may drain a slow OS queue.
                        last_tick = SystemTime::now();
                    }
                    check_at = now + Duration::from_millis(200)
                }
                // Never execute stale input after liveness expires.
                if !health.alive(self.step, now, self.call.as_deref()) {
                    self.network_lost = true;
                    return Err(LOST.into());
                }
                self.apply_revocations(&app)?;
                for msg in pending.drain(..) {
                    if stop.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    health.received(now);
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
                        crate::calls::check_access(call, &app)?;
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
                                crate::calls::check_access(call, &app)?;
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
                    && self.tools_enabled
                    && self.tick_tools(now, stop, &app)?
                {
                    last_tick = SystemTime::now();
                }
                if self.options.host() {
                    if self.step == Step::Starting && self.capture.is_some() {
                        if let Some(call) = &self.call {
                            crate::calls::check_access(call, &app)?;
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
                    if self.holding_video {
                        // Drain once more after the guard drops. A frame queued
                        // just before the dialog closed may contain the picker.
                        self.holding_video = self.bus.paused();
                        self.first_frame = None;
                        if let Some(capture) = &self.capture {
                            capture.take();
                        }
                        self.clear_source();
                    } else {
                        self.upload(now, stop)?
                    }
                } else if !self.present(&app)? {
                    return Ok(());
                }
                // The host waits for the authenticated request. Sending Alive
                // first can race the viewer's connected callback on slow routes.
                if health.heartbeat_due(self.step, now) {
                    self.transport.send(Message::Alive)?;
                }
                if stop.load(Ordering::Acquire) {
                    return Ok(());
                }
                // Send input and heartbeats before clipboard or file data.
                self.apply_revocations(&app)?;
                self.transport.flush()?;
                if self.step == Step::Active && !self.bus.paused() {
                    self.poll_clipboard(now)?;
                }
                if now.duration_since(stats_at) >= HEARTBEAT {
                    let capture = self.capture.as_ref().map(Capture::timing);
                    let present = self.view.as_ref().map(View::timing);
                    let mut s = self.status.lock().unwrap();
                    s.video_timing.capture = capture.unwrap_or_default();
                    s.video_timing.present = present.unwrap_or_default();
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
                if self.step == Step::Active && self.tools_enabled {
                    if let Some(tools) = &mut self.tools {
                        tools.queue_file(&mut self.transport, Instant::now())?;
                    }
                    if self.detail_source.pending() {
                        self.queue_detail(stop)?;
                    }
                }
                self.apply_revocations(&app)?;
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
            // Keep capture and window polling bounded while idle. Activity
            // restarts the loop at the stop, sleep and authorization guards.
            let viewer = self.view.as_ref().filter(|_| self.transport.ready());
            let timeout = Duration::from_millis(if viewer.is_some() { 6 } else { 4 });
            self.transport
                .peer
                .wait_for_activity(viewer.map(|v| &v.events), timeout);
        }
        Ok(())
    }
    fn approve(&mut self, approval: Approval) -> Result<(), String> {
        if !self.options.host() || self.step != Step::Approving {
            return Err(UNEXPECTED.into());
        }
        if (approval.control && self.revoked.contains(Permission::Control))
            || (approval.clipboard && (self.portal || !self.share_clipboard))
        {
            return Err(UNEXPECTED.into());
        }
        self.step = Step::Starting;
        if self.session_updates {
            self.transport.send(Message::PreparingScreen)?;
            self.transport.flush()?;
        }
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

    fn poll_clipboard(&mut self, now: Instant) -> Result<(), String> {
        let Some(clipboard) = &mut self.clipboard else {
            return Ok(());
        };
        let warning = match clipboard.tick(now) {
            None | Some(ClipboardEvent::Read(Ok(None))) => return Ok(()),
            Some(ClipboardEvent::Read(Ok(Some(message)))) => {
                if !self.revoked.contains(Permission::Clipboard)
                    && !self.stop.load(Ordering::Acquire)
                {
                    self.transport.send(message)?;
                }
                ""
            }
            Some(ClipboardEvent::Read(Err(warning))) => warning,
            Some(ClipboardEvent::Unavailable) => {
                // Continue consuming already negotiated clipboard packets
                // without treating a local worker failure as a protocol error.
                self.clipboard.take();
                let mut status = self.status.lock().unwrap();
                status.clipboard_granted = false;
                status.clipboard_warning = "剪贴板同步已停止，重新连接后可再试".into();
                return Ok(());
            }
            Some(ClipboardEvent::Expired) => {
                self.status.lock().unwrap().clipboard_warning = "剪贴板同步超时，请重新复制".into();
                return Ok(());
            }
            Some(ClipboardEvent::Applied(success)) => {
                let warning = if success {
                    self.clipboard_warning
                } else {
                    "本次剪贴板同步失败"
                };
                self.status.lock().unwrap().clipboard_warning = warning.into();
                return Ok(());
            }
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
        self.clipboard = ClipboardWorker::open(
            self.call.is_some(),
            self.bus.clone(),
            self.stop.clone(),
            self.revoked.clone(),
        );
        if self.clipboard.is_none() {
            self.clipboard_warning = "无法访问本机剪贴板，本次连接未开启同步";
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
                session_updates,
                desktop_tools,
                live_tools,
                ..
            } if host && self.step == Step::Connecting => {
                self.report_end = report_end;
                self.session_updates = session_updates;
                self.tools_enabled = desktop_tools;
                self.live_tools =
                    (desktop_tools && live_tools).then_some(DesktopProfile::RevokeOnly);
                self.step = Step::Approving;
                self.remote_mac = mac;
                self.share_clipboard =
                    clipboard && !self.portal && !self.revoked.contains(Permission::Clipboard);
                let control_revoked = self.revoked.contains(Permission::Control);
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
                    crate::calls::check_access(call, app)?;
                    self.share_clipboard &= call.accepts_clipboard();
                    if let Some(approval) =
                        automatic_approval(call.access, self.portal, control_revoked)
                    {
                        return self.approve(approval);
                    }
                }
                {
                    let mut status = self.status.lock().unwrap();
                    status.request(self.share_clipboard, check)?;
                    status.control_locked = control_revoked;
                    status.approval_expires = Some(self.deadline);
                }
                crate::native::request_attention(app);
            }
            grant @ Message::Grant { .. } if !host => {
                let peer = self.transport.wire.verified_peer().unwrap_or_default();
                let grant = self.step.grant(
                    grant,
                    &self.options.expected_peer,
                    peer,
                    self.options.clipboard,
                    true,
                )?;
                self.status.lock().unwrap().peer_id = peer.to_owned();
                self.screen = grant.screen;
                self.tools_enabled = grant.desktop_tools;
                self.live_tools = grant.live_tools;
                self.decoded = grant.report_size.then_some((0, 0));
                self.control = grant.control;
                self.share_clipboard = grant.clipboard;
                if grant.clipboard {
                    self.open_clipboard();
                } else if self.options.clipboard {
                    self.clipboard_warning = "对方未开启本次剪贴板同步";
                }
                self.view = Some(View::new(app.clone(), self.options.pixel_perfect));
                self.transport.peer.accept_frames(&self.transport.remote);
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
            Message::Detail(msg) if self.step == Step::Active => {
                // Old bulk packets can race a reliable screen switch.
                if msg.screen() == self.screen && self.awaiting_screen.is_none() {
                    let now = Instant::now();
                    if let Detail::Pull { screen, sample } = msg {
                        self.detail_source.pull(screen, sample);
                    } else if let Some(relay) = self
                        .detail_path(now)
                        .filter(|_| !self.transport.wire.congested())
                    {
                        if let Some(reply) = self.detail_viewer.receive(msg, now, relay) {
                            self.transport.send(Message::Detail(reply))?;
                        }
                    }
                }
            }
            Message::Revoke(permission)
                if !host && self.step == Step::Active && self.live_tools.is_some() =>
            {
                self.revoke(permission, app)?;
            }
            // Revocation crosses input and clipboard packets already in
            // flight, including from a legacy viewer. Keep streaming.
            Message::Input(..) | Message::Shortcut(..)
                if host && self.revoked.contains(Permission::Control) => {}
            Message::Clipboard(_) if host && self.revoked.contains(Permission::Clipboard) => {}
            Message::Input(screen, action) if host && self.control => {
                // Cursor packets can overtake the reliable first-presentation ACK.
                if self.can_inject(screen) {
                    self.inject(action)?;
                }
            }
            Message::Shortcut(screen, id) if host && self.control && self.live_tools.is_some() => {
                if self.can_inject(screen) && self.switching.is_none() {
                    if let Err(error) = self.shortcut(id) {
                        // A failed chord need not stop viewing. Only continue
                        // after confirming release and the live desktop. Keep
                        // platform diagnostics on the host.
                        self.pause_input()?;
                        self.capture.as_ref().ok_or(UNEXPECTED)?.check()?;
                        self.tools.as_mut().ok_or(UNEXPECTED)?.warn(error);
                    }
                }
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
                    tools.shortcut_screen(None);
                    self.screen = screen;
                    self.awaiting_screen = Some(Instant::now());
                    self.decoded = Some((0, 0));
                    self.transport.peer.take();
                    self.detail_viewer = Default::default();
                    self.view.as_ref().ok_or(UNEXPECTED)?.rearm();
                }
            }
            Message::Clipboard(text) if self.step == Step::Active && self.share_clipboard => {
                if let Some(clipboard) = &mut self.clipboard {
                    clipboard.apply(text);
                }
            }
            _ => return Err(UNEXPECTED.into()),
        }
        Ok(())
    }
    fn activate(&mut self) {
        self.step = Step::Active;
        // Legacy and mobile viewers can never require the host to keep
        // sharing input. The local-only endpoint accepts no peer tools.
        if self.tools_enabled || (self.options.host() && (self.control || self.share_clipboard)) {
            let access = if self.options.host() {
                ToolAccess::Host {
                    control: self.control,
                    clipboard: self.share_clipboard,
                    permissions_only: !self.tools_enabled,
                }
            } else {
                ToolAccess::Viewer {
                    profile: self.live_tools,
                    screen: self.screen,
                }
            };
            self.tools = Some(Tools::open(
                self.bus.clone(),
                self.capture.as_ref(),
                access,
                self.revoked.clone(),
            ));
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
        status.tools_available = self.tools.is_some();
        status.clipboard_granted = self.clipboard.is_some();
        status.clipboard_warning = self.clipboard_warning.into();
    }
    fn apply_revocations(&mut self, app: &tauri::AppHandle) -> Result<(), String> {
        if self.options.host() && self.step == Step::Active {
            #[cfg(target_os = "linux")]
            if self.control
                && self.portal
                && self
                    .capture
                    .as_ref()
                    .is_some_and(Capture::portal_input_blocked)
            {
                self.revoked.deny(Permission::Control);
                self.revoke(Permission::Control, app)?;
                self.status.lock().unwrap().message = "系统输入处理超时，已切换为仅观看".into();
            }
            if self.control && self.revoked.contains(Permission::Control) {
                self.revoke(Permission::Control, app)?;
            }
            if self.share_clipboard && self.revoked.contains(Permission::Clipboard) {
                self.revoke(Permission::Clipboard, app)?;
            }
        }
        Ok(())
    }

    fn revoke(&mut self, permission: Permission, app: &tauri::AppHandle) -> Result<(), String> {
        let host = self.options.host();
        match permission {
            Permission::Control if self.control => {
                if host {
                    // Confirm release before discarding the injector. The portal
                    // drains its own queue and keeps only the video stream in use.
                    self.pause_input()?;
                    self.input.take();
                    crate::desktop::revoke_control(app);
                }
                self.control = false;
                self.live_tools = self.live_tools.map(|_| DesktopProfile::RevokeOnly);
                let mut status = self.status.lock().unwrap();
                status.control_granted = false;
                if status.phase == Phase::Streaming {
                    status.message = if host {
                        "正在共享屏幕，对方只能观看"
                    } else {
                        "已连接，仅观看"
                    }
                    .into();
                }
            }
            Permission::Clipboard if self.share_clipboard => {
                self.share_clipboard = false;
                self.clipboard.take();
                self.clipboard_warning = "";
                let mut status = self.status.lock().unwrap();
                status.clipboard_granted = false;
                status.clipboard_warning.clear();
            }
            _ => return Ok(()),
        }
        self.tools.as_mut().ok_or(UNEXPECTED)?.revoked(permission);
        if !self.tools_enabled && !self.control && !self.share_clipboard {
            self.tools.take();
            self.status.lock().unwrap().tools_available = false;
        }
        self.transport.wire.discard(permission);
        if host && (self.live_tools.is_some() || self.session_updates) {
            self.transport.send(Message::Revoke(permission))?;
        }
        Ok(())
    }

    fn input_ready(&self) -> bool {
        self.control
            && self.step == Step::Active
            && self.awaiting_screen.is_none()
            && self.reopening.is_none()
            && !self.revoked.contains(Permission::Control)
    }

    fn can_inject(&self, screen: u64) -> bool {
        self.input_ready() && self.screen == screen && !self.holding_video && !self.bus.paused()
    }

    fn shortcut(&mut self, id: Shortcut) -> Result<(), String> {
        let Some(binding) = shortcuts::bindings(self.live_tools)
            .iter()
            .find(|b| b.id == id)
        else {
            return Ok(());
        };
        #[cfg(target_os = "linux")]
        if self.portal {
            let capture = self.capture.as_ref().ok_or(UNEXPECTED)?;
            return binding.portal(|action| capture.portal_input(action, false));
        }
        self.input
            .as_mut()
            .ok_or(UNEXPECTED)?
            .shortcut(binding.codes)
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
            Action::Text(text) => {
                if !input.text(&text)? {
                    if let Some(tools) = self.tools.as_mut() {
                        tools.warn("此电脑不支持输入该字符，未发送这段文字".into());
                    }
                }
                Ok(())
            }
        }
    }
    fn prepare_dialog(&mut self) -> Result<(), String> {
        if !self.options.host() {
            return Ok(());
        }
        // A switch owns the first image through presentation. A pending
        // dialog request alone must not discard that image or block retries.
        if self.switching.is_some() || self.awaiting_screen.is_some() || self.reopening.is_some() {
            return Err("正在切换屏幕，请稍后重试".into());
        }
        self.pause_input()?;
        self.holding_video = true;
        Ok(())
    }
    fn pause_input(&mut self) -> Result<(), String> {
        if !self.control {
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
    fn check_capture(&mut self, now: Instant) -> Result<bool, String> {
        let Some(capture) = &self.capture else {
            return Ok(false);
        };
        if !capture.layout_changed()? {
            return Ok(false);
        }
        // Older clients cannot acknowledge an input coordinate change. Portal
        // ownership is never transferable to a new capture or desktop.
        let output = capture.output_id();
        if self.portal
            || output == 0
            || !self.tools_enabled
            || self.tools.is_none()
            || self.awaiting_screen.is_some()
        {
            return Err("显示器布局已变化，请重新连接并选择屏幕".into());
        }
        self.pause_input()?;
        self.reopening = Some(Reopening::new(output, now));
        self.switching = None;
        self.clear_source();
        self.decoded = None;
        self.first_frame = None;
        self.capture = None; // DXGI requires releasing the old duplication first.
        let revoke = self
            .tools
            .as_mut()
            .ok_or(UNEXPECTED)?
            .suspend_displays(self.screen);
        self.transport.send(revoke)?;
        Ok(true)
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
        if let Some(capture) = &self.capture {
            if let Some(layout) = tools.poll_displays(capture, self.screen, now) {
                self.switching = None;
                self.transport.send(layout)?;
            }
        }
        while let Some(cmd) = tools.next_command() {
            if matches!(cmd, Command::Shortcut(..)) && !self.input_ready() {
                tools.warn("当前无法发送快捷键".into());
                continue;
            }
            if let Command::Pause(ack) = cmd {
                let _ = ack.try_send(self.prepare_dialog());
                continue;
            }
            if matches!(cmd, Command::AllowSwitch(false)) && self.reopening.is_none() {
                self.switching = None;
            }
            match tools.command(cmd, self.screen) {
                Ok(Some(msg)) => self.transport.send(msg)?,
                Ok(None) => {}
                Err(e) => tools.warn(e),
            }
        }
        if let Some(reopen) = self.reopening.as_mut() {
            // Let a mode set coalesce without sleeping through stop, health
            // or authorization checks. Never fall back to the new primary.
            reopen.check_deadline(now)?;
            if self.switching.is_none()
                && now >= reopen.retry_at
                && !self.bus.paused()
                && !self.holding_video
                && !stop.load(Ordering::Acquire)
            {
                if let Some(next) = Capture::reopen(self.options.text(), reopen.output)? {
                    // An intermediate mode may disappear between enumeration
                    // and the first valid frame. Denials propagate immediately.
                    if !next.layout_changed()? {
                        if let Some(index) = tools.restored_display(&next) {
                            self.switching = Some((next, index, Instant::now()));
                        }
                    }
                }
                reopen.defer(Instant::now());
                reopen.check_deadline(Instant::now())?;
                started_capture = true;
            }
        } else if self.awaiting_screen.is_none()
            && self.switching.is_none()
            && !self.holding_video
            && !self.bus.paused()
        {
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
            let invalid = if self.reopening.is_some() {
                next.layout_changed()?
            } else {
                next.check().is_err()
            };
            if invalid || since.elapsed() > Duration::from_secs(8) {
                if let Some(reopen) = &mut self.reopening {
                    reopen.defer(Instant::now());
                    self.transport.send(tools.suspend_displays(self.screen))?;
                    started_capture = true;
                } else {
                    tools.warn("无法采集所选屏幕，仍在共享原屏幕".into());
                }
            } else if let Some(frame) = next.take() {
                self.reopening = None;
                if let Some(input) = &mut self.input {
                    next.configure_input(input)?;
                }
                self.transport.peer.reset_video(&self.transport.remote)?;
                self.clear_source();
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
    fn clear_source(&mut self) {
        self.refresh = None;
        self.detail_source = Default::default();
        #[cfg(target_os = "linux")]
        {
            self.repeats = Default::default();
        }
    }

    fn detail_paused(&self) -> bool {
        self.bus.paused()
            || self.holding_video
            || self.switching.is_some()
            || self.reopening.is_some()
            || self.awaiting_screen.is_some()
    }

    fn detail_path(&self, now: Instant) -> Option<bool> {
        if self.detail_paused() || self.tools.as_ref().is_some_and(Tools::transferring) {
            return None;
        }
        self.transport.text_relay(now)
    }

    // Lower priority than video, input, heartbeats and real file chunks.
    fn queue_detail(&mut self, stop: &AtomicBool) -> Result<(), String> {
        let now = Instant::now();
        if self.decoded != Some(self.dimensions) || self.detail_paused() {
            self.detail_source.cancel();
            return Ok(());
        }
        let path = self
            .detail_path(now)
            .filter(|_| self.transport.wire.file_ready());
        if let Some((msg, expires)) = self.detail_source.poll(now, path) {
            self.capture.as_ref().ok_or(UNEXPECTED)?.check()?;
            let checked = Instant::now();
            if checked < expires
                && !stop.load(Ordering::Acquire)
                && self.detail_path(checked) == path
            {
                self.transport.send(Message::Detail(msg))?;
            } else {
                self.detail_source.cancel();
            }
        }
        Ok(())
    }

    fn upload(&mut self, now: Instant, stop: &AtomicBool) -> Result<(), String> {
        let Some(capture) = &self.capture else {
            return Ok(());
        };
        let frame = self.first_frame.take().or_else(|| capture.take());
        #[cfg(target_os = "linux")]
        let frame = if self.step == Step::Active
            && self.awaiting_screen.is_none()
            && self.transport.wire.text_tiles()
            && self
                .repeats
                .duplicate(frame.as_ref().and_then(CapturedFrame::as_cpu), now)
        {
            None
        } else {
            frame
        };
        if let Some(frame) = frame {
            self.detail_source.cancel();
            // Wayland checks a worker-owned atomic, without a portal round trip.
            if self.portal {
                capture.check()?;
            }
            let dims = (frame.width, frame.height);
            if self.step == Step::Starting {
                self.dimensions = dims;
                self.screen = rand::random();
                let mut grant = Message::grant(self.control, self.share_clipboard, self.screen);
                if let Message::Grant {
                    desktop_tools,
                    live_tools,
                    ..
                } = &mut grant
                {
                    *desktop_tools = self.tools_enabled;
                    self.live_tools = self
                        .live_tools
                        .map(|_| shortcuts::local_profile(self.control));
                    *live_tools = self.live_tools;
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
            self.transport
                .peer
                .captured_frame(&self.transport.remote, &frame)?;
            self.refresh = Some(Refresh::new(frame, now));
            self.frames += 1;
            return Ok(());
        }
        let awaiting = self.step == Step::Granted || self.awaiting_screen.is_some();
        if self.step == Step::Active && !awaiting && self.transport.wire.text_tiles() {
            if let Some((frame, expires)) = Refresh::settled(&mut self.refresh, now, self.decoded) {
                if self.detail_path(now).is_some() {
                    capture.check()?;
                    if !stop.load(Ordering::Acquire) {
                        self.detail_source
                            .begin(self.screen, frame, Instant::now(), expires);
                    }
                }
                return Ok(());
            }
        }
        if let Some(frame) = Refresh::next(
            &mut self.refresh,
            now,
            awaiting,
            self.decoded.filter(|_| self.options.text()),
        ) {
            if self.portal {
                capture.check()?;
            }
            if stop.load(Ordering::Acquire) {
                return Ok(());
            }
            self.transport
                .peer
                .captured_frame(&self.transport.remote, frame)?;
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
        let next = if self.transport.wire.text_tiles() {
            self.detail_viewer.present(next, Instant::now())
        } else {
            next
        };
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
                    } else if let Some(tools) = &mut self.tools {
                        tools.shortcut_screen(Some(self.screen));
                    }
                }
                Feedback::Input(a) if self.input_ready() => {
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
    fn display_retries_keep_one_absolute_deadline() {
        let now = Instant::now();
        let mut pending = Reopening::new(91, now);
        assert_eq!(pending.retry_at, now + Duration::from_millis(250));
        pending.defer(now + Duration::from_millis(9900));
        assert!(pending
            .check_deadline(now + Duration::from_millis(9999))
            .is_ok());
        assert!(pending
            .check_deadline(now + Duration::from_secs(10))
            .is_err());
        assert_eq!(pending.output, 91);
    }

    #[test]
    fn portal_control_always_requires_this_attempts_local_confirmation() {
        assert!(automatic_approval(Access::Ask, true, false).is_none());
        assert!(automatic_approval(Access::Control, true, false).is_none());
        for portal in [true, false] {
            let watch = automatic_approval(Access::View, portal, false).unwrap();
            assert!(!watch.control && !watch.clipboard);
        }
        let direct = automatic_approval(Access::Control, false, false).unwrap();
        assert!(direct.control && !direct.clipboard);
    }

    #[test]
    fn recovery_cannot_restore_revoked_control_from_saved_access() {
        let watch = automatic_approval(Access::Control, false, true).unwrap();
        assert!(!watch.control && !watch.clipboard);
        assert!(automatic_approval(Access::Control, true, true).is_none());
        assert!(automatic_approval(Access::Ask, false, true).is_none());
    }
}

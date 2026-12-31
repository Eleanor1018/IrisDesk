//! One mailbox per authenticated transport. OS dialogs hold only the endpoint
//! of the session they started in, never a pointer to a replacement session.
use crate::{
    native::{audio, Capture},
    protocol::{Message, Monitor},
    transfer::{FileStatus, Files},
    transport::Transport,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use crossbeam_channel::{bounded, Receiver, Sender};
use serde::Serialize;
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

const STALE: &str = "会话已变更，请重新操作";
const WRONG: &str = "当前会话未授权此操作";

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub token: String,
    pub host: bool,
    pub file: Option<FileStatus>,
    audio: bool,
    muted: bool,
    allow_switch: bool,
    displays: Vec<Monitor>,
    selected: u8,
    warning: String,
}

#[derive(Clone)]
pub struct Endpoint {
    pub state: Snapshot,
    tx: Sender<Command>,
}

pub enum Command {
    Pause(Sender<Result<(), String>>),
    Send(PathBuf),
    Accept(u64, PathBuf),
    Cancel(u64),
    Audio(bool),
    Muted(bool),
    AllowSwitch(bool),
    Display(u8),
}

impl Endpoint {
    pub fn send(&self, cmd: Command) -> Result<(), String> {
        self.tx.try_send(cmd).map_err(|_| STALE.into())
    }
}

#[derive(Clone, Default)]
pub struct Bus {
    current: Arc<Mutex<Option<Endpoint>>>,
    dialog: Arc<AtomicBool>,
}

pub struct DialogGuard(Arc<AtomicBool>);
impl Drop for DialogGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Bus {
    pub fn snapshot(&self) -> Option<Snapshot> {
        self.current
            .lock()
            .unwrap()
            .as_ref()
            .map(|e| e.state.clone())
    }
    pub fn endpoint(&self, token: &str) -> Result<Endpoint, String> {
        self.current
            .lock()
            .unwrap()
            .as_ref()
            .filter(|e| e.state.token == token)
            .cloned()
            .ok_or_else(|| STALE.into())
    }
    pub fn paused(&self) -> bool {
        self.dialog.load(Ordering::Acquire)
    }

    // Stop injected input and wait for the session owner to release held
    // keys *before* showing an OS prompt. Keep the gate across reconnects.
    pub fn pause(&self, endpoint: &Endpoint) -> Result<DialogGuard, String> {
        self.dialog
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| "请先完成当前确认")?;
        let guard = DialogGuard(self.dialog.clone());
        let (tx, rx) = bounded(1);
        endpoint.send(Command::Pause(tx))?;
        rx.recv_timeout(Duration::from_secs(2))
            .map_err(|_| STALE)??;
        Ok(guard)
    }
}

pub struct Tools {
    bus: Bus,
    rx: Receiver<Command>,
    state: Snapshot,
    files: Files,
    audio_id: Option<u64>,
    sender: Option<audio::Sender>,
    player: Option<audio::Player>,
    ids: Vec<u64>,
    switch: Option<u8>,
    publish_at: Instant,
    next_file: Instant,
    notify_after: Instant,
}

impl Drop for Tools {
    fn drop(&mut self) {
        let mut slot = self.bus.current.lock().unwrap();
        if slot
            .as_ref()
            .is_some_and(|ep| ep.state.token == self.state.token)
        {
            slot.take();
        }
    }
}

impl Tools {
    pub fn open(bus: Bus, capture: Option<&Capture>) -> Self {
        let (tx, rx) = bounded(8);
        let mut state = Snapshot {
            token: format!("{:032x}", rand::random::<u128>()),
            host: capture.is_some(),
            ..Default::default()
        };
        let mut ids = Vec::new();
        if let Some(source) = capture.filter(|c| c.display_id() != 0) {
            let list = Capture::displays();
            if let Some(pos) = list.iter().position(|d| d.id == source.display_id()) {
                state.selected = pos as u8;
                for d in list {
                    ids.push(d.id);
                    state.displays.push(Monitor {
                        width: d.width,
                        height: d.height,
                        primary: d.primary,
                    });
                }
            }
        }
        *bus.current.lock().unwrap() = Some(Endpoint {
            state: state.clone(),
            tx,
        });
        Self {
            bus,
            rx,
            state,
            files: Files::default(),
            audio_id: None,
            sender: None,
            player: None,
            ids,
            switch: None,
            publish_at: Instant::now(),
            next_file: Instant::now(),
            notify_after: Instant::now(),
        }
    }

    fn layout(&self, screen: u64) -> Message {
        // A revoked grant publishes an empty list. Never disclose monitor
        // metadata while switching is off, even for a host-initiated switch.
        let (displays, selected) = if self.state.allow_switch {
            (self.state.displays.clone(), self.state.selected)
        } else {
            (Vec::new(), 0)
        };
        Message::Layout {
            screen,
            displays,
            selected,
        }
    }

    pub fn switched(&mut self, index: u8, screen: u64) -> Message {
        self.state.selected = index;
        self.state.warning.clear();
        self.layout(screen)
    }

    pub fn warn(&mut self, error: String) {
        self.state.warning = error;
    }

    pub fn transferring(&self) -> bool {
        self.files
            .snapshot()
            .is_some_and(|file| file.phase == "transferring")
    }

    pub fn take_switch(&mut self) -> Option<(u8, u64)> {
        let index = self.switch.take()?;
        Some((index, *self.ids.get(index as usize)?))
    }

    pub fn messages(&self) -> &Receiver<Command> {
        &self.rx
    }

    pub fn command(&mut self, cmd: Command, screen: u64) -> Result<Option<Message>, String> {
        self.state.warning.clear();
        let mut message = None;
        match cmd {
            Command::Send(path) => self.files.start(path)?,
            Command::Accept(id, path) => self.files.accept(id, path)?,
            Command::Cancel(id) => self.files.cancel(id)?,
            Command::Audio(on) if self.state.host => {
                if self.state.audio != on {
                    self.sender = on.then(audio::Sender::new).transpose()?;
                    self.audio_id = on.then(rand::random);
                    self.state.audio = on;
                    message = Some(Message::Sound(self.audio_id));
                }
            }
            Command::Muted(on) if !self.state.host && self.state.audio => {
                self.state.muted = on;
                self.player = None;
            }
            Command::AllowSwitch(on) if self.state.host && self.ids.len() > 1 => {
                self.state.allow_switch = on;
                if !on {
                    self.switch = None;
                }
                message = Some(self.layout(screen));
            }
            Command::Display(index) if (index as usize) < self.state.displays.len() => {
                if self.state.host {
                    self.switch = Some(index);
                } else if self.state.allow_switch {
                    message = Some(Message::Switch(screen, index));
                }
            }
            _ => return Err(WRONG.into()),
        }
        Ok(message)
    }

    // Return the new display generation only for an actual screen change.
    pub fn receive(&mut self, msg: Message, current: u64) -> Result<Option<u64>, String> {
        match msg {
            Message::File(packet) => self.files.receive(packet),
            Message::Switch(screen, index) if self.state.host => {
                if self.state.allow_switch && current == screen && (index as usize) < self.ids.len()
                {
                    self.switch = Some(index);
                }
            }
            Message::Layout {
                screen,
                displays,
                selected,
            } if !self.state.host => {
                if displays.len() > 32
                    || selected as usize >= displays.len().max(1)
                    || displays.iter().any(|d| {
                        d.width == 0 || d.height == 0 || d.width > 65536 || d.height > 65536
                    })
                {
                    return Err(WRONG.into());
                }
                self.state.allow_switch = displays.len() > 1;
                self.state.displays = displays;
                self.state.selected = selected;
                return Ok((current != screen).then_some(screen));
            }
            Message::Sound(id) if !self.state.host => {
                self.player = None;
                self.audio_id = id;
                self.state.audio = id.is_some();
                self.state.warning.clear();
            }
            Message::Audio(id, data) if !self.state.host => {
                if self.audio_id == Some(id) && !self.state.muted {
                    if let Err(error) = self.play(&data) {
                        self.state.muted = true;
                        self.player = None;
                        self.warn(error);
                    }
                }
            }
            _ => return Err(WRONG.into()),
        }
        Ok(None)
    }

    fn play(&mut self, data: &str) -> Result<(), String> {
        let packet = URL_SAFE_NO_PAD.decode(data).map_err(|_| "声音数据无效")?;
        if packet.is_empty() || packet.len() > 512 {
            return Err("声音数据无效".into());
        }
        if self.player.is_none() {
            self.player = Some(audio::Player::new()?);
        }
        self.player.as_mut().unwrap().push(&packet)
    }

    // Preserve the former polling ceiling even when input wakes the session
    // more frequently. Never consume a second chunk behind a blocked send.
    pub fn queue_file(&mut self, transport: &mut Transport, now: Instant) -> Result<(), String> {
        if now >= self.next_file && transport.wire.file_ready() {
            if let Some(packet) = self.files.poll() {
                transport.send(Message::File(packet))?;
                self.next_file = now + Duration::from_millis(if self.state.host { 4 } else { 6 });
            }
        }
        Ok(())
    }

    pub fn tick(&mut self, transport: &mut Transport, now: Instant) -> Result<bool, String> {
        let mut notify = false;
        if let (Some(sender), Some(id)) = (&mut self.sender, self.audio_id) {
            match sender.poll() {
                Ok(Some(packet)) if !transport.wire.congested() => {
                    transport.send(Message::Audio(id, URL_SAFE_NO_PAD.encode(packet)))?
                }
                Ok(_) => {}
                Err(error) => {
                    self.warn(error);
                    self.sender = None;
                    self.audio_id = None;
                    self.state.audio = false;
                    transport.send(Message::Sound(None))?;
                }
            }
        }
        if now >= self.publish_at {
            let previous = self.state.file.as_ref().map(|file| file.id);
            self.state.file = self.files.snapshot();
            // A peer can offer a file, but cannot repeatedly steal focus.
            if now >= self.notify_after
                && self
                    .state
                    .file
                    .as_ref()
                    .is_some_and(|f| f.incoming && f.phase == "offered" && Some(f.id) != previous)
            {
                notify = true;
                self.notify_after = now + Duration::from_secs(30);
            }
            if let Some(ep) = self
                .bus
                .current
                .lock()
                .unwrap()
                .as_mut()
                .filter(|e| e.state.token == self.state.token)
            {
                ep.state = self.state.clone();
            }
            self.publish_at = now + Duration::from_millis(75);
        }
        Ok(notify)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revoking_switch_access_clears_viewer_layout_and_pending_switches() {
        let mut host = Tools::open(Bus::default(), None);
        host.state.host = true;
        host.ids = vec![100, 200];
        host.state.displays = vec![
            Monitor {
                width: 1920,
                height: 1080,
                primary: true,
            },
            Monitor {
                width: 1200,
                height: 1920,
                primary: false,
            },
        ];
        let mut viewer = Tools::open(Bus::default(), None);
        let toggle = |host: &mut Tools, flag| {
            host.command(Command::AllowSwitch(flag), 77)
                .unwrap()
                .unwrap()
        };
        assert!(viewer.command(Command::Display(1), 77).is_err());
        viewer.receive(toggle(&mut host, true), 77).unwrap();
        assert_eq!(viewer.state.displays.len(), 2);
        host.receive(Message::Switch(76, 1), 77).unwrap();
        assert!(host.take_switch().is_none());
        let request = viewer.command(Command::Display(1), 77).unwrap().unwrap();
        host.receive(request, 77).unwrap();
        assert_eq!(host.switch, Some(1));
        viewer.receive(toggle(&mut host, false), 77).unwrap();
        assert!(viewer.state.displays.is_empty());
        assert!(!viewer.state.allow_switch);
        assert!(viewer.command(Command::Display(1), 77).is_err());
        host.receive(Message::Switch(77, 1), 77).unwrap();
        assert!(host.take_switch().is_none());
    }

    #[test]
    fn prompt_failure_does_not_leave_input_frozen() {
        let bus = Bus::default();
        let tools = Tools::open(bus.clone(), None);
        let ep = bus.endpoint(&tools.state.token).unwrap();
        let rx = tools.messages().clone();
        let reply = std::thread::spawn(move || {
            let Command::Pause(ack) = rx.recv().unwrap() else {
                panic!("expected pause")
            };
            ack.send(Err("release failed".into())).unwrap();
        });
        assert_eq!(bus.pause(&ep).err().as_deref(), Some("release failed"));
        reply.join().unwrap();
        assert!(!bus.paused());
    }

    #[test]
    fn old_dialog_and_late_audio_do_not_survive_a_new_transport() {
        let bus = Bus::default();
        let mut tools = Tools::open(bus.clone(), None);
        let token = bus.snapshot().unwrap().token;
        let old = bus.endpoint(&token).unwrap();
        tools.receive(Message::Sound(Some(22)), 1).unwrap();
        tools
            .receive(Message::Audio(21, "invalid".into()), 1)
            .unwrap();
        assert!(tools.player.is_none() && !tools.state.muted);
        tools.command(Command::Muted(true), 1).unwrap();
        tools
            .receive(Message::Audio(22, "invalid".into()), 1)
            .unwrap();
        assert!(tools.player.is_none());
        assert!(tools.command(Command::Audio(true), 1).is_err());
        assert!(tools.command(Command::AllowSwitch(true), 1).is_err());
        drop(tools);
        let next = Tools::open(bus.clone(), None);
        assert!(old.send(Command::Cancel(12)).is_err());
        assert!(bus.endpoint(&token).is_err());
        assert!(!next.state.audio);
    }
}

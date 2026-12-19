//! Transport bootstrap and authenticated channel. Only this session owns the peer.
use crate::{
    direct,
    model::{Options, Phase, Shared},
    native::{Event, Peer},
    protocol::{Message, Wire},
};
use sha2::{Digest, Sha256};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const TIMEOUT: &str = "连接超时，请检查网络和防火墙后重新邀请";
const OFFLINE: &str = "网络连接中断，已撤销授权。请重新生成一次性邀请";

pub struct Transport {
    pub peer: Peer,
    pub remote: String,
    pub wire: Wire,
    link: Option<iris_lan::Link>,
    host: bool,
    status: Shared,
    target: Option<String>,
    logged_in: bool,
    connected: bool,
    secure: bool,
    deadline: Instant,
}
impl Transport {
    pub fn new(o: &Options, status: Shared, stop: &AtomicBool) -> Result<Self, String> {
        let host = o.host();
        let (link, target, key) = if o.server.is_empty() {
            let link = if host {
                let listener = iris_lan::Listener::bind(iris_lan::local_ip()?)?;
                {
                    let mut s = status.lock().unwrap();
                    s.set(Phase::Waiting, "等待局域网连接，邀请有效期 5 分钟");
                    s.invite = listener.invite();
                }
                listener.accept(stop)?
            } else {
                iris_lan::connect(&o.invite, stop)?
            };
            let key = Sha256::digest(link.session().as_bytes()).into();
            (Some(link), None, key)
        } else if host {
            (None, None, rand::random())
        } else {
            let (code, key) = Wire::split(&o.invite)?;
            (None, Some(iris_wan::target(code)?), key)
        };
        if stop.load(Ordering::Acquire) {
            return Err("已取消".into());
        }
        let peer = Peer::new(&o.server, host, o.hardware, o.text(), o.relay)?;
        {
            let mut s = status.lock().unwrap();
            s.set(Phase::Connecting, "正在建立加密连接");
            if let Some(l) = &link {
                s.peer = l.remote();
            }
        }
        if let Some(l) = &link {
            peer.direct(&l.session(), &l.local(), &l.remote(), !host)?;
        } else {
            peer.login()?
        }
        Ok(Self {
            peer,
            remote: String::new(),
            wire: Wire::new(host, key),
            link,
            host,
            status,
            target,
            logged_in: false,
            connected: false,
            secure: false,
            deadline: Instant::now() + Duration::from_secs(45),
        })
    }
    pub fn ready(&self) -> bool {
        self.connected && self.secure
    }
    pub fn send(&mut self, m: Message) -> Result<(), String> {
        self.wire.enqueue(m)
    }
    pub fn flush(&mut self) -> Result<(), String> {
        self.wire
            .flush(|bytes, fast| self.peer.send(&self.remote, bytes, fast))
    }
    fn login(&mut self, code: i32, id: &str) -> Result<(), String> {
        match code {
            1 if !self.logged_in => {
                self.logged_in = true;
                if self.host {
                    self.peer.issue(id)?
                } else {
                    self.peer.join(self.target.as_deref().ok_or(OFFLINE)?)?
                }
            }
            1 => {
                if self.ready() {
                    self.status.lock().unwrap().message = "信令已恢复，媒体连接保持加密".into()
                }
            }
            0 => {}
            4 | 7 => self.status.lock().unwrap().message = "信令重连中，正在检查媒体连接".into(),
            6 => return Err("信令服务器证书验证失败".into()),
            _ => return Err("无法连接 WSS 信令服务器".into()),
        }
        Ok(())
    }
    fn connected(&mut self, id: String) -> Result<(), String> {
        if id.is_empty()
            || id.len() > 128
            || id.contains('@')
            || (!self.remote.is_empty() && self.remote != id)
        {
            return Err("远端身份发生变化".into());
        }
        if let Some(target) = &self.target {
            if target.split('@').next() != Some(id.as_str()) {
                return Err("接入的设备与邀请不匹配".into());
            }
        }
        if !self.connected {
            self.connected = true;
            self.remote = id;
            let mut s = self.status.lock().unwrap();
            if self.link.is_none() {
                s.peer = self.remote.clone();
            }
            s.set(Phase::Connecting, "正在确认媒体加密状态");
            self.deadline = Instant::now() + Duration::from_secs(15);
        }
        Ok(())
    }
    pub fn poll(&mut self) -> Result<Vec<Message>, String> {
        if !self.peer.healthy() {
            return Err("原生事件队列溢出，已断开".into());
        }
        if !self.ready() && Instant::now() > self.deadline {
            return Err(TIMEOUT.into());
        }
        if let Some(link) = &mut self.link {
            for _ in 0..32 {
                let Some(msg) = link.poll()? else { break };
                self.peer.signal(&msg)?;
            }
        }
        let mut inbox = Vec::new();
        for _ in 0..128 {
            let Ok(event) = self.peer.events.try_recv() else {
                break;
            };
            match event {
                Event::Failed => return Err("直连协商失败".into()),
                Event::Signal(code, id) => self.login(code, &id)?,
                Event::Message(msg) if self.host && !self.connected => {
                    if let Some(invite) = self.peer.receive(&msg)? {
                        let mut s = self.status.lock().unwrap();
                        s.set(Phase::Waiting, "等待对方使用一次性邀请");
                        s.invite = self.wire.invitation(&invite);
                        self.deadline = Instant::now() + Duration::from_secs(300);
                    }
                }
                Event::Outbound(msg) => {
                    let link = self.link.as_mut().ok_or(OFFLINE)?;
                    link.send(&direct::translate(&msg, &link.session(), !self.host)?)?;
                }
                Event::Connection(1, id) => self.connected(id)?,
                Event::Connection(0 | 2, _) => {}
                Event::Connection(6..=8, _) => return Err("邀请无效或设备离线，请重新邀请".into()),
                Event::Connection(9, _) => return Err("TURN 不可用，请检查自托管中继配置".into()),
                Event::Connection(..) => return Err(OFFLINE.into()),
                Event::Stats {
                    remote,
                    relay,
                    secure,
                    rtt,
                    backend,
                } if remote == self.remote => {
                    if self.secure && !secure {
                        return Err("加密状态异常，已断开".into());
                    }
                    if secure && !self.secure {
                        self.secure = true;
                        self.status.lock().unwrap().message = "加密通道已建立，等待对方确认".into();
                    }
                    let mut s = self.status.lock().unwrap();
                    s.route = if relay { "TURN" } else { "P2P" }.into();
                    s.rtt = rtt;
                    if !backend.is_empty() {
                        s.hardware = backend
                    }
                }
                // Connected is emitted only after DTLS is ready. The first signed
                // request can precede the receiver's first network stats sample.
                Event::Data {
                    remote,
                    fast,
                    bytes,
                } if self.connected && remote == self.remote => {
                    if let Some(msg) = self.wire.read(&bytes, fast)? {
                        inbox.push(msg)
                    }
                }
                _ => {}
            }
        }
        Ok(inbox)
    }
}

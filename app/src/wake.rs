//! LAN broadcasts are always constructed on the target network. A remote
//! request names a device already configured by the owner of the helper.
use crate::{
    calls::{Hub, Route},
    Controller, Devices,
};
use iris_directory::{Hints, Letter, Note};
use iris_protocol::valid_peer_id;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{sync::Mutex, time::Duration};
use tauri::{AppHandle, Manager, State};
use wake_on_lan::MagicPacket;

const DB: &str = "无法读取唤醒配置，请检查设备是否已移除";
const MAC: &str = "请输入有效的单播 MAC 地址";
const WAIT: &str = "请稍后再唤醒这台设备";

#[derive(Default, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Config {
    pub mac: String,
    pub helper: String,
    pub allow_from: String,
}

fn parse_mac(value: &str) -> Result<[u8; 6], String> {
    let mut bytes = [0; 6];
    let value = value.trim();
    let separator = match value.len() {
        12 => None,
        17 => Some(value.as_bytes()[2]),
        _ => return Err(MAC.into()),
    };
    if !value.is_ascii() || !matches!(separator, None | Some(b':' | b'-')) {
        return Err(MAC.into());
    }
    for (i, byte) in bytes.iter_mut().enumerate() {
        let pos = i * if separator.is_some() { 3 } else { 2 };
        if pos > 0 && separator.is_some_and(|s| value.as_bytes()[pos - 1] != s) {
            return Err(MAC.into());
        }
        let pair = &value[pos..pos + 2];
        if !pair.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(MAC.into());
        }
        *byte = u8::from_str_radix(pair, 16).map_err(|_| MAC)?;
    }
    if bytes == [0; 6] || bytes[0] & 1 != 0 {
        return Err(MAC.into());
    }
    Ok(bytes)
}

impl Devices {
    fn wake_config(&self, target: &str) -> Result<Config, String> {
        self.connection()?
            .query_row(
                "SELECT coalesce(mac,''),coalesce(helper,''),coalesce(allowed,'')
        FROM peers LEFT JOIN wake_targets ON id=peer WHERE id=?1",
                [target],
                |row| {
                    Ok(Config {
                        mac: row.get(0)?,
                        helper: row.get(1)?,
                        allow_from: row.get(2)?,
                    })
                },
            )
            .map_err(|_| DB.into())
    }

    fn store_wake(&self, target: &str, c: Config) -> Result<(), String> {
        if !valid_peer_id(target) {
            return Err(DB.into());
        }
        if c == Config::default() {
            self.connection()?
                .execute("DELETE FROM wake_targets WHERE peer=?1", [target])
                .map_err(|_| DB)?;
            return Ok(());
        }
        let mac = if c.helper.is_empty() {
            parse_mac(&c.mac)?.map(|v| format!("{v:02X}")).join(":")
        } else if c.mac.is_empty() && c.allow_from.is_empty() {
            String::new()
        } else {
            return Err("请选择一种唤醒方式".into());
        };
        self.connection()?.execute("INSERT INTO wake_targets(peer,mac,helper,allowed)
        VALUES(?1,NULLIF(?2,''),NULLIF(?3,''),NULLIF(?4,''))
        ON CONFLICT(peer) DO UPDATE SET mac=excluded.mac,helper=excluded.helper,allowed=excluded.allowed",
        params![target,mac,c.helper,c.allow_from]).map_err(|_|DB)?;
        Ok(())
    }

    // Atomically check local authorization and throttle broadcasts, including
    // requests with a fresh call ID. NULL caller means a local user action.
    fn claim_wake(&self, target: &str, caller: Option<&str>) -> Result<[u8; 6], String> {
        let mac: String = self
            .connection()?
            .query_row(
                "UPDATE wake_targets SET sent=unixepoch()
        WHERE peer=?1 AND mac IS NOT NULL AND (?2 IS NULL OR allowed=?2)
        AND (sent IS NULL OR sent <= unixepoch()-10) RETURNING mac",
                params![target, caller],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| DB)?
            .ok_or(WAIT)?;
        parse_mac(&mac)
    }
}

fn broadcast(mac: [u8; 6]) -> Result<(), String> {
    MagicPacket::new(&mac)
        .send()
        .map_err(|_| "无法向本机局域网发送唤醒包".into())
}

struct Request {
    peer: String,
    id: String,
    reply: crossbeam_channel::Sender<bool>,
}

#[derive(Default)]
pub struct Pending(Mutex<Option<Request>>);

impl Pending {
    fn relay(&self, route: Route, target: String) -> Result<String, String> {
        let (reply, rx) = crossbeam_channel::bounded(1);
        let id = format!(
            "{:032x}{:032x}",
            rand::random::<u128>(),
            rand::random::<u128>()
        );
        {
            let mut slot = self.0.lock().unwrap();
            if slot.is_some() {
                return Err("正在等待代发设备回应".into());
            }
            *slot = Some(Request {
                peer: route.peer.clone(),
                id: id.clone(),
                reply,
            });
        }
        let result = if route.sender.send(
            &route.peer,
            Letter {
                call: id,
                round: 0,
                note: Note::Wake(target),
                hints: Hints::default(),
            },
        ) {
            match rx.recv_timeout(Duration::from_secs(6)) {
                Ok(true) => Ok("代发设备已发送唤醒包".into()),
                Ok(false) => Err("代发失败，请检查目标设备授权或稍后重试".into()),
                Err(_) => Err("代发设备未响应，请确认已升级并在线".into()),
            }
        } else {
            Err("未能发送代发请求".into())
        };
        self.0.lock().unwrap().take();
        result
    }
}

pub fn receive(db: &Devices, pending: &Pending, route: &Route, letter: Letter) {
    match letter.note {
        Note::WakeResult(ok) => {
            if let Some(req) = pending.0.lock().unwrap().as_ref() {
                if req.id == letter.call && req.peer == route.peer {
                    let _ = req.reply.try_send(ok);
                }
            }
        }
        Note::Wake(target) if valid_peer_id(&target) => {
            if db.claim_call(&route.peer, &letter.call) != Ok(true) {
                return;
            }
            let sent = db
                .claim_wake(&target, Some(&route.peer))
                .and_then(broadcast)
                .is_ok();
            route.sender.send(
                &route.peer,
                Letter {
                    note: Note::WakeResult(sent),
                    ..letter
                },
            );
        }
        _ => {}
    }
}

#[tauri::command]
pub fn load_wake(
    peer_id: String,
    devices: State<Devices>,
    service: State<Controller>,
) -> Result<Config, String> {
    let running = service.current.lock().unwrap();
    if running.as_ref().is_some_and(|r| !r.task.is_finished()) {
        return Err("请先结束会话再查看唤醒设置".into());
    }
    devices.wake_config(&peer_id)
}

#[tauri::command]
pub fn save_wake(
    peer_id: String,
    config: Config,
    devices: State<Devices>,
    service: State<Controller>,
) -> Result<(), String> {
    let running = service.current.lock().unwrap();
    if running.as_ref().is_some_and(|r| !r.task.is_finished()) {
        return Err("请先结束会话再设置唤醒".into());
    }
    devices.store_wake(&peer_id, config)
}

pub fn wake(app: &AppHandle, target: String) -> Result<String, String> {
    let db = app.state::<Devices>();
    let c = db.wake_config(&target)?;
    if c.helper.is_empty() {
        if c.mac.is_empty() {
            return Err("请先设置 MAC 地址".into());
        }
        broadcast(db.claim_wake(&target, None)?)?;
        Ok("已向本机局域网发送唤醒包".into())
    } else {
        let route = app.state::<Hub>().route(&c.helper)?;
        app.state::<Controller>().wake.relay(route, target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn magic_packet_only_goes_to_the_loopback_fixture() {
        use std::net::{Ipv4Addr, UdpSocket};
        let mac = parse_mac("02-01-ab-23-cd-45").unwrap();
        assert_eq!(parse_mac("0201AB23CD45").unwrap(), mac);
        for bad in [
            "00:00:00:00:00:00",
            "ff:ff:ff:ff:ff:ff",
            "01:00:5e:11:22:33",
            "aa:bb:00-00:00:00",
            "😃😃😃",
            "aa:+1:00:00:00:00",
        ] {
            assert!(parse_mac(bad).is_err());
        }
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        MagicPacket::new(&mac)
            .send_to(
                (Ipv4Addr::LOCALHOST, socket.local_addr().unwrap().port()),
                (Ipv4Addr::LOCALHOST, 0),
            )
            .unwrap();
        let mut buf = [0; 128];
        assert_eq!(socket.recv(&mut buf).unwrap(), 102);
        assert_eq!(&buf[..6], &[255; 6]);
        assert_eq!(buf[6..102], mac.repeat(16));
    }
    #[test]
    fn directory_changes_revoke_wake_grants_without_losing_local_addresses() {
        let db = Devices::open(std::path::Path::new(":memory:")).unwrap();
        let target = "a".repeat(64);
        let helper = "b".repeat(64);
        db.pin(&target, "target", "").unwrap();
        db.pin(&helper, "helper", "").unwrap();
        let old = "wss://old.example.org:443";
        db.set_directory(old).unwrap();
        let set = || {
            db.store_wake(
                &target,
                Config {
                    mac: "02:11:22:33:44:55".into(),
                    allow_from: helper.clone(),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        set();
        db.rebind_profile(&db.directory().unwrap(), "wss://new.example.org:443")
            .unwrap();
        assert!(db.wake_config(&target).unwrap().allow_from.is_empty());
        set();
        db.set_directory("").unwrap();
        let c = db.wake_config(&target).unwrap();
        assert!(c.allow_from.is_empty());
        assert_eq!(c.mac, "02:11:22:33:44:55");
    }

    #[test]
    fn relay_requires_a_saved_target_and_an_explicit_non_forwardable_grant() {
        let db = Devices::open(std::path::Path::new(":memory:")).unwrap();
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        let c = "c".repeat(64);
        for (id, name) in [(&a, "a"), (&b, "b"), (&c, "c")] {
            db.pin(id, name, "").unwrap();
        }
        db.store_wake(
            &a,
            Config {
                mac: "02:11:22:33:44:55".into(),
                allow_from: b.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(db.claim_wake(&a, Some(&c)).is_err());
        assert!(db.claim_wake(&a, Some(&b)).is_ok());
        assert!(db.claim_wake(&a, Some(&b)).is_err());
        db.store_wake(
            &c,
            Config {
                helper: b.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(db.claim_wake(&c, Some(&b)).is_err());
        db.forget_peer(&b).unwrap();
        assert_eq!(db.wake_config(&c).unwrap(), Config::default());
        assert_eq!(db.wake_config(&a).unwrap().allow_from, "");
        assert!(db
            .store_wake(
                &a,
                Config {
                    helper: a.clone(),
                    ..Default::default()
                }
            )
            .is_err());
        db.forget_peer(&a).unwrap();
        assert!(db.wake_config(&a).is_err());
    }
}

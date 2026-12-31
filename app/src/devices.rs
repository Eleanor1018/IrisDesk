//! Public endpoint shortcuts and verified device keys are separate records.
//! An entry grants no authority and cannot establish a session by itself.

use crate::model::{Access, Device, Quality, SavedPeer};
use iris_protocol::valid_peer_id;
use rusqlite::{params, Connection, OptionalExtension};
use std::{
    path::Path,
    sync::{Mutex, MutexGuard},
};

const DB_ERROR: &str = "无法访问本地地址簿";
const BAD_NAME: &str = "请输入 1 到 40 个字符的备注，不能包含凭据或共享码";
const BAD_URL: &str = "地址簿只能保存不含凭据或共享码的 WSS 地址";
// Directory::connect and Directory::watch both reject larger subscriptions.
const MAX_CONTACTS: usize = 128;

pub struct Devices(Mutex<Connection>);

/// Autostart is owned by the OS, never inferred from a saved preference.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DesktopPrefs {
    pub background: bool,
    pub notifications: bool,
    pub keep_awake: bool,
}

impl Devices {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|_| DB_ERROR)?;
        }
        let db = Connection::open(path).map_err(|_| DB_ERROR)?;
        db.execute_batch(
            "PRAGMA trusted_schema = OFF;
             PRAGMA secure_delete = ON;
             PRAGMA foreign_keys = ON;
             CREATE TABLE IF NOT EXISTS directory(
                 slot INTEGER PRIMARY KEY CHECK(slot=1), server TEXT NOT NULL
             ) STRICT;
             CREATE TABLE IF NOT EXISTS desktop_preferences (
                 slot INTEGER PRIMARY KEY CHECK(slot=1),
                 background INTEGER NOT NULL CHECK(background IN (0,1)),
                 notifications INTEGER NOT NULL CHECK(notifications IN (0,1)),
                 keep_awake INTEGER NOT NULL CHECK(keep_awake IN (0,1))
             ) STRICT;
             CREATE TABLE IF NOT EXISTS host_media (
                 slot INTEGER PRIMARY KEY CHECK(slot=1),
                 quality TEXT NOT NULL CHECK(quality IN ('text','smooth')),
                 hardware INTEGER NOT NULL CHECK(hardware IN (0,1))
             ) STRICT;
             CREATE TABLE IF NOT EXISTS direct_access(
                 peer TEXT PRIMARY KEY REFERENCES peers(id) ON DELETE CASCADE,
                 permission TEXT NOT NULL CHECK(permission IN ('view','control'))
             ) STRICT;
             CREATE TABLE IF NOT EXISTS recent_calls (
                 fingerprint BLOB PRIMARY KEY CHECK(length(fingerprint)=32),
                 received INTEGER NOT NULL
             ) STRICT;
             CREATE TABLE IF NOT EXISTS devices (
                 name TEXT PRIMARY KEY NOT NULL CHECK (length(name) BETWEEN 1 AND 40),
                 endpoint TEXT NOT NULL CHECK (length(endpoint) <= 250)
             ) STRICT;
             CREATE TABLE IF NOT EXISTS peers (
                 id TEXT PRIMARY KEY NOT NULL CHECK (length(id) = 64),
                 name TEXT NOT NULL UNIQUE COLLATE NOCASE CHECK (length(name) BETWEEN 1 AND 40),
                 endpoint TEXT NOT NULL CHECK (length(endpoint) <= 250)
             ) STRICT;
             CREATE TABLE IF NOT EXISTS wake_targets (
                 peer TEXT PRIMARY KEY REFERENCES peers(id) ON DELETE CASCADE,
                 mac TEXT,
                 helper TEXT REFERENCES peers(id) ON DELETE CASCADE,
                 allowed TEXT REFERENCES peers(id) ON DELETE SET NULL,
                 sent INTEGER,
                 CHECK((mac IS NULL) <> (helper IS NULL)),
                 CHECK(helper IS NULL OR allowed IS NULL),
                 CHECK(peer <> helper AND peer <> allowed)
             ) STRICT;
             CREATE TABLE IF NOT EXISTS peer_activity (
                 sequence INTEGER PRIMARY KEY,
                 peer TEXT NOT NULL UNIQUE REFERENCES peers(id) ON DELETE CASCADE,
                 connected INTEGER NOT NULL
             ) STRICT;",
        )
        .map_err(|_| DB_ERROR)?;
        Ok(Self(Mutex::new(db)))
    }

    pub(crate) fn connection(&self) -> Result<MutexGuard<'_, Connection>, String> {
        self.0.lock().map_err(|_| DB_ERROR.to_owned())
    }

    pub fn desktop_prefs(&self) -> Result<DesktopPrefs, String> {
        self.connection()?
            .query_row(
                "SELECT background,notifications,keep_awake FROM desktop_preferences WHERE slot=1",
                [],
                |row| {
                    Ok(DesktopPrefs {
                        background: row.get(0)?,
                        notifications: row.get(1)?,
                        keep_awake: row.get(2)?,
                    })
                },
            )
            .optional()
            .map(Option::unwrap_or_default)
            .map_err(|_| DB_ERROR.into())
    }

    pub fn set_desktop_prefs(&self, prefs: DesktopPrefs) -> Result<(), String> {
        self.connection()?
            .execute(
                "INSERT OR REPLACE INTO desktop_preferences VALUES (1,?1,?2,?3)",
                params![prefs.background, prefs.notifications, prefs.keep_awake],
            )
            .map(|_| ())
            .map_err(|_| DB_ERROR.into())
    }

    // The directory can receive calls before the webview finishes loading.
    pub fn host_media(&self) -> Result<(Quality, bool), String> {
        let row: Option<(String, bool)> = self
            .connection()?
            .query_row(
                "SELECT quality, hardware FROM host_media WHERE slot=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|_| DB_ERROR)?;
        let Some((quality, hardware)) = row else {
            return Ok((Quality::Text, true));
        };
        let quality = match quality.as_str() {
            "text" => Quality::Text,
            "smooth" => Quality::Smooth,
            _ => return Err(DB_ERROR.into()),
        };
        Ok((quality, hardware))
    }

    pub fn set_host_media(&self, quality: Quality, hardware: bool) -> Result<(), String> {
        let quality = match quality {
            Quality::Text => "text",
            Quality::Smooth => "smooth",
        };
        self.connection()?
            .execute(
                "INSERT INTO host_media(slot, quality, hardware) VALUES(1, ?1, ?2)
                 ON CONFLICT(slot) DO UPDATE SET quality=excluded.quality, hardware=excluded.hardware
                 WHERE quality<>excluded.quality OR hardware<>excluded.hardware",
                (quality, hardware),
            )
            .map_err(|_| DB_ERROR)?;
        Ok(())
    }

    pub fn list(&self) -> Result<Vec<Device>, String> {
        let db = self.connection()?;
        let mut statement = db
            .prepare("SELECT name, endpoint FROM devices ORDER BY name COLLATE NOCASE, name")
            .map_err(|_| DB_ERROR)?;
        let rows = statement
            .query_map([], |row| {
                Ok(Device {
                    name: row.get(0)?,
                    endpoint: row.get(1)?,
                })
            })
            .map_err(|_| DB_ERROR)?;
        let mut devices = Vec::new();
        for row in rows {
            let entry = row.map_err(|_| DB_ERROR)?;
            // Do not expose malformed records from an older or edited database.
            if matches!(alias(&entry.name), Ok(name) if name == entry.name)
                && matches!(public_address(&entry.endpoint), Ok(url) if url == entry.endpoint)
            {
                devices.push(entry);
            }
        }
        Ok(devices)
    }

    pub fn peers(&self) -> Result<Vec<SavedPeer>, String> {
        let db = self.connection()?;
        let mut statement = db
            .prepare(
                "SELECT id, name, endpoint, permission FROM peers
                      LEFT JOIN direct_access ON direct_access.peer=id
                      LEFT JOIN peer_activity ON peer_activity.peer=id
                      ORDER BY connected DESC, sequence DESC, name COLLATE NOCASE",
            )
            .map_err(|_| DB_ERROR)?;
        let rows = statement
            .query_map([], |r| {
                Ok(SavedPeer {
                    online: false,
                    access: match r.get::<_, Option<String>>(3)?.as_deref() {
                        Some("control") => Access::Control,
                        Some("view") => Access::View,
                        _ => Access::Ask,
                    },
                    id: r.get(0)?,
                    name: r.get(1)?,
                    endpoint: r.get(2)?,
                })
            })
            .map_err(|_| DB_ERROR)?;
        let mut peers = Vec::new();
        for row in rows {
            let peer = row.map_err(|_| DB_ERROR)?;
            if valid_peer_id(&peer.id)
                && alias(&peer.name).is_ok_and(|name| name == peer.name)
                && peer_address(&peer.endpoint).is_ok_and(|address| address == peer.endpoint)
            {
                peers.push(peer);
            }
        }
        Ok(peers)
    }

    /// Invalid legacy rows are hidden from IPC, but they still mean this is
    /// an existing configuration. Never auto-enroll over those choices.
    pub fn has_saved_routes(&self) -> Result<bool, String> {
        self.connection()?
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM devices) OR EXISTS(SELECT 1 FROM peers)",
                [],
                |row| row.get(0),
            )
            .map_err(|_| DB_ERROR.into())
    }

    /// An empty saved value is an explicit opt-out, distinct from first run.
    pub fn directory_configured(&self) -> Result<bool, String> {
        self.connection()?
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM directory WHERE slot=1)",
                [],
                |row| row.get(0),
            )
            .map_err(|_| DB_ERROR.into())
    }

    pub fn directory(&self) -> Result<String, String> {
        let value: String = self
            .connection()?
            .query_row(
                "SELECT COALESCE((SELECT server FROM directory WHERE slot=1),'')",
                [],
                |r| r.get(0),
            )
            .map_err(|_| DB_ERROR)?;
        if value.is_empty() {
            Ok(value)
        } else {
            iris_directory::endpoint(&value)
        }
    }

    pub fn set_directory(&self, server: &str) -> Result<(), String> {
        let address = if server.is_empty() {
            String::new()
        } else {
            iris_directory::endpoint(&public_address(server)?)?
        };
        let mut connection = self.connection()?;
        let tx = connection.transaction().map_err(|_| DB_ERROR)?;
        // Moving to a different service must not silently carry over unattended grants.
        if tx.execute("INSERT INTO directory(slot,server) VALUES(1,?1) ON CONFLICT(slot) DO UPDATE SET server=excluded.server WHERE directory.server<>excluded.server",[address]).map_err(|_|DB_ERROR)? > 0 {
            tx.execute_batch("DELETE FROM direct_access; UPDATE wake_targets SET allowed=NULL;").map_err(|_|DB_ERROR)?;
        }
        tx.commit().map_err(|_| DB_ERROR.into())
    }

    /// Profile aliases belong to this user, not to the peer's identity. Move
    /// only references to this profile. Never transfer unattended access.
    pub fn rebind_profile(&self, old: &str, new: &str) -> Result<bool, String> {
        if !new.is_empty() && (old.is_empty() || old == new) {
            return Ok(false);
        }
        let mut connection = self.connection()?;
        let tx = connection.transaction().map_err(|_| DB_ERROR)?;
        // An explicit clear before the first successful keyring login must
        // not look like a clean install. Keep an independent directory intact.
        if new.is_empty() {
            tx.execute(
                "INSERT INTO directory(slot,server) VALUES(1,'') ON CONFLICT(slot) DO NOTHING",
                [],
            )
            .map_err(|_| DB_ERROR)?;
        }
        if old.is_empty() {
            tx.commit().map_err(|_| DB_ERROR)?;
            return Ok(false);
        }
        let bound = tx
            .execute(
                "UPDATE directory SET server=?2 WHERE slot=1 AND server=?1",
                [old, new],
            )
            .map_err(|_| DB_ERROR)?
            != 0;
        if bound {
            tx.execute_batch("DELETE FROM direct_access; UPDATE wake_targets SET allowed=NULL;")
                .map_err(|_| DB_ERROR)?;
        }
        tx.execute("UPDATE peers SET endpoint=?2 WHERE endpoint=?1", [old, new])
            .map_err(|_| DB_ERROR)?;
        tx.commit().map_err(|_| DB_ERROR)?;
        Ok(bound)
    }

    // Claim before launching, even on Busy. Store only a digest for the
    // dial window plus clock skew, so a lost End cannot resurrect a call
    // after a restart or a directory reconnect.
    pub fn claim_call(&self, peer: &str, call: &str) -> Result<bool, String> {
        use sha2::{Digest, Sha256};
        if !valid_peer_id(peer) || !valid_peer_id(call) {
            return Err("呼叫标识无效".into());
        }
        let digest = Sha256::new()
            .chain_update(peer)
            .chain_update(call)
            .finalize();
        let mut db = self.connection()?;
        let tx = db.transaction().map_err(|_| DB_ERROR)?;
        tx.execute(
            "DELETE FROM recent_calls WHERE received < unixepoch() - 300",
            [],
        )
        .map_err(|_| DB_ERROR)?;
        let inserted = tx
            .execute(
                "INSERT OR IGNORE INTO recent_calls VALUES (?1, unixepoch())",
                [&digest[..]],
            )
            .map_err(|_| DB_ERROR)?;
        tx.commit().map_err(|_| DB_ERROR)?;
        Ok(inserted == 1)
    }

    pub fn access(&self, id: &str) -> Result<Access, String> {
        self.peers()?
            .into_iter()
            .find(|p| p.id == id)
            .map(|p| p.access)
            .ok_or_else(|| "设备已移除".into())
    }

    pub fn set_access(&self, id: &str, access: Access) -> Result<(), String> {
        let db = self.connection()?;
        let Some(name) = (match access {
            Access::Ask => None,
            Access::View => Some("view"),
            Access::Control => Some("control"),
        }) else {
            db.execute("DELETE FROM direct_access WHERE peer=?1", [id])
                .map_err(|_| DB_ERROR)?;
            return Ok(());
        };
        let count = db
            .execute(
                "INSERT INTO direct_access(peer,permission) SELECT ?1,?2
            WHERE EXISTS(SELECT 1 FROM directory WHERE server<>'')
            ON CONFLICT(peer) DO UPDATE SET permission=excluded.permission",
                [id, name],
            )
            .map_err(|_| "设备已移除或无法保存权限")?;
        if count == 0 {
            return Err("请先启用在线目录".into());
        }
        Ok(())
    }

    pub fn ids(&self) -> Result<Vec<String>, String> {
        // Older versions could save more than the directory can watch. Keep
        // those pairings on disk and subscribe to the most recent ones first.
        Ok(self
            .peers()?
            .into_iter()
            .take(MAX_CONTACTS)
            .map(|p| p.id)
            .collect())
    }
    pub fn check_target(&self, id: &str, endpoint: &str) -> Result<(), String> {
        // The saved endpoint is a shortcut. Choosing a different route for
        // this invitation must never replace the ID that Wire verifies.
        if !id.is_empty() {
            peer_address(endpoint)?;
            if !self.peers()?.iter().any(|p| p.id == id) {
                return Err("已保存设备已移除，请重新选择".into());
            }
        }
        Ok(())
    }

    fn check_capacity(db: &Connection) -> Result<usize, String> {
        let count = db
            .query_row("SELECT count(*) FROM peers", [], |row| row.get(0))
            .map_err(|_| DB_ERROR)?;
        if count >= MAX_CONTACTS {
            return Err("设备列表已满".into());
        }
        Ok(count)
    }

    pub fn pin(&self, id: &str, name: &str, endpoint: &str) -> Result<(), String> {
        if !valid_peer_id(id) {
            return Err("无法保存此设备".into());
        }
        let address = peer_address(endpoint)?;
        let name = alias(name)?;
        let db = self.connection()?;
        Self::check_capacity(&db)?;
        let count = db
            .execute(
                "INSERT INTO peers (id, name, endpoint) VALUES (?1, ?2, ?3) ON CONFLICT DO NOTHING",
                params![id, name, address],
            )
            .map_err(|_| DB_ERROR)?;
        if count == 0 {
            return Err("设备或名称已存在".into());
        }
        Ok(())
    }

    /// Record one confirmed stream. Only a new contact changes the directory
    /// subscription. Never replace a peer row: doing so would cascade its grants.
    pub fn record_stream(&self, id: &str, server: &str, allow_new: bool) -> Result<bool, String> {
        if !valid_peer_id(id) || server.is_empty() {
            return Ok(false);
        }
        let mut db = self.connection()?;
        let tx = db.transaction().map_err(|_| DB_ERROR)?;
        let (matching, known): (bool, bool) = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM directory WHERE slot=1 AND server=?1),
                        EXISTS(SELECT 1 FROM peers WHERE id=?2)",
                [server, id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|_| DB_ERROR)?;
        if !matching || (!known && !allow_new) {
            return Ok(false);
        }
        if !known {
            let address = public_address(server)?;
            let count = Self::check_capacity(&tx)?;
            // Every name is derived locally, including ties with user-chosen nicknames.
            let base = format!("设备 {}", &id[..8]);
            for n in 0..=count {
                let name = if n == 0 {
                    base.clone()
                } else {
                    format!("{base} ({})", n + 1)
                };
                if tx.execute(
                    "INSERT INTO peers(id,name,endpoint) VALUES(?1,?2,?3) ON CONFLICT(name) DO NOTHING",
                    params![id, name, address],
                ).map_err(|_| DB_ERROR)? == 1 {
                    break;
                }
            }
        }
        // Replacing only the child row also orders two sessions in one second.
        tx.execute(
            "INSERT OR REPLACE INTO peer_activity(peer,connected) VALUES(?1,unixepoch())",
            [id],
        )
        .map_err(|_| DB_ERROR)?;
        tx.commit().map_err(|_| DB_ERROR)?;
        Ok(!known)
    }

    pub fn rename_peer(&self, id: &str, name: &str) -> Result<(), String> {
        let name = alias(name)?;
        let count = self
            .connection()?
            .execute(
                "UPDATE OR IGNORE peers SET name = ?1 WHERE id = ?2",
                [name, id],
            )
            .map_err(|_| DB_ERROR)?;
        if count != 1 {
            return Err("名称已被使用或设备已移除".into());
        }
        Ok(())
    }

    pub fn forget_peer(&self, id: &str) -> Result<(), String> {
        self.connection()?
            .execute("DELETE FROM peers WHERE id = ?1", [id])
            .map_err(|_| DB_ERROR)?;
        Ok(())
    }

    pub fn remember(&self, name: &str, endpoint: &str) -> Result<(), String> {
        let name = alias(name)?;
        let address = public_address(endpoint)?;
        self.connection()?
            .execute(
                "INSERT INTO devices (name, endpoint) VALUES (?1, ?2)
             ON CONFLICT(name) DO UPDATE SET endpoint = excluded.endpoint",
                (name, address),
            )
            .map_err(|_| DB_ERROR)?;
        Ok(())
    }

    pub fn forget(&self, name: &str) -> Result<(), String> {
        let name = alias(name)?;
        self.connection()?
            .execute("DELETE FROM devices WHERE name = ?1", [name])
            .map_err(|_| DB_ERROR)?;
        Ok(())
    }
}

/// Check embedded invites too. URLs can lowercase the host and the user may
/// copy a whole message containing an invitation.
pub(crate) fn contains_invite(value: &str) -> bool {
    let value = value.to_ascii_lowercase();
    value.contains("iris-lan-v1.")
        || value.contains("wan1-")
        || value.contains("iris1-")
        || value.contains("@invite:")
}

fn alias(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty()
        || name.encode_utf16().count() > 40
        || name.chars().any(char::is_control)
        || name.contains('@')
        || name.contains("://")
        || contains_invite(name)
    {
        return Err(BAD_NAME.into());
    }
    Ok(name)
}

fn peer_address(endpoint: &str) -> Result<String, String> {
    if endpoint.is_empty() {
        return Ok(String::new());
    }
    public_address(endpoint)
}

fn public_address(endpoint: &str) -> Result<String, String> {
    let address = iris_wan::endpoint(endpoint)?;
    // WSS reverse proxy routes are allowed, but never persist URL-encoded
    // secrets, user info, inline credentials or parameters hidden in a path.
    if contains_invite(&address)
        || address.contains("/d/")
        || address
            .split_once("://")
            .and_then(|(_, h)| h.split_once('/'))
            .is_some_and(|(_, route)| route.contains(['%', ':', '=', ';']))
    {
        return Err(BAD_URL.into());
    }
    Ok(address)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory() -> Devices {
        Devices::open(Path::new(":memory:")).unwrap()
    }

    #[test]
    fn desktop_options_are_opt_in_and_preserved_independently() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.sqlite");
        let db = Devices::open(&path).unwrap();
        assert_eq!(db.desktop_prefs().unwrap(), DesktopPrefs::default());
        let prefs = DesktopPrefs {
            background: true,
            notifications: false,
            keep_awake: true,
        };
        db.set_desktop_prefs(prefs).unwrap();
        drop(db);
        let db = Devices::open(&path).unwrap();
        assert_eq!(db.desktop_prefs().unwrap(), prefs);
        db.set_desktop_prefs(DesktopPrefs::default()).unwrap();
        assert_eq!(db.desktop_prefs().unwrap(), DesktopPrefs::default());
    }

    #[test]
    fn manual_and_automatic_pairing_share_the_directory_limit() {
        let db = memory();
        let server = "wss://office.test:443";
        db.set_directory(server).unwrap();
        for i in 0..MAX_CONTACTS {
            db.pin(&format!("{i:064x}"), &format!("Desk {i}"), server)
                .unwrap();
        }
        let extra = "e".repeat(64);
        assert!(db.pin(&extra, "Extra", server).is_err());
        assert!(db.record_stream(&extra, server, true).is_err());
        assert_eq!(db.peers().unwrap().len(), MAX_CONTACTS);

        // A database written by an older build can already exceed the cap.
        db.connection()
            .unwrap()
            .execute(
                "INSERT INTO peers VALUES (?1,'Extra',?2)",
                [&extra[..], server],
            )
            .unwrap();
        assert!(!db.record_stream(&extra, server, false).unwrap());
        let roster = db.ids().unwrap();
        assert_eq!(roster.len(), MAX_CONTACTS);
        assert_eq!(roster[0], extra);
        assert_eq!(db.peers().unwrap().len(), MAX_CONTACTS + 1);
        db.forget_peer(&extra).unwrap();
        assert_eq!(db.ids().unwrap().len(), MAX_CONTACTS);
    }

    #[test]
    fn initial_directory_import_respects_explicit_disable() {
        let db = memory();
        assert!(!db.directory_configured().unwrap());
        db.set_directory("").unwrap();
        assert!(db.directory_configured().unwrap());
        assert!(db.directory().unwrap().is_empty());
    }

    #[test]
    fn streams_only_add_verified_contacts_for_the_configured_service() {
        let db = memory();
        let id = "a".repeat(64);
        let server = "wss://one.test:443";
        assert!(!db.record_stream(&id, server, true).unwrap());
        db.set_directory(server).unwrap();
        assert!(!db.record_stream(&id, "", true).unwrap());
        assert!(!db.record_stream(&id, "wss://two.test:443", true).unwrap());
        assert!(!db.record_stream("wan1-not-an-id", server, true).unwrap());
        assert!(!db.record_stream(&id, server, false).unwrap());
        assert!(db.peers().unwrap().is_empty());
        assert!(db.record_stream(&id, server, true).unwrap());
        let saved = db.peers().unwrap().pop().unwrap();
        assert_eq!(saved.id, id);
        assert_eq!(saved.access, Access::Ask);
        assert_eq!(saved.endpoint, server);
        db.forget_peer(&id).unwrap();
        assert!(!db.record_stream(&id, server, false).unwrap());
        assert!(db.peers().unwrap().is_empty());
        let count: usize = db
            .connection()
            .unwrap()
            .query_row("SELECT count(*) FROM peer_activity", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn recent_order_preserves_existing_names_routes_and_permissions() {
        let db = memory();
        let server = "wss://one.test:443";
        db.set_directory(server).unwrap();
        let (a, b) = ("a".repeat(64), "b".repeat(64));
        db.pin(&a, "设备 bbbbbbbb", "").unwrap();
        db.set_access(&a, Access::Control).unwrap();
        assert!(db.record_stream(&b, server, true).unwrap());
        assert_eq!(db.ids().unwrap(), [b.clone(), a.clone()]);
        assert!(!db.record_stream(&a, server, false).unwrap());
        let peers = db.peers().unwrap();
        assert_eq!(peers[0].id, a);
        assert_eq!(peers[0].name, "设备 bbbbbbbb");
        assert_eq!(peers[0].access, Access::Control);
        assert!(peers[0].endpoint.is_empty());
        assert_eq!(peers[1].access, Access::Ask);
        db.rename_peer(&b, "书房").unwrap();
        assert!(!db.record_stream(&b, server, true).unwrap());
        assert_eq!(db.ids().unwrap(), [b, a]);
        assert_eq!(db.peers().unwrap()[0].name, "书房");
    }

    #[test]
    fn duplicate_calls_stay_closed_across_restarts_and_expire() {
        let path =
            std::env::temp_dir().join(format!("iris-calls-{:032x}.db", rand::random::<u128>()));
        let (alice, bob, call) = ("a".repeat(64), "b".repeat(64), "c".repeat(64));
        {
            let db = Devices::open(&path).unwrap();
            assert!(db.claim_call(&alice, &call).unwrap());
            assert!(!db.claim_call(&alice, &call).unwrap());
            assert!(db.claim_call(&bob, &call).unwrap());
        }
        let db = Devices::open(&path).unwrap();
        assert!(!db.claim_call(&alice, &call).unwrap());
        db.connection()
            .unwrap()
            .execute("UPDATE recent_calls SET received=0", [])
            .unwrap();
        assert!(db.claim_call(&alice, &call).unwrap());
        drop(db);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn permission_never_survives_removal_or_switching_directories() {
        let db = memory();
        let id = "a".repeat(64);
        db.pin(&id, "家里", "").unwrap();
        assert_eq!(db.access(&id).unwrap(), Access::Ask);
        assert!(db.set_access(&id, Access::Control).is_err());
        db.set_directory("wss://one.test").unwrap();
        db.set_access(&id, Access::Control).unwrap();
        db.set_directory("wss://one.test:443").unwrap();
        assert_eq!(db.access(&id).unwrap(), Access::Control);
        db.set_directory("wss://two.test").unwrap();
        assert_eq!(db.access(&id).unwrap(), Access::Ask);
        db.set_access(&id, Access::View).unwrap();
        db.forget_peer(&id).unwrap();
        db.pin(&id, "家里", "").unwrap();
        assert_eq!(db.access(&id).unwrap(), Access::Ask);
        db.set_access(&id, Access::View).unwrap();
        db.set_directory("").unwrap();
        assert_eq!(db.access(&id).unwrap(), Access::Ask);
    }

    #[test]
    fn switching_routes_preserves_the_saved_id_and_address() {
        let db = memory();
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        db.remember("Office", "wss://server.test").unwrap();
        db.pin(&a, "Office", "").unwrap();
        assert!(db.pin(&b, "office", "").is_err());
        assert!(db.pin(&a, "new name", "wss://server.test").is_err());
        assert!(db.pin(&b, "injected", "wss://x.test/?secret").is_err());
        assert!(db.pin("invalid", "foo", "").is_err());
        db.pin(&b, "Studio", "wss://server.test").unwrap();
        assert!(db.rename_peer(&b, "Office").is_err());
        db.rename_peer(&a, "书房").unwrap();
        db.check_target(&a, "wss://server.test:443").unwrap();
        db.check_target(&b, "").unwrap();
        assert!(db.check_target(&a, "wss://server.test/?secret").is_err());
        assert!(db
            .peers()
            .unwrap()
            .iter()
            .any(|p| p.id == a && p.endpoint.is_empty()));
        db.check_target(&a, "").unwrap();
        db.check_target(&b, "wss://server.test:443").unwrap();
        db.forget_peer(&a).unwrap();
        assert!(db.check_target(&a, "").is_err());
        assert_eq!(db.peers().unwrap().len(), 1);
        assert_eq!(db.list().unwrap().len(), 1);
    }

    #[test]
    fn aliases_update_without_creating_duplicates_and_forget_is_idempotent() {
        let db = memory();
        db.remember(" 书房 ", "wss://BOX.test").unwrap();
        assert_eq!(db.list().unwrap()[0].endpoint, "wss://box.test:443");
        db.remember("书房", "wss://box.test:9099/ws").unwrap();
        db.remember("Studio's Mac", "wss://[::1]:1234").unwrap();
        let list = db.list().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "Studio's Mac");
        assert_eq!(list[1].endpoint, "wss://box.test:9099/ws");
        db.forget("Studio's Mac").unwrap();
        db.forget("Studio's Mac").unwrap();
        assert_eq!(db.list().unwrap().len(), 1);
    }

    #[test]
    fn rejects_secrets_before_storage_and_does_not_reflect_them_in_errors() {
        let db = memory();
        for endpoint in [
            "ws://example.org",
            "wss://user:secret@example.org",
            "wss://example.org/ws?token=secret",
            "wss://example.org/#secret",
            "wss://example.org/iris-lan-v1.secret",
            "wss://example.org/WA%4E1-secret",
            "wss://example.org/auth=secret",
            "wss://WAN1-secret.example.org",
        ] {
            assert!(!db.remember("Mac", endpoint).unwrap_err().contains("secret"));
        }
        for name in [
            "  ",
            "ab\0c",
            "审批 WAN1-secret",
            "id@secret",
            "iris-lan-v1.secret",
            &"🦀".repeat(21),
        ] {
            assert!(db.remember(name, "wss://example.org").is_err());
        }
        let stored: i64 = db
            .connection()
            .unwrap()
            .query_row("SELECT count(*) FROM devices", [], |row| row.get(0))
            .unwrap();
        assert_eq!(stored, 0);
    }

    #[test]
    fn corrupted_entries_are_not_exposed_to_the_webview() {
        let db = memory();
        db.connection()
            .unwrap()
            .execute(
                "INSERT INTO devices VALUES ('bad', 'wss://test:443/?token=bad')",
                [],
            )
            .unwrap();
        assert!(db.list().unwrap().is_empty());
        assert!(db.has_saved_routes().unwrap());
    }
}

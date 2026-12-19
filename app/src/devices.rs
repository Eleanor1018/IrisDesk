//! The address book stores aliases and public signaling endpoints only.
//! An entry grants no authority and cannot establish a session by itself.

use rusqlite::Connection;
use serde::Serialize;
use std::{
    path::Path,
    sync::{Mutex, MutexGuard},
};

const DB_ERROR: &str = "无法访问本地地址簿";
const BAD_NAME: &str = "请输入 1 到 40 个字符的备注，不能包含凭据或邀请码";
const BAD_URL: &str = "地址簿只能保存不含凭据或邀请码的 WSS 地址";

#[derive(Serialize, Clone)]
pub struct Device {
    pub name: String,
    pub endpoint: String,
}

pub struct Devices(Mutex<Connection>);

impl Devices {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|_| DB_ERROR)?;
        }
        let db = Connection::open(path).map_err(|_| DB_ERROR)?;
        db.execute_batch(
            "PRAGMA trusted_schema = OFF;
             PRAGMA secure_delete = ON;
             CREATE TABLE IF NOT EXISTS devices (
                 name TEXT PRIMARY KEY NOT NULL CHECK (length(name) BETWEEN 1 AND 40),
                 endpoint TEXT NOT NULL CHECK (length(endpoint) <= 250)
             ) STRICT;",
        )
        .map_err(|_| DB_ERROR)?;
        Ok(Self(Mutex::new(db)))
    }

    fn connection(&self) -> Result<MutexGuard<'_, Connection>, String> {
        self.0.lock().map_err(|_| DB_ERROR.to_owned())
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
    value.contains("iris-lan-v1.") || value.contains("wan1-") || value.contains("@invite:")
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

fn public_address(endpoint: &str) -> Result<String, String> {
    let address = iris_wan::endpoint(endpoint)?;
    // WSS reverse proxy routes are allowed, but never persist URL-encoded
    // secrets, user info, inline credentials or parameters hidden in a path.
    if contains_invite(&address)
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
    }
}

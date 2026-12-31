//! One private signaling profile per OS user. A deployment URL can contain
//! an access token. Only an opaque, endpoint-specific name crosses IPC.
use crate::model::Status;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const STORAGE: &str = "无法读写本机的公网配置，请检查文件权限";
const MISSING: &str = "此公网服务已更换，请重新选择连接服务";
const SUFFIX: &str = ".irisdesk.invalid";

#[derive(Default)]
pub struct Profile {
    file: PathBuf,
    address: String,
    alias: String,
    load_error: String,
    // A locked keyring is recoverable without changing a valid profile.
    pub directory_error: String,
}

impl Profile {
    pub fn open(dir: &Path) -> Self {
        let mut profile = Self {
            file: dir.join("connection.wss"),
            ..Self::default()
        };
        if let Err(err) = profile.load() {
            profile.load_error = err;
        }
        profile
    }

    fn load(&mut self) -> Result<(), String> {
        let file = match std::fs::File::open(&self.file) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(STORAGE.into()),
        };
        let meta = file.metadata().map_err(|_| STORAGE)?;
        if !meta.is_file() || meta.len() > 256 {
            return Err(STORAGE.into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o077 != 0 {
                return Err(STORAGE.into());
            }
        }
        let mut input = String::new();
        file.take(257)
            .read_to_string(&mut input)
            .map_err(|_| STORAGE)?;
        self.assign(Self::validate(&input)?);
        Ok(())
    }

    fn validate(input: &str) -> Result<String, String> {
        let address = iris_directory::endpoint(input.trim())?;
        if crate::devices::contains_invite(&address) {
            return Err("请填写公网服务地址，不要填写共享码".into());
        }
        if Self::reserved(&address) {
            return Err(MISSING.into());
        }
        Ok(address)
    }

    fn reserved(address: &str) -> bool {
        address
            .strip_prefix("wss://")
            .and_then(|v| v.split('/').next())
            .and_then(|v| v.split(':').next())
            .is_some_and(|h| h.trim_end_matches('.').ends_with(SUFFIX))
    }

    fn assign(&mut self, address: String) {
        self.alias = if address.is_empty() {
            String::new()
        } else {
            // A change of gateway (including its path) must also change the
            // directory binding. Never reuse unattended grants on a new route.
            let fingerprint = format!("{:x}", Sha256::digest(address.as_bytes()));
            format!("wss://{}{SUFFIX}:443", &fingerprint[..32])
        };
        self.address = address;
        self.load_error.clear();
        self.directory_error.clear();
    }

    pub fn save(&mut self, input: &str) -> Result<(), String> {
        let address = if input.trim().is_empty() {
            match std::fs::remove_file(&self.file) {
                Ok(()) => (),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => (),
                Err(_) => return Err(STORAGE.into()),
            }
            String::new()
        } else {
            let address = Self::validate(input)?;
            let mut private = tempfile::NamedTempFile::new_in(self.file.parent().ok_or(STORAGE)?)
                .map_err(|_| STORAGE)?;
            private.write_all(address.as_bytes()).map_err(|_| STORAGE)?;
            private.as_file().sync_all().map_err(|_| STORAGE)?;
            private.persist(&self.file).map_err(|_| STORAGE)?;
            address
        };
        self.assign(address);
        Ok(())
    }

    pub fn replace(&mut self, input: &str, db: &crate::Devices) -> Result<bool, String> {
        let previous = self.address.clone();
        // A missing or unreadable connection.wss can leave the only copy
        // of our alias in SQLite. Recover it on save, even before a restart.
        let old = if self.alias.is_empty() {
            let saved = db.directory()?;
            if Self::reserved(&saved) {
                saved
            } else {
                String::new()
            }
        } else {
            self.alias.clone()
        };
        self.save(input)?;
        match db.rebind_profile(&old, self.name()) {
            Ok(bound) => Ok(bound),
            Err(e) => {
                self.save(&previous)?;
                Err(e)
            }
        }
    }

    /// Reconcile an interrupted update (or a replaced profile file) before
    /// going online. Never reactivate an explicit opt-out or move an independent URL.
    pub fn directory_for_startup(&self, db: &crate::Devices) -> Result<String, String> {
        let saved = db.directory()?;
        if saved.is_empty() && !db.directory_configured()? {
            return Ok(self.alias.clone());
        }
        if !self.alias.is_empty() && Self::reserved(&saved) && saved != self.alias {
            db.rebind_profile(&saved, &self.alias)?;
            return Ok(self.alias.clone());
        }
        Ok(saved)
    }

    /// Reconcile an interrupted rotation before the webview decides whether
    /// to start the device-number worker. Directory login runs asynchronously.
    pub fn prepare_desk(&self, base: &str, db: &crate::Devices) -> Result<bool, String> {
        self.directory_for_startup(db)?;
        self.supports_desk(base, db)
    }

    /// A custom route, an explicit opt-out or a damaged profile always wins.
    /// Recognize the old personal deployment ONLY on the same authority.
    fn supports_desk(&self, base: &str, db: &crate::Devices) -> Result<bool, String> {
        if !self.load_error.is_empty() || !base.starts_with("wss://") || base[6..].contains('/') {
            return Ok(false);
        }
        let saved = db.directory()?;
        if db.directory_configured()? && (saved.is_empty() || saved != self.alias) {
            return Ok(false);
        }
        if self.address.is_empty() {
            return Ok(!db.has_saved_routes()?
                && matches!(self.file.symlink_metadata(), Err(e) if e.kind()==std::io::ErrorKind::NotFound));
        }
        let base = iris_directory::endpoint(base)?;
        let Some((host, _)) = base.rsplit_once(':') else {
            return Ok(false);
        };
        Ok(route(&self.address, &format!("{base}/d/"))
            || route(&self.address, &format!("{host}:443/iris-")))
    }

    pub fn enroll(
        &mut self,
        base: &str,
        issued: &str,
        db: &crate::Devices,
        active: bool,
    ) -> Result<(), String> {
        let prefix = format!("{}/d/", iris_directory::endpoint(base)?);
        if !self.supports_desk(base, db)? || !route(issued, &prefix) {
            return Err(MISSING.into());
        }
        if self.address.is_empty() {
            let address = Self::validate(issued)?;
            let mut private = tempfile::NamedTempFile::new_in(self.file.parent().ok_or(STORAGE)?)
                .map_err(|_| STORAGE)?;
            private.write_all(address.as_bytes()).map_err(|_| STORAGE)?;
            private.as_file().sync_all().map_err(|_| STORAGE)?;
            private.persist_noclobber(&self.file).map_err(|_| STORAGE)?;
            self.assign(address);
        } else if self.address.starts_with(&prefix) && self.address != issued {
            // Use the same canonical authority (including the default :443)
            // for the active-session guard and for the actual replacement.
            if active {
                return Err("此设备的接入凭据将在会话结束后更新".into());
            }
            // Only an authenticated login to the same built-in origin can
            // rotate a managed route. Revoke direct grants on any change.
            self.replace(issued, db)?;
        }
        // Bind before opening the directory socket. A failed credential lookup
        // must not turn a subsequent explicit clear into a fresh installation.
        if !db.directory_configured()? {
            db.set_directory(self.name())?;
        }
        Ok(())
    }

    pub fn name(&self) -> &str {
        &self.alias
    }

    pub fn resolve(&self, server: &str) -> Result<String, String> {
        if server == self.alias {
            return Ok(self.address.clone());
        }
        if Self::reserved(server) {
            return Err(MISSING.into());
        }
        Ok(server.to_owned())
    }

    pub fn fill(&self, status: &mut Status) {
        // Older versions could leave a private shortcut to a replaced
        // profile. Never offer an unresolvable route, even after a crash.
        for peer in &mut status.peers {
            if Self::reserved(&peer.endpoint) && peer.endpoint != self.alias {
                peer.endpoint.clear();
            }
        }
        status
            .service_error
            .clone_from(if self.load_error.is_empty() {
                &self.directory_error
            } else {
                &self.load_error
            });
        status.default_server = if !self.alias.is_empty() {
            self.alias.clone()
        } else if !status.directory.is_empty() && !Self::reserved(&status.directory) {
            status.directory.clone()
        } else if let [one] = status.devices.as_slice() {
            if Self::reserved(&one.endpoint) {
                String::new()
            } else {
                one.endpoint.clone()
            }
        } else {
            String::new()
        };
    }
}

fn route(value: &str, prefix: &str) -> bool {
    value
        .strip_prefix(prefix)
        .is_some_and(iris_protocol::valid_peer_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_is_private_and_bound_to_the_exact_deployment() {
        let d = tempfile::tempdir().unwrap();
        let mut p = Profile::open(d.path());
        p.save("wss://example.org/only-this-user").unwrap();
        let first = p.name().to_owned();
        assert_eq!(iris_wan::endpoint(&first).unwrap(), first);
        let mut status = Status::default();
        p.fill(&mut status);
        assert_eq!(status.default_server, first);
        assert!(!first.contains("example.org") && !first.contains("only-this-user"));
        let mut p = Profile::open(d.path());
        assert_eq!(
            p.resolve(&first).unwrap(),
            "wss://example.org:443/only-this-user"
        );
        for bad in [
            &first[..],
            "ws://remote",
            "wss://example.org/a?b",
            "wss://a/iris/presence",
        ] {
            assert!(p.save(bad).is_err());
            assert_eq!(p.name(), first);
        }
        p.save("wss://example.org/replacement").unwrap();
        assert!(p.resolve(&first).is_err());
        let second = p.name().to_owned();
        p.save("").unwrap();
        assert!(Profile::open(d.path()).resolve(&second).is_err());
        assert_eq!(p.resolve("").unwrap(), "");
    }

    #[test]
    fn replacing_bound_service_retains_peers_but_revokes_unattended_grants() {
        use crate::model::Access;
        let dir = tempfile::tempdir().unwrap();
        let db = crate::Devices::open(&dir.path().join("devices.sqlite")).unwrap();
        let mut p = Profile::open(dir.path());
        p.save("wss://example.org/one").unwrap();
        db.set_directory(p.name()).unwrap();
        let id = "a".repeat(64);
        db.pin(&id, "studio", p.name()).unwrap();
        db.pin(&"b".repeat(64), "other", "wss://other.org").unwrap();
        db.set_access(&id, Access::Control).unwrap();
        assert!(!p.replace("wss://example.org:443/one", &db).unwrap());
        assert_eq!(db.access(&id).unwrap(), Access::Control);
        assert!(p.replace("wss://example.org/two", &db).unwrap());
        assert_eq!(db.directory().unwrap(), p.name());
        assert_eq!(db.access(&id).unwrap(), Access::Ask);
        let peers = db.peers().unwrap();
        assert_eq!(peers[0].endpoint, "wss://other.org:443");
        assert_eq!(peers[1].endpoint, p.name());
        assert_eq!(peers[1].name, "studio");
        db.set_directory("wss://separate.org").unwrap();
        db.set_access(&id, Access::View).unwrap();
        assert!(!p.replace("wss://example.org/three", &db).unwrap());
        assert_eq!(db.access(&id).unwrap(), Access::View);
        assert_eq!(db.directory().unwrap(), "wss://separate.org:443");
        db.set_directory(p.name()).unwrap();
        assert!(p.replace("", &db).unwrap());
        assert!(db.directory_configured().unwrap());
        assert!(db.directory().unwrap().is_empty());
        assert!(db.peers().unwrap()[1].endpoint.is_empty());
    }

    #[test]
    fn restoring_a_missing_profile_reconnects_only_its_own_directory() {
        use crate::model::Access;
        let dir = tempfile::tempdir().unwrap();
        let db = crate::Devices::open(&dir.path().join("devices.sqlite")).unwrap();
        let mut p = Profile::open(dir.path());
        p.save("wss://example.org/one").unwrap();
        db.set_directory(p.name()).unwrap();
        let id = "a".repeat(64);
        db.pin(&id, "home", p.name()).unwrap();
        db.set_access(&id, Access::Control).unwrap();
        std::fs::remove_file(&p.file).unwrap();
        let mut repaired = Profile::open(dir.path());
        assert!(repaired.replace("wss://example.org/two", &db).unwrap());
        assert_eq!(db.directory().unwrap(), repaired.name());
        assert_eq!(db.peers().unwrap()[0].endpoint, repaired.name());
        assert_eq!(db.access(&id).unwrap(), Access::Ask);

        for independent in ["wss://other.org:443", ""] {
            db.set_directory(independent).unwrap();
            std::fs::remove_file(&repaired.file).unwrap();
            let mut missing = Profile::open(dir.path());
            assert!(!missing.replace("wss://example.org/one", &db).unwrap());
            assert_eq!(db.directory().unwrap(), independent);
        }
    }

    #[test]
    fn startup_finishes_an_interrupted_profile_switch_without_restoring_grants() {
        use crate::model::Access;
        let dir = tempfile::tempdir().unwrap();
        let db = crate::Devices::open(&dir.path().join("devices.sqlite")).unwrap();
        let mut profile = Profile::open(dir.path());
        profile.save("wss://example.org/one").unwrap();
        let id = "a".repeat(64);
        db.pin(&id, "office", profile.name()).unwrap();
        db.set_directory(profile.name()).unwrap();
        db.set_access(&id, Access::Control).unwrap();
        profile.save("wss://example.org/two").unwrap();
        let reopened = Profile::open(dir.path());
        assert_eq!(
            reopened.directory_for_startup(&db).unwrap(),
            reopened.name()
        );
        assert_eq!(db.access(&id).unwrap(), Access::Ask);
        assert_eq!(db.peers().unwrap()[0].endpoint, reopened.name());
        db.set_directory("").unwrap();
        assert!(reopened.directory_for_startup(&db).unwrap().is_empty());
    }

    #[test]
    fn first_pairing_and_interrupted_rotation_recover_in_one_restart() {
        use crate::model::Access;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("devices.sqlite");
        let base = "wss://desk.test:8443";
        let original = format!("{base}/d/{}", "a".repeat(64));
        let replacement = format!("{base}/d/{}", "b".repeat(64));
        let peer = "c".repeat(64);
        {
            let db = crate::Devices::open(&path).unwrap();
            let mut p = Profile::open(dir.path());
            assert!(p.prepare_desk(base, &db).unwrap());
            p.enroll(base, &original, &db, false).unwrap();
            assert!(db.record_stream(&peer, p.name(), true).unwrap());
            db.rename_peer(&peer, "Office").unwrap();
            db.set_access(&peer, Access::Control).unwrap();
        }
        {
            let db = crate::Devices::open(&path).unwrap();
            let mut p = Profile::open(dir.path());
            assert!(p.prepare_desk(base, &db).unwrap());
            p.enroll(base, &original, &db, false).unwrap();
            assert_eq!(db.access(&peer).unwrap(), Access::Control);
            // Simulate exit after persisting the new route but before SQLite.
            p.save(&replacement).unwrap();
            assert_ne!(db.directory().unwrap(), p.name());
        }
        let db = crate::Devices::open(&path).unwrap();
        let mut p = Profile::open(dir.path());
        assert!(p.prepare_desk(base, &db).unwrap());
        p.enroll(base, &replacement, &db, false).unwrap();
        assert_eq!(db.directory().unwrap(), p.name());
        let peers = db.peers().unwrap();
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].id, peer);
        assert_eq!(peers[0].name, "Office");
        assert_eq!(peers[0].endpoint, p.name());
        assert_eq!(peers[0].access, Access::Ask);
    }

    #[test]
    fn clearing_a_profile_before_first_login_does_not_restart_enrollment() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("devices.sqlite");
        let base = "wss://desk.test:8443";
        {
            let db = crate::Devices::open(&path).unwrap();
            let mut p = Profile::open(dir.path());
            p.save("wss://private.test/my-service").unwrap();
            assert!(!p.prepare_desk(base, &db).unwrap());
            // A locked keychain can prevent the first directory login.
            assert!(!db.directory_configured().unwrap());
            p.replace("", &db).unwrap();
            assert!(!p.prepare_desk(base, &db).unwrap());
        }
        let db = crate::Devices::open(&path).unwrap();
        let mut p = Profile::open(dir.path());
        assert!(db.directory_configured().unwrap());
        assert!(db.directory().unwrap().is_empty());
        assert!(!p.prepare_desk(base, &db).unwrap());
        db.set_directory("wss://independent.test").unwrap();
        p.replace("", &db).unwrap();
        assert_eq!(db.directory().unwrap(), "wss://independent.test:443");
        assert!(!p.prepare_desk(base, &db).unwrap());
    }

    #[test]
    fn new_install_enrolls_once_and_does_not_send_private_routes_to_ipc() {
        let d = tempfile::tempdir().unwrap();
        let db = crate::Devices::open(&d.path().join("test.sqlite")).unwrap();
        let mut profile = Profile::open(d.path());
        let base = "wss://desk.test:8443";
        let token = "d".repeat(64);
        let route = format!("{base}/d/{token}");
        assert!(profile.supports_desk(base, &db).unwrap());
        for invalid in [
            format!("wss://other.test/d/{token}"),
            format!("{route}/"),
            format!("{base}/d/short"),
        ] {
            assert!(profile.enroll(base, &invalid, &db, false).is_err());
            assert!(!profile.file.exists());
        }
        profile.enroll(base, &route, &db, false).unwrap();
        let mut status = Status::default();
        profile.fill(&mut status);
        assert!(Profile::reserved(&status.default_server));
        assert!(!status.default_server.contains(&token));
        assert_eq!(db.directory().unwrap(), profile.name());
        let mut restored = Profile::open(d.path());
        restored.enroll(base, &route, &db, false).unwrap();
        assert_eq!(restored.resolve(profile.name()).unwrap(), route);
        assert!(!restored
            .supports_desk("wss://other.test:8443", &db)
            .unwrap());
        let peer = "a".repeat(64);
        db.pin(&peer, "Laptop", restored.name()).unwrap();
        db.set_access(&peer, crate::model::Access::Control).unwrap();
        restored
            .enroll(base, &format!("{base}/d/{}", "e".repeat(64)), &db, false)
            .unwrap();
        assert_ne!(restored.name(), profile.name());
        assert_eq!(db.directory().unwrap(), restored.name());
        assert_eq!(db.access(&peer).unwrap(), crate::model::Access::Ask);
        assert_eq!(db.peers().unwrap()[0].endpoint, restored.name());
        assert!(restored.resolve(profile.name()).is_err());
        db.set_directory("").unwrap();
        assert!(!restored.supports_desk(base, &db).unwrap());
        db.set_directory(restored.name()).unwrap();
        restored.replace("", &db).unwrap();
        assert!(!Profile::open(d.path()).supports_desk(base, &db).unwrap());
    }

    #[test]
    fn automatic_enrollment_keeps_private_routes_grants_and_manual_choices() {
        use crate::model::Access;
        let d = tempfile::tempdir().unwrap();
        let db = crate::Devices::open(&d.path().join("test.sqlite")).unwrap();
        let mut profile = Profile::open(d.path());
        let base = "wss://desk.test:8443";
        let route = format!("{base}/d/{}", "e".repeat(64));
        let original = format!("wss://desk.test:443/iris-{}", "b".repeat(64));
        std::fs::write(&profile.file, b"invalid").unwrap();
        assert!(profile.enroll(base, &route, &db, false).is_err());
        assert_eq!(std::fs::read(&profile.file).unwrap(), b"invalid");
        assert!(!Profile::open(d.path()).supports_desk(base, &db).unwrap());
        profile.save("wss://my.test/other").unwrap();
        assert!(!profile.supports_desk(base, &db).unwrap());
        profile.save(&original).unwrap();
        let alias = profile.name().to_owned();
        db.set_directory(&alias).unwrap();
        let id = "a".repeat(64);
        db.pin(&id, "Studio", &alias).unwrap();
        db.set_access(&id, Access::Control).unwrap();
        profile.enroll(base, &route, &db, false).unwrap();
        assert_eq!(profile.resolve(&alias).unwrap(), original);
        assert_eq!(db.access(&id).unwrap(), Access::Control);
        assert_eq!(db.directory().unwrap(), alias);
        db.set_directory("wss://other.test").unwrap();
        assert!(!profile.supports_desk(base, &db).unwrap());
    }

    #[test]
    fn managed_profile_defers_rotation_and_remembers_clear_before_first_connection() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::Devices::open(&dir.path().join("test.sqlite")).unwrap();
        let mut profile = Profile::open(dir.path());
        let base = "wss://desk.test";
        let first = format!("{base}:443/d/{}", "a".repeat(64));
        let second = format!("{base}:443/d/{}", "b".repeat(64));
        profile.enroll(base, &first, &db, false).unwrap();
        let original = profile.name().to_owned();
        profile.enroll(base, &first, &db, true).unwrap();
        assert!(profile.enroll(base, &second, &db, true).is_err());
        assert_eq!(profile.resolve(&original).unwrap(), first);
        assert_eq!(db.directory().unwrap(), original);
        profile.enroll(base, &second, &db, false).unwrap();
        assert_ne!(profile.name(), original);
        assert_eq!(db.directory().unwrap(), profile.name());
        profile.replace("", &db).unwrap();
        let reopened = Profile::open(dir.path());
        assert!(db.directory_configured().unwrap());
        assert!(db.directory().unwrap().is_empty());
        assert!(!reopened.supports_desk(base, &db).unwrap());
    }

    #[test]
    fn retry_directory_login_without_mutating_the_profile() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::Devices::open(&dir.path().join("test.sqlite")).unwrap();
        let mut p = Profile::open(dir.path());
        let base = "wss://desk.test:8443";
        let route = format!("{base}/d/{}", "e".repeat(64));
        p.enroll(base, &route, &db, false).unwrap();
        db.set_directory(p.name()).unwrap();
        p.directory_error = "keyring locked".into();
        let mut status = Status::default();
        p.fill(&mut status);
        assert_eq!(status.service_error, "keyring locked");
        p.enroll(base, &route, &db, false).unwrap();
        assert_eq!(p.resolve(p.name()).unwrap(), route);
        assert_eq!(db.directory().unwrap(), p.name());
        p.directory_error.clear();
        p.fill(&mut status);
        assert!(status.service_error.is_empty());
    }

    #[test]
    fn prefer_directory_over_a_single_saved_server() {
        let p = Profile::default();
        let mut status = Status::default();
        status.devices.push(crate::model::Device {
            name: "Studio".into(),
            endpoint: "wss://studio.test:443".into(),
        });
        p.fill(&mut status);
        assert_eq!(status.default_server, "wss://studio.test:443");
        status.directory = "wss://online.test:443".into();
        p.fill(&mut status);
        assert_eq!(status.default_server, status.directory);
    }

    #[cfg(unix)]
    #[test]
    fn reject_readable_by_others() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let mut p = Profile::open(dir.path());
        p.save("wss://test.invalid").unwrap();
        std::fs::set_permissions(&p.file, std::fs::Permissions::from_mode(0o644)).unwrap();
        let p = Profile::open(dir.path());
        assert!(p.name().is_empty() && !p.load_error.is_empty());
    }
}

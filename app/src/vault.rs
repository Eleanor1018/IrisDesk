//! The desktop app accesses exactly one installation-specific identity.
//! Anonymous sessions do not touch the OS credential store.
use iris_protocol::DeviceKey;
use keyring::{Entry, Error};
use zeroize::Zeroizing;

const LOCKED: &str = "无法访问系统凭据库，请解锁或关闭本机设备身份";
const MALFORMED: &str = "已存设备身份无效，未覆盖原凭据";

pub fn local_key(enabled: bool) -> Result<Option<DeviceKey>, String> {
    if !enabled {
        return Ok(None);
    }
    // A first manual connection may race with directory registration.
    // Serialize read/create so that both use the same persistent identity.
    static IDENTITY: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = IDENTITY.lock().map_err(|_| LOCKED)?;
    let entry = Entry::new("com.irisdesk.desktop", "device-ed25519-v1").map_err(|_| LOCKED)?;
    load_or_create(&entry).map(Some)
}

fn load_or_create(entry: &Entry) -> Result<DeviceKey, String> {
    let bytes = match entry.get_secret() {
        Ok(bytes) => Zeroizing::new(bytes),
        Err(Error::NoEntry) => {
            let mut seed = Zeroizing::new([0u8; 32]);
            getrandom::fill(&mut *seed).map_err(|_| "系统随机数不可用")?;
            entry.set_secret(&*seed).map_err(|_| LOCKED)?;
            // Confirm that the new identity will survive a new session.
            Zeroizing::new(entry.get_secret().map_err(|_| LOCKED)?)
        }
        Err(_) => return Err(LOCKED.into()),
    };
    let seed = bytes.as_slice().try_into().map_err(|_| MALFORMED)?;
    Ok(DeviceKey::from_seed(seed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_the_same_identity_and_never_overwrites_an_invalid_entry() {
        let entry = Entry::new_with_credential(Box::<keyring::mock::MockCredential>::default());
        let first = load_or_create(&entry).unwrap().id();
        assert_eq!(first, load_or_create(&entry).unwrap().id());
        entry.set_secret(&[9; 12]).unwrap();
        assert!(load_or_create(&entry).is_err());
        assert_eq!(entry.get_secret().unwrap(), vec![9; 12]);
        assert!(local_key(false).unwrap().is_none());
    }
}

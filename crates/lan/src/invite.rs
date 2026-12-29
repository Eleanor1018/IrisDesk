use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use zeroize::Zeroizing;

const PREFIX: &str = "iris-lan-v1.";
const INVALID: &str = "局域网邀请无效，请重新复制完整的邀请";
const PORT_KEY_LEN: usize = 2 + 32;
const V4_LEN: usize = ((4 + PORT_KEY_LEN) * 8).div_ceil(6);
const V6_LEN: usize = ((16 + PORT_KEY_LEN) * 8).div_ceil(6);

pub(crate) fn permitted(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4 == Ipv4Addr::LOCALHOST,
        // Never dial public, mapped, or link-local (interface-scoped) targets.
        IpAddr::V6(v6) => v6.is_unique_local(),
    }
}

// Prefer Ethernet or Wi-Fi over bridges or virtual adapters. Keep IPv4 on
// dual-stack LANs so older clients can still use the invitation.
fn preference(name: &str, ip: IpAddr) -> Option<(bool, bool)> {
    if !permitted(ip) || ip.is_loopback() {
        return None;
    }
    let name = name.to_lowercase();
    let common = ["en", "eth", "wl", "wi-fi", "以太网", "无线"]
        .iter()
        .any(|prefix| name.starts_with(prefix));
    Some((!common, ip.is_ipv6()))
}

pub fn local_ip() -> Result<IpAddr, String> {
    if_addrs::get_if_addrs()
        .map_err(|_| "无法读取本机网卡")?
        .into_iter()
        .filter(|i| i.is_oper_up() && !i.is_p2p())
        .filter_map(|i| Some((preference(&i.name, i.ip())?, i.index, i.ip())))
        .min()
        .map(|(_, _, ip)| ip)
        .ok_or_else(|| "未找到可用的局域网私有地址，请连接 Wi-Fi 或以太网".into())
}

// This is a bearer capability. Do not implement Debug or include it in errors.
pub(crate) struct Invitation {
    pub endpoint: SocketAddr,
    pub key: Zeroizing<[u8; 32]>,
}

impl Invitation {
    pub fn new(endpoint: SocketAddr) -> Result<Self, String> {
        let mut key = Zeroizing::new([0; 32]);
        getrandom::fill(&mut *key).map_err(|_| "无法生成安全的邀请密钥")?;
        Ok(Self { endpoint, key })
    }

    pub fn encode(&self) -> String {
        let mut bytes = Zeroizing::new(Vec::with_capacity(16 + PORT_KEY_LEN));
        match self.endpoint.ip() {
            IpAddr::V4(v4) => bytes.extend_from_slice(&v4.octets()),
            IpAddr::V6(v6) => bytes.extend_from_slice(&v6.octets()),
        }
        bytes.extend_from_slice(&self.endpoint.port().to_be_bytes());
        bytes.extend_from_slice(&*self.key);
        let mut out = String::with_capacity(PREFIX.len() + V6_LEN);
        out.push_str(PREFIX);
        URL_SAFE_NO_PAD.encode_string(&bytes[..], &mut out);
        out
    }

    pub fn parse(input: &str) -> Result<Self, String> {
        // The exact unpadded lengths distinguish families without changing
        // a single byte of the original IPv4 format.
        let data = input.strip_prefix(PREFIX).ok_or(INVALID)?;
        let ip_len = match data.len() {
            V4_LEN => 4,
            V6_LEN => 16,
            _ => return Err(INVALID.into()),
        };
        let mut bytes = Zeroizing::new([0; 16 + PORT_KEY_LEN]);
        let n = URL_SAFE_NO_PAD
            .decode_slice(data, &mut *bytes)
            .map_err(|_| INVALID)?;
        if n != ip_len + PORT_KEY_LEN {
            return Err(INVALID.into());
        }
        let (addr, tail) = bytes[..n].split_at(ip_len);
        let ip = match addr {
            &[a, b, c, d] => IpAddr::V4(Ipv4Addr::new(a, b, c, d)),
            _ => IpAddr::V6(Ipv6Addr::from(
                <[u8; 16]>::try_from(addr).map_err(|_| INVALID)?,
            )),
        };
        let port = u16::from_be_bytes([tail[0], tail[1]]);
        if !permitted(ip) || port < 1024 {
            return Err(INVALID.into());
        }
        let mut key = Zeroizing::new([0; 32]);
        key.copy_from_slice(&tail[2..]);
        Ok(Self {
            endpoint: SocketAddr::new(ip, port),
            key,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_lan_preference_keeps_legacy_dual_stack_clients() {
        let v4 = "10.0.0.2".parse().unwrap();
        let v6 = "fd12:3456::2".parse().unwrap();
        let ula = preference("en0", v6).unwrap();
        assert!(preference("en0", v4).unwrap() < ula);
        assert!(ula < preference("bridge0", v4).unwrap());
        assert_eq!(preference("lo0", Ipv4Addr::LOCALHOST.into()), None);
        assert_eq!(preference("en0", "fe80::2".parse().unwrap()), None);
    }

    #[test]
    fn v1_wire_compatibility_and_ipv6_roundtrip() {
        for (addr, data) in [
            (
                "192.168.2.5:34567",
                "wKgCBYcHAAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8",
            ),
            (
                "[fd12:3456::5]:34567",
                "_RI0VgAAAAAAAAAAAAAABYcHAAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8",
            ),
        ] {
            let code = format!("{PREFIX}{data}");
            let parsed = Invitation::parse(&code).unwrap();
            assert_eq!(parsed.endpoint.to_string(), addr);
            assert_eq!(*parsed.key, std::array::from_fn(|i| i as u8));
            assert_eq!(parsed.encode(), code);
        }
    }

    #[test]
    fn rejects_unroutable_public_and_reserved_targets() {
        for addr in [
            "0.0.0.0:51234",
            "127.1.2.3:51234",
            "8.8.8.8:51234",
            "169.254.1.2:51234",
            "224.0.0.1:51234",
            "10.0.0.1:0",
            "192.168.0.1:443",
            "172.32.0.1:51234",
            "[::]:51234",
            "[::1]:51234",
            "[::ffff:192.168.1.1]:51234",
            "[fe80::1]:51234",
            "[ff02::1]:51234",
            "[2001:db8::1]:51234",
            "[fd12::1]:443",
        ] {
            let invite = Invitation::new(addr.parse().unwrap()).unwrap();
            assert!(Invitation::parse(&invite.encode()).is_err());
        }
    }

    #[test]
    fn strict_encoding_and_no_credential_echo() {
        for addr in ["172.16.2.1:45678", "[fd12:3456::1]:45678"] {
            let code = Invitation::new(addr.parse().unwrap()).unwrap().encode();
            for bad in [
                format!("{code}="),
                code[..code.len() - 1].to_owned(),
                code.replace(PREFIX, "iris-lan-v2."),
                format!("{PREFIX}{}", "#".repeat(code.len() - PREFIX.len())),
            ] {
                assert_eq!(Invitation::parse(&bad).err().as_deref(), Some(INVALID));
            }
        }
    }
}

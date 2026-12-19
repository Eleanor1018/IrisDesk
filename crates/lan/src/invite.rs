use std::net::{IpAddr, Ipv4Addr, SocketAddrV4};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use zeroize::Zeroizing;

const PREFIX: &str = "iris-lan-v1.";
const INVALID: &str = "局域网邀请无效，请重新复制完整的邀请";
const BINARY_LEN: usize = 4 + 2 + 32;
const ENCODED_LEN: usize = (BINARY_LEN * 8).div_ceil(6);

pub(crate) fn permitted(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip == Ipv4Addr::LOCALHOST
}

/// Prefer Ethernet or Wi-Fi over bridges or virtual adapters. Never fall back
/// to a wildcard, a public interface, or loopback for automatic selection.
pub fn local_ip() -> Result<Ipv4Addr, String> {
    if_addrs::get_if_addrs()
        .map_err(|_| "无法读取本机网卡")?
        .into_iter()
        .filter(|i| i.is_oper_up() && !i.is_p2p())
        .filter_map(|i| match i.ip() {
            IpAddr::V4(ip) if ip.is_private() => {
                let name = i.name.to_lowercase();
                let common = ["en", "eth", "wl", "wi-fi", "以太网", "无线"]
                    .iter()
                    .any(|prefix| name.starts_with(prefix));
                Some((!common, i.index, ip))
            }
            _ => None,
        })
        .min()
        .map(|(_, _, ip)| ip)
        .ok_or_else(|| "未找到可用的局域网 IPv4 地址，请连接 Wi-Fi 或以太网".into())
}

// This is a bearer capability. Do not implement Debug or include it in errors.
pub(crate) struct Invitation {
    pub endpoint: SocketAddrV4,
    pub key: Zeroizing<[u8; 32]>,
}

impl Invitation {
    pub fn new(endpoint: SocketAddrV4) -> Result<Self, String> {
        let mut key = Zeroizing::new([0; 32]);
        getrandom::fill(&mut *key).map_err(|_| "无法生成安全的邀请密钥")?;
        Ok(Self { endpoint, key })
    }

    pub fn encode(&self) -> String {
        let mut bytes = Zeroizing::new([0; BINARY_LEN]);
        bytes[..4].copy_from_slice(&self.endpoint.ip().octets());
        bytes[4..6].copy_from_slice(&self.endpoint.port().to_be_bytes());
        bytes[6..].copy_from_slice(&*self.key);
        let mut out = String::with_capacity(PREFIX.len() + ENCODED_LEN);
        out.push_str(PREFIX);
        URL_SAFE_NO_PAD.encode_string(&bytes[..], &mut out);
        out
    }

    pub fn parse(input: &str) -> Result<Self, String> {
        let data = input.strip_prefix(PREFIX).ok_or(INVALID)?;
        if data.len() != ENCODED_LEN {
            return Err(INVALID.into());
        }
        let mut bytes = Zeroizing::new([0; BINARY_LEN]);
        let n = URL_SAFE_NO_PAD
            .decode_slice(data, &mut *bytes)
            .map_err(|_| INVALID)?;
        let ip = Ipv4Addr::new(bytes[0], bytes[1], bytes[2], bytes[3]);
        let port = u16::from_be_bytes([bytes[4], bytes[5]]);
        if n != BINARY_LEN || !permitted(ip) || port < 1024 {
            return Err(INVALID.into());
        }
        let mut key = Zeroizing::new([0; 32]);
        key.copy_from_slice(&bytes[6..]);
        Ok(Self {
            endpoint: SocketAddrV4::new(ip, port),
            key,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unroutable_public_and_reserved_targets() {
        for (ip, port) in [
            ([0, 0, 0, 0], 51234),
            ([127, 1, 2, 3], 51234),
            ([8, 8, 8, 8], 51234),
            ([169, 254, 1, 2], 51234),
            ([224, 0, 0, 1], 51234),
            ([10, 0, 0, 1], 0),
            ([192, 168, 0, 1], 443),
            ([172, 32, 0, 1], 51234),
        ] {
            let invite = Invitation::new(SocketAddrV4::new(ip.into(), port)).unwrap();
            assert!(Invitation::parse(&invite.encode()).is_err());
        }
    }

    #[test]
    fn strict_encoding_and_no_credential_echo() {
        let a = Invitation::new("172.16.2.1:45678".parse().unwrap()).unwrap();
        let code = a.encode();
        assert_eq!(Invitation::parse(&code).unwrap().encode(), code);
        for bad in [
            format!("{code}="),
            code[..code.len() - 1].to_owned(),
            code.replace(PREFIX, "iris-lan-v2."),
            format!("{PREFIX}{}", "#".repeat(ENCODED_LEN)),
        ] {
            assert_eq!(Invitation::parse(&bad).err().as_deref(), Some(INVALID));
        }
    }
}

//! CrossDesk WSS signaling adapter. One Login belongs to one MiniRTC peer.
//! Treat invite codes, join targets and raw signaling messages as secrets.
#![forbid(unsafe_code)]

mod invite;
mod login;

pub use invite::{target, InviteUpdate, EXPIRED};
pub use login::Login;
use url::Url;

const ADDRESS_ERROR: &str = "请输入有效的 wss:// 信令地址，不含凭据、查询参数或片段。";

/// Check before persisting an address, and again before passing it to MiniRTC.
/// TLS and platform certificate verification are performed by MiniRTC.
pub fn endpoint(input: &str) -> Result<String, String> {
    if input.len() > 250
        || input.contains(['\\', '@', '?', '#'])
        || input.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(ADDRESS_ERROR.into());
    }
    let (scheme, rest) = input.split_once("://").ok_or(ADDRESS_ERROR)?;
    let authority = rest.split('/').next().ok_or(ADDRESS_ERROR)?;
    if !scheme.eq_ignore_ascii_case("wss")
        || authority.is_empty()
        || authority.ends_with(':')
        || authority.contains('%')
    {
        return Err(ADDRESS_ERROR.into());
    }
    let url = Url::parse(input).map_err(|_| ADDRESS_ERROR)?;
    let host = url.host_str().ok_or(ADDRESS_ERROR)?;
    let port = url.port_or_known_default().ok_or(ADDRESS_ERROR)?;
    let path = if url.path() == "/" { "" } else { url.path() };
    let address = format!("wss://{host}:{port}{path}");
    if port == 0 || address.len() > 250 {
        return Err(ADDRESS_ERROR.into());
    }
    Ok(address)
}

fn valid_id(id: &str) -> bool {
    id.len() == 9 && id.bytes().all(|c| c.is_ascii_digit())
}

fn parse(message: &[u8]) -> Result<serde_json::Value, String> {
    serde_json::from_slice(message).map_err(|_| "信令消息格式错误。".into())
}

#[cfg(test)]
mod tests;

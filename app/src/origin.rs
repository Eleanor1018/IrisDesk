//! Keep commands and the consent UI inside the bundled management webview.
pub fn allowed(url: &tauri::Url) -> bool {
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    if cfg!(debug_assertions)
        && url.scheme() == "http"
        && url.host_str() == Some("localhost")
        && url.port() == Some(1420)
    {
        return true;
    }
    matches!(
        (url.scheme(), url.host_str(), url.port()),
        ("tauri", Some("localhost"), None) | ("http" | "https", Some("tauri.localhost"), None)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_external_navigation() {
        for url in [
            "https://tauri.localhost.example.org/",
            "https://tauri.localhost@other.com/",
            "https://example.org",
            "file:///tmp/other.html",
            "http://localhost:8080",
            "tauri://untrusted/",
        ] {
            assert!(!allowed(&url.parse().unwrap()));
        }
        for url in [
            "tauri://localhost",
            "http://tauri.localhost/",
            "https://tauri.localhost/#settings",
        ] {
            assert!(allowed(&url.parse().unwrap()));
        }
    }
}

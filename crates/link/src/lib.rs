//! Shared by desktop and native mobile clients. No windowing, storage, or OS credentials.
#[cfg(any(target_os = "macos", windows, target_os = "linux"))]
pub mod detail;
mod direct;
pub mod model;
pub mod native;
pub mod transport;
use iris_protocol as protocol;

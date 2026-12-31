//! Shared by desktop and native mobile clients. No windowing, storage, or OS credentials.
mod direct;
pub mod model;
pub mod native;
mod stats;
pub mod transport;
use iris_protocol as protocol;

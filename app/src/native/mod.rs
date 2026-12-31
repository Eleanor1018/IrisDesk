//! Callbacks retain or copy borrowed data before returning. No pointers cross IPC.
pub mod audio;
mod capture;
mod view;
pub use capture::Capture;
#[cfg(debug_assertions)]
pub use iris_link::native::Peer;
pub use iris_link::native::{CapturedFrame, Frame, Latest};
pub use view::{Feedback, View};

pub use crate::desktop::{request_attention, sharing, show_tools};

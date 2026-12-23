//! A sender or player belongs to one approved connection. No borrowed Rust
//! buffers cross the worker boundary and dropping either closes its device.
use std::{ffi::c_void, ptr::NonNull};

const MAX_PACKET: usize = 512;

extern "C" {
    fn iris_audio_init();
    fn iris_audio_sender() -> *mut c_void;
    fn iris_audio_poll(handle: *mut c_void, out: *mut u8, capacity: i32) -> i32;
    fn iris_audio_stop(handle: *mut c_void);
    fn iris_audio_player() -> *mut c_void;
    fn iris_audio_push(handle: *mut c_void, data: *const u8, len: i32) -> i32;
    fn iris_audio_close(handle: *mut c_void);
}

/// Called by Tauri on the main thread. Does not open the output device.
pub fn prepare_playback() {
    unsafe { iris_audio_init() }
}

pub struct Sender(NonNull<c_void>);

impl Sender {
    pub fn new() -> Result<Self, String> {
        NonNull::new(unsafe { iris_audio_sender() })
            .map(Self)
            .ok_or_else(|| "无法开启系统声音共享".into())
    }

    /// One 20 ms Opus packet at most. None means the source is starting or idle.
    pub fn poll(&mut self) -> Result<Option<Vec<u8>>, String> {
        let mut data = [0; MAX_PACKET];
        let len = unsafe { iris_audio_poll(self.0.as_ptr(), data.as_mut_ptr(), MAX_PACKET as i32) };
        match usize::try_from(len) {
            Ok(0) => Ok(None),
            Ok(n) if n <= MAX_PACKET => Ok(Some(data[..n].to_vec())),
            _ => Err("系统声音采集失败，请检查音频输出设备".into()),
        }
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        unsafe { iris_audio_stop(self.0.as_ptr()) }
    }
}

pub struct Player(NonNull<c_void>);

impl Player {
    pub fn new() -> Result<Self, String> {
        NonNull::new(unsafe { iris_audio_player() })
            .map(Self)
            .ok_or_else(|| "无法打开本机音频输出设备".into())
    }

    pub fn push(&mut self, packet: &[u8]) -> Result<(), String> {
        if packet.is_empty() || packet.len() > MAX_PACKET {
            return Err("系统声音数据无效".into());
        }
        match unsafe { iris_audio_push(self.0.as_ptr(), packet.as_ptr(), packet.len() as i32) } {
            0 => Ok(()),
            _ => Err("无法播放对方的系统声音".into()),
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe { iris_audio_close(self.0.as_ptr()) }
    }
}

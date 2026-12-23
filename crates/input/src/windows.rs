//! Keep the E0 prefix from the USB mapping, including right modifiers and
//! keypad Enter. SendInput accepts each UTF-16 unit as its own up/down pair.

use super::Result;
use std::mem::size_of;
use windows_sys::Win32::{
    System::{
        StationsAndDesktops::{GetThreadDesktop, GetUserObjectInformationW, UOI_IO},
        Threading::GetCurrentThreadId,
    },
    UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
        KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, KEYEVENTF_UNICODE,
    },
};

pub(super) fn check_desktop() -> Result<()> {
    let mut active = 0i32;
    // SAFETY: GetThreadDesktop returns a borrowed handle, and UOI_IO writes a
    // BOOL to the supplied output. Never attach to the secure input desktop.
    let ok = unsafe {
        let desktop = GetThreadDesktop(GetCurrentThreadId());
        !desktop.is_null()
            && GetUserObjectInformationW(
                desktop,
                UOI_IO,
                (&raw mut active).cast(),
                size_of::<i32>() as u32,
                std::ptr::null_mut(),
            ) != 0
    };
    if !ok || active == 0 {
        return Err("当前桌面已锁定或切换，停止远程操作".into());
    }
    Ok(())
}

fn keyboard(scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wScan: scan,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

fn send(events: &[INPUT]) -> Result<()> {
    // SAFETY: each element is an initialized INPUT_KEYBOARD. A bounded IME
    // commit or a single scan always fits the API's u32 event count.
    let count = unsafe {
        SendInput(
            events.len() as u32,
            events.as_ptr(),
            size_of::<INPUT>() as i32,
        )
    };
    if count as usize != events.len() {
        return Err("Windows 拒绝了键盘输入".into());
    }
    Ok(())
}

pub(super) fn motion(x: i32, y: i32) -> Result<()> {
    use windows_sys::Win32::UI::WindowsAndMessaging::SetPhysicalCursorPos;
    // SAFETY: the caller checked that our desktop is active. The DXGI output
    // rectangle uses physical desktop pixels, including negative origins.
    if unsafe { SetPhysicalCursorPos(x, y) } == 0 {
        return Err("Windows 无法移动指针".into());
    }
    Ok(())
}

pub(super) fn key(scan: u16, down: bool) -> Result<()> {
    let mut flags = KEYEVENTF_SCANCODE;
    if scan >> 8 == 0xe0 {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if !down {
        flags |= KEYEVENTF_KEYUP;
    }
    send(&[keyboard(scan & 0xff, flags)])
}

pub(super) fn commit(text: &str) -> Result<()> {
    let mut events = Vec::with_capacity(text.len() * 2);
    for unit in text.encode_utf16() {
        events.push(keyboard(unit, KEYEVENTF_UNICODE));
        events.push(keyboard(unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
    }
    send(&events)
}

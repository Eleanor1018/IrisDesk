//! Input for a single locally approved session on the current interactive desktop.
//! Create on the session thread after consent. Drop on revocation or display change.

use keycode::KeyMap;

#[cfg(not(target_os = "macos"))]
mod desktop;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Control {
    Key { usb: u16, scan: u16 },
    Button(u8),
}

impl Control {
    fn forwards_repeat(self) -> bool {
        // X11 handles held keys on the server. Forward the viewer's repeat
        // cadence on Mac and Windows, excluding locks and sided modifiers.
        match self {
            Self::Key { usb, .. } => {
                cfg!(any(windows, target_os = "macos")) && !matches!(usb, 57 | 71 | 83 | 224..=231)
            }
            Self::Button(_) => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Event<'a> {
    Change(Control, bool),
    Motion(i32, i32),
    Scroll(i32, i32),
    Text(&'a str),
}

trait Device {
    fn send(&mut self, event: Event<'_>, held: &[Control]) -> Result<()>;
}

/// A pressed key belongs to this session until its release succeeds.
pub struct Input {
    device: Box<dyn Device>,
    size: (i32, i32),
    origin: (i32, i32),
    held: Vec<Control>,
    swap_ctrl: bool,
}

impl Input {
    /// Never prompts for permissions or tries to switch desktops.
    pub fn new() -> Result<Self> {
        #[cfg(target_os = "macos")]
        let (device, size) = macos::open()?;
        #[cfg(not(target_os = "macos"))]
        let (device, size) = desktop::open()?;

        if size.0 < 2 || size.1 < 2 {
            return Err("主屏幕尺寸不可用".into());
        }
        Ok(Self {
            device: Box::new(device),
            size,
            origin: (0, 0),
            held: Vec::new(),
            swap_ctrl: false,
        })
    }

    /// Call at handshake. Across platforms left Command and Ctrl trade places.
    /// Right Ctrl always stays Ctrl, including in terminals.
    pub fn set_remote_mac(&mut self, remote_mac: bool) {
        let swap = remote_mac != cfg!(target_os = "macos");
        if swap != self.swap_ctrl {
            self.release_all();
            if self.held.is_empty() {
                self.swap_ctrl = swap;
            }
        }
    }

    /// SDL3 scancodes on USB keyboard page 0x07 only. Unmapped keys are inert.
    pub fn key(&mut self, code: u16, down: bool) -> Result<()> {
        let Some(key) = map_key(code, self.swap_ctrl) else {
            return Ok(());
        };
        self.change(key, down)
    }

    /// Host-defined HID chord, independent of the viewer's Ctrl/Command
    /// translation. Resolve the entire chord before emitting its first key.
    pub fn shortcut(&mut self, codes: &[u16]) -> Result<()> {
        let keys = codes
            .iter()
            .map(|&code| map_key(code, false))
            .collect::<Option<Vec<_>>>()
            .ok_or("当前系统不支持此快捷键")?;
        self.pause()?;
        let pressed = keys.into_iter().try_for_each(|key| self.change(key, true));
        // Release successful presses even if a later press failed. As for a
        // normal input error, retain failed releases for a retry on drop.
        let released = self.pause();
        pressed.and(released)
    }

    /// Committed IME text only. Navigation, tab and enter travel as key events.
    /// A valid but unrepresentable commit returns false without touching the
    /// keyboard. Errors from the device or release barrier remain terminal.
    pub fn text(&mut self, text: &str) -> Result<bool> {
        if text.is_empty() {
            return Ok(true);
        }
        validate_commit(text)?;
        #[cfg(target_os = "macos")]
        if !macos::can_commit(text) {
            return Ok(false);
        }
        // Do not turn a text commit into a shortcut, even across mode changes.
        if self
            .held
            .iter()
            .any(|key| matches!(key, Control::Key { usb: 224..=231, .. }))
        {
            self.release_all();
            if !self.held.is_empty() {
                return Err("无法释放修饰键".into());
            }
        }
        self.send(Event::Text(text))?;
        Ok(true)
    }

    /// Bind the normalized pointer to a captured display's desktop rectangle.
    /// Coordinates come from the local capture backend, never from the peer.
    /// Release any drag on the old display before changing its coordinate space.
    pub fn select_display(&mut self, x: i32, y: i32, width: i32, height: i32) -> Result<()> {
        if width < 2
            || height < 2
            || x.checked_add(width - 1).is_none()
            || y.checked_add(height - 1).is_none()
        {
            return Err("显示器坐标无效".into());
        }
        self.release_all();
        if !self.held.is_empty() {
            return Err("无法释放上一块屏幕的按键".into());
        }
        self.origin = (x, y);
        self.size = (width, height);
        Ok(())
    }

    /// Both ends of the normalized range map to visible pixels / logical points.
    pub fn motion(&mut self, x: u16, y: u16) -> Result<()> {
        let (w, h) = self.size;
        self.send(Event::Motion(
            self.origin.0 + scale(x, w),
            self.origin.1 + scale(y, h),
        ))
    }

    /// 1 left, 2 right, 3 middle. A reliable click carries its own position.
    pub fn button(&mut self, x: u16, y: u16, button: u8, down: bool) -> Result<()> {
        if !(1..=3).contains(&button) {
            return Err("无效的鼠标按键".into());
        }
        let control = Control::Button(button);
        if self.held.contains(&control) == down {
            return Ok(());
        }
        // Even if positioning failed, never strand a held mouse button.
        let moved = self.motion(x, y);
        if !down || moved.is_ok() {
            self.change(control, down)?;
        }
        moved
    }

    /// Positive values scroll right and down. Cap work per packet on XTEST.
    pub fn scroll(&mut self, x: i32, y: i32) -> Result<()> {
        if x == 0 && y == 0 {
            return Ok(());
        }
        self.send(Event::Scroll(x.clamp(-32, 32), y.clamp(-32, 32)))
    }

    /// A local confirmation must not inherit an injected key or drag.
    pub fn pause(&mut self) -> Result<()> {
        self.release_all();
        if self.held.is_empty() {
            Ok(())
        } else {
            Err("未能释放全部按键，请重试".into())
        }
    }

    /// Release in reverse order, trying every control even after a failure.
    /// Failed releases remain tracked for another attempt on drop.
    pub fn release_all(&mut self) {
        for index in (0..self.held.len()).rev() {
            let _ = self.change(self.held[index], false);
        }
    }

    fn change(&mut self, control: Control, down: bool) -> Result<()> {
        let index = self.held.iter().position(|&item| item == control);
        if index.is_some() == down {
            // Repeated downs share the original press's single pending up.
            if down && control.forwards_repeat() {
                return self.send(Event::Change(control, true));
            }
            return Ok(());
        }
        self.send(Event::Change(control, down))?;
        if let Some(index) = index {
            self.held.remove(index);
        } else {
            self.held.push(control);
        }
        Ok(())
    }

    fn send(&mut self, event: Event<'_>) -> Result<()> {
        self.device.send(event, &self.held)
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        self.release_all();
    }
}

fn scale(value: u16, extent: i32) -> i32 {
    let max = i64::from(u16::MAX);
    ((i64::from(value) * i64::from(extent - 1) + max / 2) / max) as i32
}

/// Validate the whole commit before a backend emits any Unicode scalar.
pub fn validate_commit(text: &str) -> Result<()> {
    if text.len() > 255 || text.chars().any(char::is_control) {
        return Err("无效的输入法提交".into());
    }
    Ok(())
}

fn keyboard_usage(code: u16, swap_ctrl: bool) -> Option<u16> {
    // Do not treat reserved usages, power or SDL consumer/media keys as scans.
    Some(match code {
        224 if swap_ctrl => 227,
        227 if swap_ctrl => 224,
        4..=101 | 103..=115 | 135..=152 | 224..=231 => code,
        _ => return None,
    })
}

/// The RemoteDesktop portal accepts Linux evdev codes, without the XKB offset.
pub fn portal_keycode(code: u16, remote_mac: bool) -> Option<u16> {
    let usb = keyboard_usage(code, remote_mac)?;
    let key = KeyMap::from_usb_code(7, usb).ok()?;
    (1..=247).contains(&key.evdev).then_some(key.evdev)
}

fn map_key(code: u16, swap_ctrl: bool) -> Option<Control> {
    let usb = keyboard_usage(code, swap_ctrl)?;
    let key = KeyMap::from_usb_code(7, usb).ok()?;
    #[cfg(target_os = "macos")]
    let scan = (key.mac != 0xffff).then_some(key.mac)?;
    #[cfg(windows)]
    let scan = matches!(key.win, 1..=0x7f | 0xe001..=0xe07f).then_some(key.win)?;
    #[cfg(target_os = "linux")]
    let scan = (8..=255).contains(&key.xkb).then_some(key.xkb)?;
    Some(Control::Key { usb, scan })
}

#[cfg(test)]
mod tests;

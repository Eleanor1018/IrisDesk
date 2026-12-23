//! Enigo provides the XTEST and Windows pointer backends.

use super::{Control, Device, Event, Result};
use enigo::{Axis, Button, Direction, Enigo, Mouse, Settings};
#[cfg(target_os = "linux")]
use enigo::{Coordinate, Keyboard};

const UNAVAILABLE: &str = "无法访问当前桌面";
const FAILED: &str = "系统拒绝了输入事件";

pub(super) fn open() -> Result<(impl Device, (i32, i32))> {
    #[cfg(windows)]
    super::windows::check_desktop()?;
    #[cfg(target_os = "linux")]
    let size = root_size()?;

    let enigo = Enigo::new(&Settings {
        open_prompt_to_get_permissions: false,
        ..Settings::default()
    })
    .map_err(|_| UNAVAILABLE)?;

    #[cfg(windows)]
    let size = enigo.main_display().map_err(|_| UNAVAILABLE)?;
    Ok((enigo, size))
}

#[cfg(target_os = "linux")]
fn root_size() -> Result<(i32, i32)> {
    use x11rb::connection::Connection;
    if std::env::var_os("WAYLAND_DISPLAY").is_some()
        || std::env::var_os("WAYLAND_SOCKET").is_some()
        || std::env::var("XDG_SESSION_TYPE").is_ok_and(|s| s.eq_ignore_ascii_case("wayland"))
    {
        return Err("Wayland 输入需要本次系统授权".into());
    }
    // Match the captured X11 root. The first available RandR mode may not
    // be active, and need not span all connected displays.
    let (connection, index) = x11rb::connect(None).map_err(|_| UNAVAILABLE)?;
    // Enigo's XTEST motion uses root=None (the pointer's current root).
    // Multiple RandR monitors on this root are fine, but on a legacy
    // multi-root server clicks could reach an entirely unshared screen.
    if connection.setup().roots.len() != 1 {
        return Err("此 X11 会话有多个独立根窗口，请使用仅观看模式".into());
    }
    let screen = connection.setup().roots.get(index).ok_or(UNAVAILABLE)?;
    let (w, h) = (screen.width_in_pixels, screen.height_in_pixels);
    if w > 32768 || h > 32768 {
        return Err("屏幕尺寸超出了 XTEST 的坐标范围".into());
    }
    Ok((w.into(), h.into()))
}

fn direction(down: bool) -> Direction {
    if down {
        Direction::Press
    } else {
        Direction::Release
    }
}

impl Device for Enigo {
    fn send(&mut self, event: Event<'_>, _: &[Control]) -> Result<()> {
        #[cfg(windows)]
        super::windows::check_desktop()?;
        match event {
            #[cfg(target_os = "linux")]
            Event::Change(Control::Key { scan, .. }, down) => self.raw(scan, direction(down)),
            #[cfg(target_os = "linux")]
            Event::Text(text) => self.text(text),
            #[cfg(windows)]
            Event::Change(Control::Key { scan, .. }, down) => {
                return super::windows::key(scan, down)
            }
            #[cfg(windows)]
            Event::Text(text) => return super::windows::commit(text),
            Event::Change(Control::Button(button), down) => self.button(
                match button {
                    1 => Button::Left,
                    2 => Button::Right,
                    _ => Button::Middle,
                },
                direction(down),
            ),
            #[cfg(target_os = "linux")]
            Event::Motion(x, y) => self.move_mouse(x, y, Coordinate::Abs),
            // Enigo 0.6.1 maps absolute positions onto the primary monitor only.
            #[cfg(windows)]
            Event::Motion(x, y) => return super::windows::motion(x, y),
            Event::Scroll(x, y) => {
                for (delta, axis) in [(x, Axis::Horizontal), (y, Axis::Vertical)] {
                    if delta != 0 {
                        self.scroll(delta, axis).map_err(|_| FAILED)?;
                    }
                }
                Ok(())
            }
        }
        .map_err(|_| FAILED.into())
    }
}

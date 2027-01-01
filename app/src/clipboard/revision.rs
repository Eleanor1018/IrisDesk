//! A revision distinguishes a fresh Copy from an unchanged clipboard. It is
//! local to one board, never sent to the peer. None means hash-only fallback.

#[cfg(not(target_os = "linux"))]
pub(super) struct Revisions;

#[cfg(not(target_os = "linux"))]
impl Revisions {
    pub(super) fn new() -> Self {
        Self
    }

    #[cfg(target_os = "macos")]
    pub(super) fn read(&mut self) -> Option<u64> {
        // arboard has already opened the general pasteboard on this thread.
        objc2::rc::autoreleasepool(|_| {
            Some(objc2_app_kit::NSPasteboard::generalPasteboard().changeCount() as u64)
        })
    }

    #[cfg(windows)]
    pub(super) fn read(&mut self) -> Option<u64> {
        // SAFETY: no arguments or pointers. Zero means no clipboard access.
        let serial =
            unsafe { windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber() };
        (serial != 0).then_some(u64::from(serial))
    }

    pub(super) fn after_write(&mut self) -> Option<u64> {
        self.read()
    }
}

#[cfg(target_os = "linux")]
use x11rb::{
    connection::Connection,
    protocol::{xfixes, xproto::ConnectionExt, Event},
    rust_connection::RustConnection,
};

#[cfg(target_os = "linux")]
pub(super) struct Revisions {
    listener: Option<RustConnection>,
    serial: SelectionSerial,
}

#[cfg(target_os = "linux")]
impl Revisions {
    pub(super) fn new() -> Self {
        Self {
            listener: listen(),
            serial: SelectionSerial::default(),
        }
    }

    pub(super) fn read(&mut self) -> Option<u64> {
        let listener = self.listener.as_ref()?;
        while let Some(event) = listener.poll_for_event().ok()? {
            if let Event::XfixesSelectionNotify(_) = event {
                self.serial.notified();
            }
        }
        Some(self.serial.value)
    }

    pub(super) fn after_write(&mut self) -> Option<u64> {
        self.serial.wrote();
        self.read()
    }
}

// Match arboard's X11 CLIPBOARD only, never PRIMARY or a portal session.
#[cfg(target_os = "linux")]
fn listen() -> Option<RustConnection> {
    let (conn, screen) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(screen)?.root;
    xfixes::query_version(&conn, 1, 0).ok()?.reply().ok()?;
    let selection = conn
        .intern_atom(false, b"CLIPBOARD")
        .ok()?
        .reply()
        .ok()?
        .atom;
    xfixes::select_selection_input(
        &conn,
        root,
        selection,
        xfixes::SelectionEventMask::SET_SELECTION_OWNER,
    )
    .ok()?
    .check()
    .ok()?;
    Some(conn)
}

// arboard reasserts X11 ownership once per write. Its notifications on this
// separate connection can arrive after several more writes have completed.
#[cfg(any(target_os = "linux", test))]
#[derive(Default)]
struct SelectionSerial {
    pending: u64,
    value: u64,
}

#[cfg(any(target_os = "linux", test))]
impl SelectionSerial {
    fn wrote(&mut self) {
        self.pending += 1;
    }

    fn notified(&mut self) {
        if self.pending > 0 {
            self.pending -= 1;
        } else {
            self.value = self.value.wrapping_add(1);
        }
    }
}

#[test]
fn delayed_x11_ownership_events_do_not_echo_our_writes() {
    let mut serial = SelectionSerial::default();
    serial.wrote();
    serial.wrote();
    serial.notified();
    serial.notified();
    assert_eq!(serial.value, 0);
    serial.notified();
    assert_eq!(serial.value, 1);
}

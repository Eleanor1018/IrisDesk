//! Hold an idle-sleep request only for the lifetime of an approved share.
use std::{
    sync::mpsc::{self, Sender},
    thread::{self, JoinHandle},
};

#[derive(Default)]
#[must_use]
pub struct Guard {
    // Dropping the sole sender wakes the worker, including during unwinding.
    release: Option<Sender<()>>,
    worker: Option<JoinHandle<()>>,
}

impl Guard {
    pub fn new(enabled: bool) -> Self {
        Self::start(enabled, || {
            #[cfg(target_os = "linux")]
            if !idle_policy_allows_request() {
                return None;
            }
            keepawake::Builder::default()
                .app_name("IrisDesk")
                .app_reverse_domain("com.irisdesk.desktop")
                .reason("IrisDesk screen sharing")
                .idle(true)
                .sleep(false)
                .display(false)
                .create()
                .ok()
        })
    }

    // While the sender is alive, a worker can exit only on failure.
    pub fn failed(&self) -> bool {
        self.release.is_some() && self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }

    fn start<T>(enabled: bool, acquire: impl FnOnce() -> Option<T> + Send + 'static) -> Self {
        if !enabled {
            return Self::default();
        }
        // Windows execution state is thread-local. Keep acquisition and release
        // together, and keep a slow Linux system bus off the session thread.
        let (release, stop) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("iris-idle-sleep".into())
            .spawn(move || {
                if stop.try_recv() != Err(mpsc::TryRecvError::Empty) {
                    return;
                }
                if let Some(_request) = acquire() {
                    let _ = stop.recv();
                }
            })
            .ok();
        Self {
            release: Some(release),
            worker,
        }
    }
}

// logind's "idle" inhibitor covers *all* configured IdleAction values, even
// locking. Leave lock, shutdown and unknown policies alone.
#[cfg(target_os = "linux")]
fn idle_policy_allows_request() -> bool {
    use zbus::blocking::{Connection, Proxy};

    let action = Connection::system().and_then(|bus| {
        Proxy::new(
            &bus,
            "org.freedesktop.login1",
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
        )?
        .get_property::<String>("IdleAction")
    });
    action.as_deref().is_ok_and(can_inhibit_idle)
}

#[cfg(any(target_os = "linux", test))]
fn can_inhibit_idle(action: &str) -> bool {
    matches!(
        action,
        "ignore" | "suspend" | "hibernate" | "sleep" | "hybrid-sleep" | "suspend-then-hibernate"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{thread::ThreadId, time::Duration};

    const TIMEOUT: Duration = Duration::from_secs(3);

    #[test]
    fn logind_lock_and_unknown_policies_take_precedence() {
        assert!(can_inhibit_idle("suspend"));
        assert!(can_inhibit_idle("suspend-then-hibernate"));
        assert!(!can_inhibit_idle("lock"));
        assert!(!can_inhibit_idle("poweroff"));
        assert!(!can_inhibit_idle("unknown"));
    }

    struct Request(Sender<ThreadId>);
    impl Drop for Request {
        fn drop(&mut self) {
            self.0.send(thread::current().id()).unwrap();
        }
    }

    #[test]
    fn disabled_skips_the_os_request() {
        let guard = Guard::start::<()>(false, || panic!("unexpected power request"));
        assert!(guard.worker.is_none());
        assert!(!guard.failed());
    }

    #[test]
    fn drop_releases_on_the_acquiring_thread() {
        let (tx, rx) = mpsc::channel();
        let guard = Guard::start(true, move || {
            tx.send(thread::current().id()).unwrap();
            Some(Request(tx))
        });
        let owner = rx.recv_timeout(TIMEOUT).unwrap();
        assert!(!guard.failed());
        assert!(rx.try_recv().is_err());
        drop(guard);
        assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), owner);
    }

    #[test]
    fn stopping_during_acquisition_releases_a_late_request() {
        let (tx, rx) = mpsc::channel();
        let (ready, wait) = mpsc::channel();
        let guard = Guard::start(true, move || {
            tx.send(thread::current().id()).unwrap();
            wait.recv_timeout(TIMEOUT).unwrap();
            Some(Request(tx))
        });
        let owner = rx.recv_timeout(TIMEOUT).unwrap();
        drop(guard);
        ready.send(()).unwrap();
        assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), owner);
    }

    #[test]
    fn unavailable_request_reports_failure() {
        let guard = Guard::start(true, || None::<()>);
        let deadline = std::time::Instant::now() + TIMEOUT;
        while !guard.failed() {
            assert!(std::time::Instant::now() < deadline);
            thread::yield_now();
        }
    }
}

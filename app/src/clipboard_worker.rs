//! The platform clipboard can wait on another application (delayed rendering,
//! X11 selection owners). It must never own the session's heartbeat or input loop.
use crate::{
    clipboard::Clipboard,
    protocol::{Message, Permission},
    tools::{Bus, Revocations},
};
use crossbeam_channel::{bounded, Receiver, Sender, TryRecvError};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard, TryLockError,
    },
    thread,
    time::{Duration, Instant},
};

const INTERVAL: Duration = Duration::from_millis(450);

enum Job {
    Poll,
    Write(String, Instant),
}

pub enum Event {
    Read(Result<Option<Message>, &'static str>),
    Applied(bool),
    Expired,
    Unavailable,
}

#[derive(Clone)]
struct Access {
    stop: Arc<AtomicBool>,
    closed: Arc<AtomicBool>,
    revoked: Arc<Revocations>,
}

impl Access {
    fn active(&self) -> bool {
        !self.closed.load(Ordering::Acquire)
            && !self.stop.load(Ordering::Acquire)
            && !self.revoked.contains(Permission::Clipboard)
    }
}

pub struct Worker {
    access: Access,
    jobs: Sender<Job>,
    replies: Receiver<Event>,
    next_poll: Instant,
    busy: bool,
    superseded: bool,
    pending: Option<(String, Instant)>,
}

// The lock guards only occupancy. A panicked worker leaves no shared
// clipboard state to recover, so a future session may take its empty slot.
fn claim(slot: &Mutex<()>) -> Option<MutexGuard<'_, ()>> {
    match slot.try_lock() {
        Ok(guard) => Some(guard),
        Err(TryLockError::Poisoned(error)) => Some(error.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

impl Worker {
    pub fn open(
        paired: bool,
        bus: Bus,
        stop: Arc<AtomicBool>,
        revoked: Arc<Revocations>,
    ) -> Option<Self> {
        let access = Access {
            stop,
            closed: Arc::default(),
            revoked,
        };
        let (jobs, requests) = bounded(1);
        let (results, replies) = bounded(1);
        let (ready, opened) = bounded(0);
        let owner = access.clone();
        thread::Builder::new()
            .name("iris-clipboard".into())
            .spawn(move || {
                // A hung system call can retain one thread, never a new thread
                // per reconnect. Fail closed until that controller's slot is free.
                let Some(_slot) = claim(&bus.clipboard_lane) else {
                    return;
                };
                if !owner.active() || bus.paused() {
                    return;
                }
                let Ok(mut clipboard) = Clipboard::new(paired) else {
                    return;
                };
                if ready.send(()).is_err() {
                    return;
                }
                while let Ok(job) = requests.recv() {
                    if !owner.active() {
                        break;
                    }
                    let result = match job {
                        Job::Poll if bus.paused() => Event::Read(Ok(None)),
                        Job::Poll => Event::Read(clipboard.poll()),
                        Job::Write(text, received) => {
                            let allowed =
                                || owner.active() && !bus.paused() && received.elapsed() < INTERVAL;
                            Event::Applied(allowed() && clipboard.apply(&text, allowed).is_ok())
                        }
                    };
                    if !owner.active() || results.send(result).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        // Only the initial baseline may delay permission negotiation. Never
        // grant access if an existing selection could look like a fresh copy.
        opened.recv_timeout(INTERVAL).ok()?;
        access.active().then(|| Self {
            access,
            jobs,
            replies,
            next_poll: Instant::now(),
            busy: false,
            superseded: false,
            pending: None,
        })
    }

    // Coalesce copies while the OS is busy. Never queue a backlog of secrets.
    pub fn apply(&mut self, text: String) {
        // A local read started before this inbound copy must not swap
        // the two clipboards, even if the queued write eventually expires.
        self.superseded = self.busy;
        self.pending = Some((text, Instant::now()));
    }

    pub fn tick(&mut self, now: Instant) -> Option<Event> {
        if !self.access.active() {
            return None;
        }
        // A blocked system read must not retain a pending remote copy
        // indefinitely or overwrite a newer local selection on its return.
        if self
            .pending
            .as_ref()
            .is_some_and(|(_, received)| now.saturating_duration_since(*received) >= INTERVAL)
        {
            self.pending = None;
            return Some(Event::Expired);
        }
        let event = if self.busy {
            let event = match self.replies.try_recv() {
                Ok(event) => event,
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => return Some(Event::Unavailable),
            };
            self.busy = false;
            if std::mem::take(&mut self.superseded) && matches!(event, Event::Read(_)) {
                None
            } else {
                Some(event)
            }
        } else {
            None
        };
        let job = if let Some((text, received)) = self.pending.take() {
            Job::Write(text, received)
        } else if now >= self.next_poll {
            self.next_poll = now + INTERVAL;
            Job::Poll
        } else {
            return event;
        };
        if self.jobs.try_send(job).is_err() {
            return Some(Event::Unavailable);
        }
        self.busy = true;
        event
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Do not join a blocked OS request. The owner checks this flag before
        // every job and again before publishing its result.
        self.access.closed.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocked() -> (Worker, Receiver<Job>, Sender<Event>) {
        let (jobs, requests) = bounded(1);
        let (results, replies) = bounded(1);
        let stop = Arc::<AtomicBool>::default();
        let worker = Worker {
            access: Access {
                stop,
                closed: Arc::default(),
                revoked: Arc::default(),
            },
            jobs,
            replies,
            next_poll: Instant::now(),
            busy: true,
            superseded: false,
            pending: None,
        };
        (worker, requests, results)
    }

    #[test]
    fn a_failed_worker_is_reported_and_does_not_lock_out_later_sessions() {
        let (mut worker, _requests, results) = blocked();
        drop(results);
        assert!(matches!(
            worker.tick(Instant::now()),
            Some(Event::Unavailable)
        ));
        let slot = Mutex::new(());
        let _ = std::panic::catch_unwind(|| {
            let _guard = claim(&slot).unwrap();
            panic!("simulated OS worker failure");
        });
        let _new_session = claim(&slot).unwrap();
        assert!(claim(&slot).is_none());
    }

    #[test]
    fn an_incoming_copy_supersedes_an_older_read() {
        let (mut worker, requests, results) = blocked();
        worker.apply("incoming".into());
        results
            .send(Event::Read(Ok(Message::clipboard("old".into()))))
            .unwrap();
        assert!(worker.tick(Instant::now()).is_none());
        assert!(matches!(requests.try_recv(), Ok(Job::Write(text, _)) if text == "incoming"));
    }

    #[test]
    fn a_stalled_read_cannot_replay_an_expired_remote_copy() {
        let (mut worker, requests, results) = blocked();
        worker.apply("old".into());
        worker.apply("new".into());
        let now = Instant::now() + INTERVAL;
        assert!(matches!(worker.tick(now), Some(Event::Expired)));
        results
            .send(Event::Read(Ok(Message::clipboard("late".into()))))
            .unwrap();
        assert!(worker.tick(now).is_none());
        assert!(matches!(requests.try_recv(), Ok(Job::Poll)));
    }

    #[test]
    fn stopping_discards_completed_reads_and_queued_writes() {
        let (mut worker, requests, results) = blocked();
        let stop = worker.access.stop.clone();
        worker.apply("queued".into());
        results
            .send(Event::Read(Ok(Message::clipboard("late".into()))))
            .unwrap();
        stop.store(true, Ordering::Release);
        assert!(worker.tick(Instant::now()).is_none());
        assert!(requests.is_empty());
        let access = worker.access.clone();
        drop(worker);
        stop.store(false, Ordering::Release);
        assert!(!access.active());
    }
}

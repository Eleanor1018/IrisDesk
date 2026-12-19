//! The directory owns only live subscriptions. Never hold its mutex across I/O.
use crate::protocol::{Id, Peers};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::sync::{mpsc, watch};

#[derive(Clone, Default)]
pub struct Directory(Arc<Mutex<HashMap<Id, Device>>>);

struct Device {
    peers: Peers,
    online: watch::Sender<Peers>,
    inbox: mpsc::Sender<Envelope>,
}

pub struct Envelope {
    pub from: Id,
    pub body: String,
}

pub struct Session {
    directory: Directory,
    pub id: Id,
    pub online: watch::Receiver<Peers>,
    pub inbox: mpsc::Receiver<Envelope>,
}

impl Directory {
    pub fn login(&self, id: Id, peers: Peers) -> Session {
        // Dropping the previous sender closes its watch channel atomically
        // with replacement. A stale session cannot remove the new owner.
        let (tx, online) = watch::channel(Peers::new());
        let (mail, inbox) = mpsc::channel(16);
        let mut devices = self.0.lock().unwrap();
        let old = devices.insert(
            id.clone(),
            Device {
                peers,
                online: tx,
                inbox: mail,
            },
        );
        reconcile(&devices, &id, old.map(|d| d.peers).unwrap_or_default());
        Session {
            directory: self.clone(),
            id,
            online,
            inbox,
        }
    }
}

// Visit the old and new subscriptions only. A watch channel coalesces snapshots
// for slow readers, and observers never see a false offline event on takeover.
fn reconcile(devices: &HashMap<Id, Device>, id: &Id, previous: Peers) {
    let current = devices.get(id);
    let mut affected = previous;
    if let Some(device) = current {
        affected.extend(device.peers.iter().cloned());
    }
    let mut online = Peers::new();
    for peer in affected {
        let Some(other) = devices.get(&peer) else {
            continue;
        };
        let visible = current.is_some_and(|d| d.peers.contains(&peer)) && other.peers.contains(id);
        other.online.send_if_modified(|set| {
            if visible {
                set.insert(id.clone())
            } else {
                set.remove(id)
            }
        });
        if visible {
            online.insert(peer);
        }
    }
    if let Some(device) = current {
        device.online.send_if_modified(|set| {
            if *set == online {
                return false;
            }
            *set = online;
            true
        });
    }
}

impl Session {
    // Exactly one watch sender exists, owned by the map. Test liveness under
    // the directory lock before mutating a subscription, routing or leaving.
    pub fn replaced(&self) -> bool {
        self.online.has_changed().is_err()
    }

    pub fn watch(&self, peers: Peers) {
        let mut devices = self.directory.0.lock().unwrap();
        if self.replaced() {
            return;
        }
        if let Some(device) = devices.get_mut(&self.id) {
            let previous = std::mem::replace(&mut device.peers, peers);
            reconcile(&devices, &self.id, previous);
        }
    }

    pub fn route(&self, to: &Id, body: String) -> bool {
        let devices = self.directory.0.lock().unwrap();
        if self.replaced() || !self.online.borrow().contains(to) {
            return false;
        }
        devices.get(to).is_some_and(|device| {
            device
                .inbox
                .try_send(Envelope {
                    from: self.id.clone(),
                    body,
                })
                .is_ok()
        })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let mut devices = self.directory.0.lock().unwrap();
        if self.replaced() {
            return;
        }
        if let Some(device) = devices.remove(&self.id) {
            reconcile(&devices, &self.id, device.peers);
        }
    }
}

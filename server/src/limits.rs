use std::{collections::HashMap, net::IpAddr, time::Duration};
use tokio::time::Instant;

pub struct Window<const MAX: u16, const SECONDS: u64> {
    start: Instant,
    count: u16,
}

impl<const MAX: u16, const SECONDS: u64> Default for Window<MAX, SECONDS> {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            count: 0,
        }
    }
}

impl<const MAX: u16, const SECONDS: u64> Window<MAX, SECONDS> {
    pub fn allow(&mut self) -> bool {
        if self.start.elapsed() >= Duration::from_secs(SECONDS) {
            *self = Self::default();
        }
        if self.count >= MAX {
            return false;
        }
        self.count += 1;
        true
    }
}

#[derive(Default)]
pub struct Admission {
    total: Window<300, 60>,
    sources: HashMap<IpAddr, Window<30, 60>>,
}

impl Admission {
    pub fn allow(&mut self, address: IpAddr) -> bool {
        self.sources
            .retain(|_, v| v.start.elapsed() < Duration::from_secs(60));
        // Check known sources first: one noisy IP must not exhaust the global budget.
        if let Some(source) = self.sources.get_mut(&address) {
            return source.allow() && self.total.allow();
        }
        if !self.total.allow() {
            return false;
        }
        self.sources.entry(address).or_default().allow()
    }
}

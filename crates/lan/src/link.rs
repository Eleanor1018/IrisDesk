use std::{
    collections::VecDeque,
    io::{Read, Write},
    net::{Shutdown, TcpStream},
    time::{Duration, Instant},
};

use super::{retryable, CLOSED};

const TAG: usize = 16;
const PREFIX: usize = 2;
const MAX_PENDING: usize = 4 * (u16::MAX as usize + PREFIX);
const STALL_LIMIT: Duration = Duration::from_secs(10);

/// Maximum plaintext bytes in one signaling message.
pub const MAX_MESSAGE: usize = u16::MAX as usize - TAG;

/// A nonblocking, ordered record channel. Keep calling poll even if this side
/// currently only sends. Any error terminates the channel and its Noise state.
pub struct Link {
    socket: TcpStream,
    cipher: snow::TransportState,
    session: String,
    local: String,
    remote: String,
    closed: bool,
    outgoing: VecDeque<u8>,
    incoming: Vec<u8>,
    filled: usize,
    partial_since: Option<Instant>,
    blocked_since: Option<Instant>,
}

impl Link {
    pub(super) fn new(
        socket: TcpStream,
        cipher: snow::TransportState,
        session: String,
    ) -> Result<Self, String> {
        let local = socket.local_addr().map_err(|_| CLOSED)?.ip().to_string();
        let remote = socket.peer_addr().map_err(|_| CLOSED)?.ip().to_string();
        Ok(Self {
            socket,
            cipher,
            session,
            local,
            remote,
            closed: false,
            outgoing: VecDeque::new(),
            incoming: vec![0; PREFIX],
            filled: 0,
            partial_since: None,
            blocked_since: None,
        })
    }

    pub fn local(&self) -> String {
        self.local.clone()
    }
    pub fn remote(&self) -> String {
        self.remote.clone()
    }
    pub fn session(&self) -> String {
        self.session.clone()
    }

    fn abort<T>(&mut self, message: &str) -> Result<T, String> {
        self.closed = true;
        let _ = self.socket.shutdown(Shutdown::Both);
        Err(message.into())
    }

    /// Queue a complete non-empty record. A slow peer cannot grow the queue
    /// beyond four maximum-sized records. No silent drops or retries by callers.
    pub fn send(&mut self, data: &[u8]) -> Result<(), String> {
        self.flush()?;
        if data.is_empty() || data.len() > MAX_MESSAGE {
            return self.abort("局域网信令长度无效");
        }
        let size = data.len() + TAG;
        if self.outgoing.len() + PREFIX + size > MAX_PENDING {
            return self.abort("对端未及时读取局域网信令");
        }
        let header = (size as u16).to_be_bytes();
        let mut sealed = vec![0; size];
        if self
            .cipher
            .write_message_with_additional_data(&header, data, &mut sealed)
            .is_err()
        {
            return self.abort("无法加密局域网信令");
        }
        self.outgoing.extend(header);
        self.outgoing.extend(sealed);
        self.flush()
    }

    fn flush(&mut self) -> Result<(), String> {
        if self.closed {
            return Err(CLOSED.into());
        }
        while !self.outgoing.is_empty() {
            match self.socket.write(self.outgoing.as_slices().0) {
                Ok(0) => return self.abort(CLOSED),
                Ok(n) => {
                    self.outgoing.drain(..n);
                    self.blocked_since = None;
                }
                Err(e) if retryable(&e) => {
                    if self
                        .blocked_since
                        .get_or_insert_with(Instant::now)
                        .elapsed()
                        >= STALL_LIMIT
                    {
                        return self.abort("局域网信令发送超时");
                    }
                    break;
                }
                Err(_) => return self.abort(CLOSED),
            }
        }
        Ok(())
    }

    /// Return one authenticated message, or None if no full record is ready.
    /// Read exactly one prefix and body so the next record stays in the socket.
    pub fn poll(&mut self) -> Result<Option<Vec<u8>>, String> {
        self.flush()?;
        if self
            .partial_since
            .is_some_and(|since| since.elapsed() >= STALL_LIMIT)
        {
            return self.abort("局域网信令接收超时");
        }
        while self.filled < self.incoming.len() {
            match self.socket.read(&mut self.incoming[self.filled..]) {
                Ok(0) => return self.abort(CLOSED),
                Ok(n) => self.filled += n,
                Err(e) if retryable(&e) => return Ok(None),
                Err(_) => return self.abort(CLOSED),
            }
            self.partial_since.get_or_insert_with(Instant::now);
            if self.filled == PREFIX {
                let size = u16::from_be_bytes([self.incoming[0], self.incoming[1]]) as usize;
                if size <= TAG {
                    return self.abort("局域网信令长度无效");
                }
                self.incoming.resize(PREFIX + size, 0);
            }
        }
        let (header, body) = self.incoming.split_at(PREFIX);
        let mut message = vec![0; body.len() - TAG];
        if self
            .cipher
            .read_message_with_additional_data(header, body, &mut message)
            .is_err()
        {
            return self.abort("局域网信令验证失败");
        }
        self.incoming.truncate(PREFIX);
        self.filled = 0;
        self.partial_since = None;
        Ok(Some(message))
    }
}

#[cfg(test)]
mod tests;

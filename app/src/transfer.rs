//! One file per negotiated desktop session, in either direction. Only local
//! dialogs can provide paths. Dropping the session discards partial downloads.
use crossbeam_channel::{Receiver, Sender};
use iris_protocol::{
    transfer::{Chunk, CHUNK_BYTES},
    Transfer,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime},
};
use tempfile::NamedTempFile;

const MAX_SIZE: u64 = 4 * 1024 * 1024 * 1024;
const CHUNK: u64 = CHUNK_BYTES as u64;
// The reliable lane also carries input. Allow at most four outstanding
// chunks, emitting at most one packet per session tick.
const WINDOW: u64 = CHUNK * 4;
const TIMEOUT: Duration = Duration::from_secs(120);
const INVALID: &str = "文件传输数据异常";
const STALE: &str = "文件传输请求已失效";
const READ_ERROR: &str = "无法读取文件，文件可能已更改";
const SAVE_ERROR: &str = "无法保存文件，请检查空间和写入权限";
const EXISTS: &str = "该文件已存在，请换一个文件名";

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct FileStatus {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub progress: u64,
    pub incoming: bool,
    pub phase: &'static str,
    pub error: String,
}

enum Command {
    Start(PathBuf),
    Accept(u64, PathBuf),
    Cancel(u64),
    Receive(Transfer),
}

// No file operations on the session thread, even for slow network volumes.
// Both queues are bounded and disk I/O never holds the snapshot lock.
#[derive(Default)]
pub struct Files {
    worker: Option<Worker>,
    status: Arc<Mutex<Option<FileStatus>>>,
    stopped: Option<Transfer>,
    disabled: bool,
}

struct Worker {
    commands: Sender<Command>,
    packets: Receiver<Transfer>,
    alive: Arc<AtomicBool>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
    }
}

impl Files {
    pub fn snapshot(&self) -> Option<FileStatus> {
        self.status.lock().unwrap().clone()
    }

    fn queue(&mut self, command: Command) -> Result<(), String> {
        if self.disabled {
            return Err("文件传输不可用，请重新连接".into());
        }
        if self.worker.is_none() {
            self.worker = Some(Worker::start(self.status.clone())?);
        }
        self.worker
            .as_ref()
            .unwrap()
            .commands
            .try_send(command)
            .map_err(|_| "文件传输繁忙，请稍后再试".into())
    }

    pub fn start(&mut self, path: PathBuf) -> Result<(), String> {
        basename(&path)?;
        if self
            .snapshot()
            .is_some_and(|s| matches!(s.phase, "offered" | "transferring"))
        {
            return Err("请等待当前文件传输结束".into());
        }
        self.queue(Command::Start(path))
    }

    pub fn accept(&mut self, id: u64, path: PathBuf) -> Result<(), String> {
        if !self
            .snapshot()
            .is_some_and(|s| s.id == id && s.incoming && s.phase == "offered")
        {
            return Err(STALE.into());
        }
        basename(&path)?;
        self.queue(Command::Accept(id, path))
    }

    pub fn cancel(&mut self, id: u64) -> Result<(), String> {
        if !self
            .snapshot()
            .is_some_and(|s| s.id == id && matches!(s.phase, "offered" | "transferring"))
        {
            return Err(STALE.into());
        }
        self.queue(Command::Cancel(id))
    }

    pub fn receive(&mut self, packet: Transfer) {
        if self.disabled {
            return;
        }
        let id = packet.id();
        if self.queue(Command::Receive(packet)).is_err() {
            // The peer exceeded the window while disk I/O was blocked. Keep
            // the desktop responsive and never spin up more blocked workers.
            self.worker = None;
            let mut state = self.status.lock().unwrap();
            if let Some(s) = state.as_mut() {
                s.phase = "failed";
                s.error = "文件传输队列已满".into();
            }
            self.disabled = true;
            self.stopped = Some(Transfer::Failed { id });
        }
    }

    pub fn poll(&mut self) -> Option<Transfer> {
        self.stopped
            .take()
            .or_else(|| self.worker.as_ref()?.packets.try_recv().ok())
    }
}

impl Worker {
    fn start(status: Arc<Mutex<Option<FileStatus>>>) -> Result<Self, String> {
        let (commands, inbox) = crossbeam_channel::bounded(16);
        let (outbox, packets) = crossbeam_channel::bounded(1);
        let alive = Arc::new(AtomicBool::new(true));
        let mut engine = Engine {
            alive: alive.clone(),
            ..Default::default()
        };
        std::thread::Builder::new()
            .name("iris-file".into())
            .spawn(move || engine.run(inbox, outbox, status))
            .map_err(|_| "无法启动文件传输")?;
        Ok(Self {
            commands,
            packets,
            alive,
        })
    }
}

#[derive(Default)]
struct Engine {
    alive: Arc<AtomicBool>,
    current: Option<Job>,
    // One cumulative ACK replaces any earlier unsent ACK. Even a flood of
    // conflicting offers can occupy only one additional rejection slot.
    reply: Option<Transfer>,
    reject: Option<u64>,
}

struct Job {
    wire_id: u64,
    status: FileStatus,
    stage: Stage,
    activity: Instant,
}

struct Source {
    file: File,
    modified: Option<SystemTime>,
}

impl Source {
    fn verify(&self, size: u64) -> Result<(), &'static str> {
        let metadata = self.file.metadata().map_err(|_| READ_ERROR)?;
        if metadata.len() != size || metadata.modified().ok() != self.modified {
            return Err(READ_ERROR);
        }
        Ok(())
    }
}

enum Stage {
    Outgoing(Source),
    Incoming,
    Sending {
        source: Source,
        sent: u64,
        hash: Sha256,
    },
    Receiving {
        file: NamedTempFile,
        destination: PathBuf,
        hash: Sha256,
    },
    Confirming,
    Done,
}

impl Engine {
    fn run(
        &mut self,
        inbox: Receiver<Command>,
        outbox: Sender<Transfer>,
        status: Arc<Mutex<Option<FileStatus>>>,
    ) {
        let mut pending = None;
        while self.alive.load(Ordering::Acquire) {
            let next = pending.take().or_else(|| self.poll());
            {
                let mut state = status.lock().unwrap();
                if !self.alive.load(Ordering::Acquire) {
                    return;
                }
                *state = self.current.as_ref().map(|job| job.status.clone());
            }
            let command = if let Some(packet) = next {
                crossbeam_channel::select! {
                    send(outbox, packet) -> sent => {
                        if sent.is_err() {return;}
                        continue;
                    }
                    recv(inbox) -> command => {
                        let Ok(command) = command else {return};
                        pending = Some(packet);
                        command
                    }
                }
            } else {
                match inbox.recv_timeout(Duration::from_secs(1)) {
                    Ok(command) => command,
                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => continue,
                    Err(_) => return,
                }
            };
            if !self.alive.load(Ordering::Acquire) {
                return;
            }
            match command {
                Command::Start(path) => {
                    let Ok(name) = basename(&path) else { continue };
                    if let Err(error) = self.start(path) {
                        if self.active().is_none() {
                            let mut job = Job::new(0, name, 0, Stage::Done);
                            job.end("failed", &error);
                            self.current = Some(job);
                        }
                    }
                }
                Command::Accept(id, path) => {
                    if let Err(error) = self.accept(id, path) {
                        if let Some(job) = self
                            .active()
                            .filter(|j| j.status.id == id && matches!(j.stage, Stage::Incoming))
                        {
                            job.status.error = error;
                        }
                    }
                }
                Command::Cancel(id) => {
                    if let Err(error) = self.cancel(id) {
                        if let Some(job) = self.active().filter(|j| j.status.id == id) {
                            job.status.error = error;
                        }
                    }
                }
                Command::Receive(packet) => self.receive(packet),
            }
            // A cancellation can arrive while a chunk is waiting for room.
            // Keep terminal responses and rejections for unrelated offers.
            if let (Some(packet), Some(job)) = (&pending, &self.current) {
                if job.wire_id == packet.id()
                    && matches!(job.stage, Stage::Done)
                    && !matches!(
                        packet,
                        Transfer::Failed { .. } | Transfer::Saved { .. } | Transfer::Cancel { .. }
                    )
                {
                    pending = None;
                }
            }
        }
    }

    fn active(&mut self) -> Option<&mut Job> {
        self.current
            .as_mut()
            .filter(|job| !matches!(job.stage, Stage::Done))
    }

    fn start(&mut self, path: PathBuf) -> Result<(), String> {
        if self.active().is_some() || self.reply.is_some() {
            return Err("请等待当前文件传输结束".into());
        }
        let name = basename(&path)?;
        // Check before opening a pipe or device, then verify the actual handle.
        if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err("请选择普通文件".into());
        }
        let file = File::open(&path).map_err(|_| READ_ERROR)?;
        let meta = file.metadata().map_err(|_| READ_ERROR)?;
        if !meta.is_file() {
            return Err("请选择普通文件".into());
        }
        let size = meta.len();
        if size > MAX_SIZE {
            return Err("单个文件不能超过 4 GiB".into());
        }
        let id = new_id();
        self.reply = Some(Transfer::Offer {
            id,
            name: name.clone(),
            size,
        });
        let source = Source {
            file,
            modified: meta.modified().ok(),
        };
        self.current = Some(Job::new(id, name, size, Stage::Outgoing(source)));
        Ok(())
    }

    fn accept(&mut self, id: u64, path: PathBuf) -> Result<(), String> {
        let job = self
            .active()
            .filter(|job| job.status.id == id && matches!(job.stage, Stage::Incoming))
            .ok_or(STALE)?;
        basename(&path)?;
        if path.symlink_metadata().is_ok() {
            return Err(EXISTS.into());
        }
        let file =
            NamedTempFile::new_in(path.parent().ok_or(SAVE_ERROR)?).map_err(|_| SAVE_ERROR)?;
        job.stage = Stage::Receiving {
            file,
            destination: path,
            hash: Sha256::new(),
        };
        job.status.phase = "transferring";
        job.status.error.clear();
        job.activity = Instant::now();
        self.reply = Some(Transfer::Accept { id: job.wire_id });
        Ok(())
    }

    fn cancel(&mut self, id: u64) -> Result<(), String> {
        let job = self
            .active()
            .filter(|job| job.status.id == id)
            .ok_or(STALE)?;
        if matches!(job.stage, Stage::Confirming) {
            return Err("正在等待对方确认保存结果".into());
        }
        job.end("cancelled", "");
        self.reply = Some(Transfer::Cancel { id: job.wire_id });
        Ok(())
    }

    fn receive(&mut self, packet: Transfer) {
        let id = packet.id();
        if let Transfer::Offer { name, size, .. } = packet {
            if self.active().is_some()
                || self.reply.is_some()
                || size > MAX_SIZE
                || !safe_name(&name)
            {
                self.reject = Some(id);
            } else {
                self.current = Some(Job::new(id, name, size, Stage::Incoming));
            }
            return;
        }
        let alive = self.alive.clone();
        let Some(job) = self.active().filter(|job| job.wire_id == id) else {
            return;
        };
        self.reply = match job.receive(packet, &alive) {
            Ok(reply) => reply,
            Err(error) => Some(job.fail(error)),
        };
    }

    fn poll(&mut self) -> Option<Transfer> {
        if let Some(job) = self.active() {
            if job.activity.elapsed() >= TIMEOUT {
                let failure = job.fail("文件传输超时");
                self.reply = None;
                return Some(failure);
            }
        }
        if let Some(reply) = self.reply.take() {
            return Some(reply);
        }
        if let Some(id) = self.reject.take() {
            return Some(Transfer::Failed { id });
        }
        let job = self.active()?;
        job.next().unwrap_or_else(|error| Some(job.fail(error)))
    }
}

impl Job {
    fn new(wire_id: u64, name: String, size: u64, stage: Stage) -> Self {
        Self {
            wire_id,
            status: FileStatus {
                // Never let a peer reuse an ID to claim a stale dialog result.
                id: new_id(),
                name,
                size,
                progress: 0,
                incoming: matches!(stage, Stage::Incoming),
                phase: "offered",
                error: String::new(),
            },
            stage,
            activity: Instant::now(),
        }
    }

    fn end(&mut self, phase: &'static str, error: &str) {
        self.stage = Stage::Done;
        self.status.phase = phase;
        self.status.error = error.to_owned();
    }

    fn fail(&mut self, error: &str) -> Transfer {
        self.end("failed", error);
        Transfer::Failed { id: self.wire_id }
    }

    fn next(&mut self) -> Result<Option<Transfer>, &'static str> {
        let Stage::Sending { source, sent, hash } = &mut self.stage else {
            return Ok(None);
        };
        let id = self.wire_id;
        let status = &self.status;
        if status.progress == status.size {
            source.verify(status.size)?;
            let sha256 = std::mem::take(hash).finalize().into();
            self.stage = Stage::Confirming;
            return Ok(Some(Transfer::Finish { id, sha256 }));
        }
        if *sent == status.size || *sent - status.progress >= WINDOW {
            return Ok(None);
        }
        let offset = *sent;
        let mut data = vec![0; (status.size - offset).min(CHUNK) as usize];
        source.file.read_exact(&mut data).map_err(|_| READ_ERROR)?;
        hash.update(&data);
        *sent += data.len() as u64;
        Ok(Some(Transfer::Data {
            id,
            offset,
            chunk: Chunk::encode(&data),
        }))
    }

    fn receive(
        &mut self,
        packet: Transfer,
        alive: &AtomicBool,
    ) -> Result<Option<Transfer>, &'static str> {
        self.activity = Instant::now();
        let id = self.wire_id;
        let status = &mut self.status;
        match packet {
            Transfer::Accept { .. } => {
                let Stage::Outgoing(source) = std::mem::replace(&mut self.stage, Stage::Done)
                else {
                    return Err(INVALID);
                };
                source.verify(status.size)?;
                self.stage = Stage::Sending {
                    source,
                    sent: 0,
                    hash: Sha256::new(),
                };
                status.phase = "transferring";
            }
            Transfer::Data { offset, chunk, .. } => {
                let Stage::Receiving { file, hash, .. } = &mut self.stage else {
                    return Err(INVALID);
                };
                if offset != status.progress {
                    return Err(INVALID);
                }
                let expected = (status.size - offset).min(CHUNK) as usize;
                let data = chunk.decode(expected).ok_or(INVALID)?;
                file.write_all(&data).map_err(|_| SAVE_ERROR)?;
                hash.update(&data);
                status.progress += data.len() as u64;
                return Ok(Some(Transfer::Ack {
                    id,
                    through: status.progress,
                }));
            }
            Transfer::Ack { through, .. } => {
                let Stage::Sending { sent, .. } = &self.stage else {
                    return Err(INVALID);
                };
                if through <= status.progress
                    || through > *sent
                    || (through != status.size && !through.is_multiple_of(CHUNK))
                {
                    return Err(INVALID);
                }
                status.progress = through;
            }
            Transfer::Finish { sha256, .. } => {
                let Stage::Receiving {
                    file,
                    destination,
                    hash,
                } = std::mem::replace(&mut self.stage, Stage::Done)
                else {
                    return Err(INVALID);
                };
                if status.progress != status.size || <[u8; 32]>::from(hash.finalize()) != sha256 {
                    return Err("文件校验失败");
                }
                file.as_file().sync_all().map_err(|_| SAVE_ERROR)?;
                if !alive.load(Ordering::Acquire) {
                    return Err(STALE);
                }
                // A file created after the Save dialog must survive the race.
                file.persist_noclobber(destination).map_err(|e| {
                    if e.error.kind() == std::io::ErrorKind::AlreadyExists {
                        EXISTS
                    } else {
                        SAVE_ERROR
                    }
                })?;
                self.end("complete", "");
                return Ok(Some(Transfer::Saved { id }));
            }
            Transfer::Saved { .. } if matches!(self.stage, Stage::Confirming) => {
                self.end("complete", "")
            }
            Transfer::Cancel { .. } => self.end("cancelled", ""),
            Transfer::Failed { .. } => self.end("failed", "对方无法完成文件传输"),
            _ => return Err(INVALID),
        }
        Ok(None)
    }
}

fn new_id() -> u64 {
    rand::random_range(1..(1_u64 << 53))
}

fn basename(path: &Path) -> Result<String, &'static str> {
    path.file_name()
        .and_then(|s| s.to_str())
        .filter(|s| path.is_absolute() && safe_name(s))
        .map(str::to_owned)
        .ok_or("请使用有效的文件名")
}

// A suggested name must be a visible, ordinary basename on all desktops.
// Reject separators, drive prefixes, alternate streams and Windows devices.
fn safe_name(name: &str) -> bool {
    let forbidden = |c: char| {
        c.is_control()
            || r#"<>:"/\|?*"#.contains(c)
            || matches!(
                c,
                '\u{061c}'
                    | '\u{200b}'..='\u{200f}'
                    | '\u{2028}'..='\u{202e}'
                    | '\u{2066}'..='\u{2069}'
                    | '\u{feff}'
            )
    };
    if name.is_empty()
        || name.len() > 255
        || name.trim() != name
        || name.starts_with('.')
        || name.ends_with('.')
        || name.chars().any(forbidden)
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON" | "PRN" | "NUL" | "AUX" | "CONIN$" | "CONOUT$" | "CLOCK$"
    ) && !["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix)
            .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, thread};
    use tempfile::tempdir;

    fn engine() -> Engine {
        Engine {
            alive: Arc::new(AtomicBool::new(true)),
            ..Default::default()
        }
    }

    fn offer(size: u64) -> Transfer {
        Transfer::Offer {
            id: 42,
            name: "文档.txt".into(),
            size,
        }
    }

    fn incoming(destination: &Path, size: u64) -> Engine {
        let mut files = engine();
        files.receive(offer(size));
        let id = files.active().unwrap().status.id;
        files.accept(id, destination.to_owned()).unwrap();
        assert_eq!(files.poll(), Some(Transfer::Accept { id: 42 }));
        files
    }

    fn transfer(sender: &mut Files, receiver: &mut Files, bytes: &[u8]) {
        let dir = tempdir().unwrap();
        let source = dir.path().join("图片.png");
        let dest = dir.path().join("图片副本.png");
        fs::write(&source, bytes).unwrap();
        sender.start(source).unwrap();
        let mut accepted = false;
        let mut offered = false;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Some(packet) = sender.poll() {
                if !accepted {
                    assert!(matches!(packet, Transfer::Offer { .. }));
                    offered = true;
                }
                receiver.receive(packet);
            }
            if let Some(packet) = receiver.poll() {
                sender.receive(packet);
            }
            if let Some(status) = receiver.snapshot() {
                if offered && !accepted && status.phase == "offered" {
                    assert_eq!(status.name, "图片.png");
                    assert!(status.incoming);
                    assert!(!dest.exists());
                    receiver.accept(status.id, dest.clone()).unwrap();
                    accepted = true;
                }
                if accepted
                    && status.phase == "complete"
                    && sender.snapshot().unwrap().phase == "complete"
                {
                    assert_eq!(status.progress, bytes.len() as u64);
                    assert_eq!(fs::read(&dest).unwrap(), bytes);
                    return;
                }
            }
            thread::sleep(Duration::from_millis(1));
        }
        panic!(
            "transfer stalled: {:?} {:?}",
            sender.snapshot(),
            receiver.snapshot()
        );
    }

    #[test]
    fn workers_transfer_empty_partial_and_multiple_windows_in_both_directions() {
        let (mut a, mut b) = (Files::default(), Files::default());
        transfer(&mut a, &mut b, &[]);
        transfer(&mut b, &mut a, &[1]);
        transfer(&mut a, &mut b, &vec![0xAB; 10 * CHUNK_BYTES + 5]);
    }

    #[test]
    fn rejects_hidden_ambiguous_and_nonportable_names_before_consent() {
        for name in [
            "",
            ".",
            "..",
            ".profile",
            "../test",
            r"..\test",
            "x:y",
            "a.exe\u{202e}txt",
            "NUL.bin",
            "CON .a",
            "CoM¹",
            "LPT2",
            "aux",
            "a.",
            " x",
            "b\n",
            "y*",
            &"a".repeat(256),
        ] {
            let mut files = engine();
            files.receive(Transfer::Offer {
                id: 9,
                name: name.into(),
                size: 1,
            });
            assert_eq!(files.poll(), Some(Transfer::Failed { id: 9 }), "{name}");
            assert!(files.current.is_none());
        }
        let mut files = engine();
        files.receive(offer(MAX_SIZE + 1));
        assert_eq!(files.poll(), Some(Transfer::Failed { id: 42 }));
        assert!(files.current.is_none());
    }

    #[test]
    fn stale_dialog_cannot_accept_another_offer_even_with_reused_wire_id() {
        let dir = tempdir().unwrap();
        let mut files = engine();
        files.receive(offer(1));
        let id = files.active().unwrap().status.id;
        files.cancel(id).unwrap();
        assert_eq!(files.poll(), Some(Transfer::Cancel { id: 42 }));
        files.receive(offer(2));
        assert!(files.accept(id, dir.path().join("copy")).is_err());
        files.receive(Transfer::Data {
            id: 42,
            offset: 0,
            chunk: Chunk::encode(&[1, 2]),
        });
        assert_eq!(files.poll(), Some(Transfer::Failed { id: 42 }));
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn sender_requires_acceptance_and_obeys_ack_window() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("data");
        fs::write(&path, vec![7; WINDOW as usize + 1]).unwrap();
        let mut files = engine();
        files.start(path).unwrap();
        let id = files.poll().unwrap().id();
        assert!(files.poll().is_none());
        files.receive(Transfer::Accept { id });
        for i in 0..4 {
            assert!(matches!(files.poll(), Some(Transfer::Data { offset,.. }) if offset==i*CHUNK));
        }
        assert!(files.poll().is_none());
        files.receive(Transfer::Ack {
            id,
            through: WINDOW,
        });
        assert!(matches!(
            files.poll(),
            Some(Transfer::Data { offset: WINDOW, .. })
        ));
        files.receive(Transfer::Ack {
            id,
            through: WINDOW + 2,
        });
        assert_eq!(files.poll(), Some(Transfer::Failed { id }));
    }

    #[test]
    fn rejects_nonregular_sources_and_changes_while_waiting_for_consent() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("source");
        fs::create_dir(&path).unwrap();
        let mut files = engine();
        assert!(files.start(path.clone()).is_err());
        fs::remove_dir(&path).unwrap();
        fs::write(&path, b"selected").unwrap();
        #[cfg(unix)]
        {
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            assert!(files.start(link).is_err());
        }
        files.start(path.clone()).unwrap();
        let id = files.poll().unwrap().id();
        fs::write(path, b"changed").unwrap();
        files.receive(Transfer::Accept { id });
        assert_eq!(files.poll(), Some(Transfer::Failed { id }));
    }

    #[test]
    fn malformed_cut_short_or_corrupted_download_never_persists() {
        for packet in [
            Transfer::Data {
                id: 42,
                offset: 1,
                chunk: Chunk::encode(&[1]),
            },
            Transfer::Data {
                id: 42,
                offset: 0,
                chunk: Chunk::encode(&[1, 2]),
            },
            Transfer::Finish {
                id: 42,
                sha256: [0; 32],
            },
        ] {
            let dir = tempdir().unwrap();
            let mut files = incoming(&dir.path().join("copy"), 1);
            files.receive(packet);
            assert_eq!(files.poll(), Some(Transfer::Failed { id: 42 }));
            assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        }
        let dir = tempdir().unwrap();
        let mut files = incoming(&dir.path().join("copy"), 1);
        files.receive(Transfer::Data {
            id: 42,
            offset: 0,
            chunk: Chunk::encode(&[1]),
        });
        files.receive(Transfer::Finish {
            id: 42,
            sha256: [0; 32],
        });
        assert_eq!(files.poll(), Some(Transfer::Failed { id: 42 }));
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn never_overwrites_an_existing_file_even_if_created_after_consent() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("copy");
        let mut files = incoming(&path, 0);
        fs::write(&path, b"original").unwrap();
        files.receive(Transfer::Finish {
            id: 42,
            sha256: Sha256::digest([]).into(),
        });
        assert_eq!(files.poll(), Some(Transfer::Failed { id: 42 }));
        files.receive(offer(0));
        let id = files.active().unwrap().status.id;
        assert_eq!(files.accept(id, path.clone()), Err(EXISTS.into()));
        assert_eq!(fs::read(&path).unwrap(), b"original");
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }

    #[test]
    fn cancel_expiry_and_disconnect_clean_up_partial_files() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("copy");
        let mut files = incoming(&path, 1);
        files.receive(Transfer::Cancel { id: 42 });
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        let mut files = incoming(&path, 1);
        files.active().unwrap().activity -= TIMEOUT;
        assert_eq!(files.poll(), Some(Transfer::Failed { id: 42 }));
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        let mut files = incoming(&path, 0);
        files.alive.store(false, Ordering::Release);
        files.receive(Transfer::Finish {
            id: 42,
            sha256: Sha256::digest([]).into(),
        });
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        drop(incoming(&path, 1));
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn full_disk_queue_aborts_only_files_without_blocking_or_spawning_more_workers() {
        let (commands, _blocked) = crossbeam_channel::bounded(1);
        let (_, packets) = crossbeam_channel::bounded(1);
        let alive = Arc::new(AtomicBool::new(true));
        let worker = Worker {
            commands,
            packets,
            alive: alive.clone(),
        };
        let mut files = Files {
            worker: Some(worker),
            ..Default::default()
        };
        files.receive(offer(20));
        files.receive(offer(20));
        assert_eq!(files.poll(), Some(Transfer::Failed { id: 42 }));
        assert!(!alive.load(Ordering::Acquire));
        files.receive(offer(20));
        assert!(files.worker.is_none());
    }
}

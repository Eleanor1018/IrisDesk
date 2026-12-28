use super::*;
use crate::{authenticate, connect, invite::Invitation, Listener, CANCELLED};
use std::{
    net::{Ipv4Addr, Ipv6Addr, TcpListener},
    sync::atomic::{AtomicBool, Ordering},
    thread,
};

const TIMEOUT: Duration = Duration::from_secs(2);

fn listener() -> Listener {
    let mut listener = Listener::bind(Ipv4Addr::LOCALHOST).unwrap();
    listener.expires = Instant::now() + TIMEOUT;
    listener
}

fn pair() -> (Link, Link) {
    let server = listener();
    let code = server.invite();
    let host = thread::spawn(move || server.accept(&AtomicBool::new(false)));
    let viewer = connect(&code, &AtomicBool::new(false)).unwrap();
    (host.join().unwrap().unwrap(), viewer)
}

#[test]
fn ipv6_socket_handshake_and_records() {
    // The public LAN API deliberately refuses ::1. Exercise the same Noise
    // handshake on a real IPv6 socket without relaxing that production rule.
    assert!(Listener::bind(Ipv6Addr::LOCALHOST).is_err());
    let socket = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).unwrap();
    let addr = socket.local_addr().unwrap();
    let client = TcpStream::connect(addr).unwrap();
    let (server, _) = socket.accept().unwrap();
    let invitation = Invitation::new(addr).unwrap();
    let deadline = Instant::now() + TIMEOUT;
    let stop = AtomicBool::new(false);
    let (mut host, mut viewer) = thread::scope(|scope| {
        let host = scope.spawn(|| authenticate(server, &invitation, false, &stop, deadline));
        let viewer = authenticate(client, &invitation, true, &stop, deadline).unwrap();
        (host.join().unwrap().unwrap(), viewer)
    });
    assert_eq!(host.session(), viewer.session());
    assert_eq!(host.local(), "::1");
    assert_eq!(viewer.remote(), "::1");
    viewer.send(b"offer").unwrap();
    assert_eq!(receive(&mut host).unwrap(), b"offer");
    host.send(b"answer").unwrap();
    assert_eq!(receive(&mut viewer).unwrap(), b"answer");
}

#[test]
fn invalid_key_cannot_consume_invitation() {
    let server = listener();
    let code = server.invite();
    let mut invalid = Invitation::parse(&code).unwrap();
    invalid.key[0] ^= 1;
    let host = thread::spawn(move || server.accept(&AtomicBool::new(false)));
    let stop = AtomicBool::new(false);
    assert!(connect(&invalid.encode(), &stop).is_err());
    let viewer = connect(&code, &stop).unwrap();
    assert_eq!(host.join().unwrap().unwrap().session(), viewer.session());
}

#[test]
fn aborts_during_partial_handshake() {
    let server = listener();
    let stop = AtomicBool::new(false);
    let _silent = TcpStream::connect(server.invitation.endpoint).unwrap();
    thread::scope(|scope| {
        let host = scope.spawn(|| server.accept(&stop));
        thread::sleep(Duration::from_millis(30));
        stop.store(true, Ordering::Release);
        assert_eq!(host.join().unwrap().err().as_deref(), Some(CANCELLED));
    });
}

#[test]
fn stale_invite_expires_even_if_socket_is_connected() {
    let mut server = listener();
    let _silent = TcpStream::connect(server.invitation.endpoint).unwrap();
    server.expires = Instant::now() + Duration::from_millis(25);
    assert_eq!(server.expires_at(), server.expires);
    assert!(matches!(server.accept(&AtomicBool::new(false)), Err(e) if e.contains("共享码已过期")));
}

fn sealed(link: &mut Link) -> [u8; PREFIX + TAG + 1] {
    let mut frame = [0; PREFIX + TAG + 1];
    let (header, body) = frame.split_at_mut(PREFIX);
    header.copy_from_slice(&((TAG + 1) as u16).to_be_bytes());
    link.cipher
        .write_message_with_additional_data(header, b"x", body)
        .unwrap();
    frame
}

fn receive(link: &mut Link) -> Result<Vec<u8>, String> {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(message) = link.poll()? {
            return Ok(message);
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn fragment_at_every_boundary_and_reject_replayed_record() {
    let (mut host, mut viewer) = pair();
    let record = sealed(&mut viewer);
    for (index, byte) in record.iter().enumerate() {
        viewer.socket.write_all(&[*byte]).unwrap();
        if index + 1 == record.len() {
            break;
        }
        let deadline = Instant::now() + TIMEOUT;
        while host.filled < index + 1 {
            assert!(host.poll().unwrap().is_none());
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(1));
        }
    }
    assert_eq!(receive(&mut host).unwrap(), b"x");
    viewer.socket.write_all(&record).unwrap();
    assert!(receive(&mut host).is_err());
    assert!(host.poll().is_err());
}

#[test]
fn invalid_record_never_yields_plaintext() {
    let (mut host, mut viewer) = pair();
    let mut record = sealed(&mut viewer);
    record[PREFIX] ^= 1;
    viewer.socket.write_all(&record).unwrap();
    assert!(receive(&mut host).is_err());
    assert!(host.send(b"retry").is_err());
}

#[test]
fn rejects_short_or_incomplete_records() {
    for bytes in [vec![0, 16], vec![255, 255, 0]] {
        let (mut host, mut viewer) = pair();
        viewer.socket.write_all(&bytes).unwrap();
        drop(viewer);
        assert!(receive(&mut host).is_err());
    }
}

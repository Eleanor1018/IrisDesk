use iris_lan::{connect, Link, Listener, MAX_MESSAGE};
use std::{
    net::Ipv4Addr,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

fn pair() -> (Link, Link, String) {
    let listener = Listener::bind(Ipv4Addr::LOCALHOST).unwrap();
    let code = listener.invite();
    let stop = AtomicBool::new(false);
    let (host, viewer) = thread::scope(|scope| {
        let host = scope.spawn(|| listener.accept(&stop));
        let viewer = connect(&code, &stop);
        if viewer.is_err() {
            stop.store(true, Ordering::Release);
        }
        (host.join().unwrap().unwrap(), viewer.unwrap())
    });
    (host, viewer, code)
}

#[test]
fn session_bound_to_one_invitation() {
    let (host, viewer, code) = pair();
    assert_eq!(host.session(), viewer.session());
    assert_eq!(host.session().len(), 32);
    assert!(host.session().bytes().all(|v| v.is_ascii_hexdigit()));
    assert_eq!(host.local(), viewer.remote());
    assert_eq!(host.remote(), viewer.local());
    assert_eq!(host.local(), "127.0.0.1");
    assert!(connect(&code, &AtomicBool::new(false)).is_err());
    let (next, _, _) = pair();
    assert_ne!(next.session(), host.session());
}

#[test]
fn duplex_signal_stream_preserves_boundaries_and_order() {
    let (mut host, mut viewer, _) = pair();
    assert!(host.poll().unwrap().is_none());
    let expected = [
        b"offer".to_vec(),
        vec![0x8e; MAX_MESSAGE],
        "信令".as_bytes().to_vec(),
    ];
    for item in &expected {
        viewer.send(item).unwrap();
    }
    host.send(b"answer").unwrap();

    let mut received = Vec::new();
    let mut answered = false;
    let deadline = Instant::now() + Duration::from_secs(3);
    while received.len() < expected.len() || !answered {
        assert!(Instant::now() < deadline);
        if let Some(record) = host.poll().unwrap() {
            received.push(record);
        }
        if let Some(record) = viewer.poll().unwrap() {
            assert_eq!(record, b"answer");
            answered = true;
        }
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(received, expected);
}

#[test]
fn invalid_size_terminates_both_sides() {
    for size in [0, MAX_MESSAGE + 1] {
        let (mut host, mut viewer, _) = pair();
        assert!(host.send(&vec![0; size]).is_err());
        assert!(host.send(b"discard").is_err());
        let deadline = Instant::now() + Duration::from_secs(2);
        while let Ok(record) = viewer.poll() {
            assert!(record.is_none());
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(1));
        }
        assert!(viewer.send(b"discard").is_err());
    }
}

#[test]
fn refuses_wildcard_and_stops_before_dial() {
    assert!(Listener::bind(Ipv4Addr::UNSPECIFIED).is_err());
    let listener = Listener::bind(Ipv4Addr::LOCALHOST).unwrap();
    let stop = AtomicBool::new(true);
    assert!(connect(&listener.invite(), &stop).is_err());
    assert!(listener.accept(&stop).is_err());
}

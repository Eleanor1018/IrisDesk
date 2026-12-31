use super::*;
use iris_protocol::{Lane, Message, Wire};

const SCREEN: u64 = 47;

fn blank(w: i32, h: i32) -> Frame {
    let mut nv12 = vec![128; Frame::size(w, h).unwrap()];
    nv12[..(w * h) as usize].fill(224);
    Frame {
        width: w,
        height: h,
        bytes: nv12.into(),
    }
}

// Small, one-pixel strokes on an even NV12 grid, including colored chroma.
fn glyph(f: &mut Frame, x: usize, y: usize) {
    let stride = f.width as usize;
    let uv = stride * f.height as usize;
    let bytes = Arc::get_mut(&mut f.bytes).unwrap();
    for row in 0..10 {
        for col in 0..9 {
            if matches!(row, 0 | 4 | 9) || matches!(col, 0 | 4 | 8) {
                bytes[(y + row) * stride + x + col] = 30;
            }
        }
    }
    bytes[uv + y / 2 * stride + x..][..2].copy_from_slice(&[98, 150]);
}

fn decoded(f: &Frame) -> Frame {
    Frame {
        width: f.width,
        height: f.height,
        bytes: f.bytes.iter().map(|b| b.saturating_sub(6)).collect(),
    }
}

fn offer(source: &mut Source, frame: Frame, now: Instant, relay: bool) -> Option<Detail> {
    source.begin(SCREEN, frame, now, now + WINDOW);
    for _ in 0..160 {
        let ready = source.poll(now, Some(relay)).map(|(msg, _)| msg);
        if source.job.is_none() || ready.is_some() {
            return ready;
        }
    }
    panic!("scan failed to terminate")
}

fn exchange(sender: &mut Wire, receiver: &mut Wire, msg: Message, lane: Lane) -> Message {
    sender.enqueue(msg).unwrap();
    let mut delivered = None;
    sender
        .flush(|packet, actual| {
            assert_eq!(actual, lane);
            assert!(packet.len() <= 16 * 1024 + 256);
            delivered = receiver.read(packet, actual)?;
            Ok(true)
        })
        .unwrap();
    delivered.unwrap()
}

fn wires() -> (Wire, Wire) {
    let mut host = Wire::new(true, [4; 32]);
    let mut viewer = Wire::new(false, [4; 32]);
    for w in [&mut host, &mut viewer] {
        w.enable_file_stream();
        w.enable_text_tiles();
    }
    let mut request = Message::request(false, false, 123);
    let mut grant = Message::grant(false, false, SCREEN);
    if let Message::Request { desktop_tools, .. } = &mut request {
        *desktop_tools = true;
    }
    if let Message::Grant { desktop_tools, .. } = &mut grant {
        *desktop_tools = true;
    }
    exchange(&mut viewer, &mut host, request, Lane::Control);
    exchange(&mut host, &mut viewer, grant, Lane::Control);
    (host, viewer)
}

fn refine(source: &mut Source, original: Frame, base: Frame, relay: bool) -> (Frame, u16) {
    let (mut host, mut client) = wires();
    let now = Instant::now();
    let mut viewer = Viewer::default();
    viewer.present(Some(base), now);
    let ready = offer(source, original, now, relay).unwrap();
    let Message::Detail(ready) = exchange(
        &mut host,
        &mut client,
        Message::Detail(ready),
        Lane::Control,
    ) else {
        panic!()
    };
    let pull = viewer.receive(ready, now, relay).unwrap();
    let Message::Detail(Detail::Pull { screen, sample }) =
        exchange(&mut client, &mut host, Message::Detail(pull), Lane::Control)
    else {
        panic!()
    };
    source.pull(screen, sample);
    let (msg, _) = source.poll(now, Some(relay)).unwrap();
    assert!(source.poll(now, Some(relay)).is_none());
    let Message::Detail(tiles @ Detail::Tiles { size, .. }) =
        exchange(&mut host, &mut client, Message::Detail(msg), Lane::File)
    else {
        panic!()
    };
    assert!(viewer.receive(tiles, now, relay).is_none());
    let result = viewer.present(None, now).unwrap();
    assert!(viewer.present(None, now).is_none());
    (result, size)
}

#[test]
fn high_dpi_reapplies_body_text_after_a_clock_change_at_the_partial_edge() {
    let mut source = Source::default();
    let mut frame = blank(2940, 1912);
    glyph(&mut frame, 0, 0);
    let mut base = decoded(&frame);
    let (initial, _) = refine(&mut source, frame.clone(), decoded(&frame), false);
    assert_eq!(initial.bytes[0], frame.bytes[0]);
    // A new video decode replaces the entire presentation buffer, including
    // the body text that stayed exactly the same on the source.
    source.cancel();
    glyph(&mut frame, 2930, 1902);
    glyph(&mut base, 2930, 1902);
    let base = decoded(&base);
    let mut expected = base.bytes.to_vec();
    for row in (0..64).chain(1912..1912 + 32) {
        let span = row * 2940..row * 2940 + 64;
        expected[span.clone()].copy_from_slice(&frame.bytes[span]);
    }
    for row in (1856..1912).chain(1912 + 928..1912 + 956) {
        let span = row * 2940 + 2880..(row + 1) * 2940;
        expected[span.clone()].copy_from_slice(&frame.bytes[span]);
    }
    let (result, size) = refine(&mut source, frame, base, true);
    assert!(size <= 4096);
    assert_eq!(result.bytes[0], initial.bytes[0]);
    assert!(result.bytes.as_ref() == expected);
}

#[test]
fn changed_text_wins_the_budget_but_unchanged_text_can_be_restored() {
    let mut source = Source::default();
    let mut frame = blank(17 * 64, 64);
    for x in (0..16 * 64).step_by(64) {
        glyph(&mut frame, x, 0);
        glyph(&mut frame, x, 16);
    }
    let _ = refine(&mut source, frame.clone(), decoded(&frame), false);
    // A fresh decode of an identical source also needs a new refinement.
    let (again, _) = refine(&mut source, frame.clone(), decoded(&frame), false);
    assert_eq!(again.bytes[0], frame.bytes[0]);
    // This last block has fewer edges. Its changed pixels take precedence
    // over even a denser unchanged block, without increasing the tile limit.
    glyph(&mut frame, 16 * 64, 0);
    let (result, _) = refine(&mut source, frame.clone(), decoded(&frame), false);
    assert_eq!(result.bytes[16 * 64], frame.bytes[16 * 64]);
    assert_eq!(result.bytes[0], frame.bytes[0]);
    assert_ne!(result.bytes[15 * 64], frame.bytes[15 * 64]);
}

#[test]
fn fresh_capture_decode_timeout_or_pressure_cancels_only_the_refinement() {
    let mut f = blank(64, 64);
    glyph(&mut f, 2, 2);
    let now = Instant::now();
    for case in 0..9 {
        let mut source = Source::default();
        let mut viewer = Viewer::default();
        viewer.present(Some(decoded(&f)), now);
        let ready = offer(&mut source, f.clone(), now, false).unwrap();
        let Detail::Pull { screen, sample } = viewer.receive(ready, now, false).unwrap() else {
            panic!()
        };
        source.pull(screen, sample);
        match case {
            0 => source.cancel(),
            1 => {
                assert!(source.poll(now, None).is_none());
                assert!(source.poll(now + RESPONSE, None).is_none());
                assert!(!source.pending());
            }
            2 => {
                assert!(source.poll(now + RESPONSE, Some(false)).is_none());
            }
            _ => {
                let (mut msg, _) = source.poll(now, Some(false)).unwrap();
                match case {
                    3 => {
                        viewer.present(Some(decoded(&f)), now);
                    }
                    4 => {
                        if let Detail::Tiles { screen, .. } = &mut msg {
                            *screen += 1;
                        }
                    }
                    5 => {
                        if let Detail::Tiles { sample, .. } = &mut msg {
                            *sample ^= 1;
                        }
                    }
                    6 => {
                        if let Detail::Tiles { width, .. } = &mut msg {
                            *width += 2;
                        }
                    }
                    _ => {}
                }
                let at = if case == 7 { now + RESPONSE } else { now };
                viewer.receive(msg, at, false);
                if case == 8 {
                    let displayed = viewer.present(Some(blank(64, 64)), now).unwrap();
                    assert_eq!(displayed.bytes[2 * 64 + 2], 224);
                }
                assert!(viewer.present(None, now).is_none());
            }
        }
        assert!(source.poll(now, Some(false)).is_none());
    }
}

#[test]
fn a_busy_control_tick_pauses_the_scan_and_the_pulled_packet_without_extending_expiry() {
    let now = Instant::now();
    let tick = Duration::from_millis(4);
    let mut f = blank(128 * 64, 64);
    glyph(&mut f, 0, 0);
    let mut source = Source::default();
    source.begin(SCREEN, f.clone(), now, now + WINDOW);
    assert!(source.poll(now, Some(false)).is_none());
    assert!(source.poll(now + tick, None).is_none());
    assert!(source.pending());
    let (Detail::Ready { screen, sample }, expiry) =
        source.poll(now + tick * 2, Some(true)).unwrap()
    else {
        panic!()
    };
    assert_eq!(expiry, now + tick * 2 + RESPONSE);
    source.pull(screen, sample);
    assert!(source.poll(now + tick * 3, None).is_none());
    let (Detail::Tiles { size, .. }, deadline) = source.poll(now + tick * 4, Some(true)).unwrap()
    else {
        panic!()
    };
    assert_eq!(deadline, expiry);
    assert!(size <= 2048);
    assert!(!source.pending());

    source.begin(SCREEN, f, now, now + tick);
    assert!(source.poll(now, None).is_none());
    assert!(source.poll(now + tick, None).is_none());
    assert!(!source.pending());
}

#[test]
fn aborted_scan_does_not_commit_partial_damage_and_expiry_is_absolute() {
    let now = Instant::now();
    let mut source = Source::default();
    let mut f = blank(1024, 1024);
    glyph(&mut f, 0, 0);
    source.begin(SCREEN, f.clone(), now, now + WINDOW);
    assert!(source.poll(now, Some(false)).is_none());
    source.cancel();
    assert!(offer(&mut source, f.clone(), now, false).is_some());
    source.begin(SCREEN, f, now, now);
    assert!(source.poll(now, Some(false)).is_none());
    assert!(source.job.is_none());
}

#[test]
fn native_readback_failure_and_busy_presentation_are_optional() {
    struct Unavailable;
    impl TryFrom<Unavailable> for Frame {
        type Error = ();
        fn try_from(_: Unavailable) -> Result<Self, ()> {
            Err(())
        }
    }
    let mut source = Source::default();
    let now = Instant::now();
    source.begin(SCREEN, Unavailable, now, now + WINDOW);
    assert!(!source.pending());

    let mut f = blank(64, 64);
    glyph(&mut f, 0, 0);
    let mut scan = tiles::Scan::new(f.clone()).unwrap();
    assert!(scan.advance(&mut tiles::History::default()));
    let compressed = scan.encode(4096).unwrap();
    let mut base = decoded(&f);
    let queued = base.clone();
    assert!(tiles::apply(&mut base, &compressed).is_none());
    drop(queued);
    assert!(tiles::apply(&mut base, &compressed).is_some());
}

#[test]
fn busy_upload_waits_without_copying_and_never_outlives_the_pull() {
    let now = Instant::now();
    let mut f = blank(64, 64);
    glyph(&mut f, 2, 2);
    let mut source = Source::default();
    for delay in [Duration::from_millis(20), RESPONSE] {
        let mut viewer = Viewer::default();
        let queued = viewer.present(Some(decoded(&f)), now).unwrap();
        let original = queued.bytes.as_ptr();
        let ready = offer(&mut source, f.clone(), now, false).unwrap();
        let Detail::Pull { screen, sample } = viewer.receive(ready, now, false).unwrap() else {
            panic!()
        };
        source.pull(screen, sample);
        let (msg, _) = source.poll(now, Some(false)).unwrap();
        viewer.receive(msg, now, false);
        assert!(viewer.present(None, now).is_none());
        assert!(viewer.pending.is_some());
        drop(queued);
        let result = viewer.present(None, now + delay);
        if delay == RESPONSE {
            assert!(result.is_none());
        } else {
            let repaired = result.unwrap();
            assert_eq!(repaired.bytes.as_ptr(), original);
            assert_eq!(repaired.bytes, f.bytes);
        }
        assert!(viewer.frame.is_none() && viewer.pending.is_none());
        assert!(viewer.present(None, now + delay).is_none());
    }
}

#[test]
fn malformed_geometry_is_rejected_before_packing_or_inflation() {
    for (width, height, len) in [
        (65, 64, 6240),
        (64, 65, 6240),
        (64, 64, 6143),
        (64, 64, 6145),
    ] {
        let mut f = Frame {
            width,
            height,
            bytes: vec![128; len].into(),
        };
        assert!(tiles::Scan::new(f.clone()).is_none());
        assert!(tiles::apply(&mut f, &[]).is_none());
    }
}

#[test]
fn malformed_or_unrelated_records_never_partially_modify_the_display() {
    use miniz_oxide::deflate::compress_to_vec_zlib;
    let mut f = blank(64, 64);
    let mut valid = vec![0, 0];
    valid.extend(decoded(&f).bytes.iter());
    let mut duplicate = valid.clone();
    duplicate.extend(&valid);
    let mut trailing = valid;
    trailing.extend([0, 1]);
    for bytes in [
        duplicate,
        trailing,
        vec![0xff; 128 * 1024],
        vec![0; 6146],
        vec![0],
    ] {
        assert!(tiles::apply(&mut f, &compress_to_vec_zlib(&bytes, 1)).is_none());
        assert_eq!(f.bytes[0], 224);
    }
    assert!(tiles::apply(&mut f, b"invalid").is_none());
}

#[test]
fn budgets_bound_dense_noise_and_a_switch_to_relay_discards_oversized_work() {
    assert_eq!(budget(1920, 1080, false), 6144);
    assert_eq!(budget(1920, 1080, true), 2048);
    assert_eq!(budget(2940, 1912, false), 12288);
    assert_eq!(budget(2940, 1912, true), 4096);
    let mut f = blank(256, 256);
    // Unpredictable chroma with high-contrast luma yields a real oversize batch.
    for x in (0..256).step_by(64) {
        for y in (0..256).step_by(64) {
            glyph(&mut f, x, y);
        }
    }
    let mut seed = 5u32;
    for b in &mut Arc::get_mut(&mut f.bytes).unwrap()[256 * 256..] {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        *b = (seed >> 24) as u8;
    }
    let mut source = Source::default();
    let now = Instant::now();
    let Detail::Ready { screen, sample } = offer(&mut source, f.clone(), now, false).unwrap()
    else {
        panic!()
    };
    source.pull(screen, sample);
    assert!(source.poll(now, Some(true)).is_none());
    assert!(!source.pending());
    assert!(offer(&mut Source::default(), f, now, true).is_none());
}

mod codec;

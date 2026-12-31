//! Optional real codec probes. Only synthetic NV12 and local pipes are used.
use super::*;
use std::io::Write;
use std::process::{Command, Stdio};

fn ffmpeg(args: &str, input: &[u8]) -> Vec<u8> {
    let mut child = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-threads",
            "1",
            "-filter_threads",
            "1",
            "-protocol_whitelist",
            "pipe",
        ])
        .args(args.split_whitespace())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    output.stdout
}

fn probe(encode: &str, decode: &str) {
    let mut original = blank(2940, 1912);
    for y in (640..704).step_by(16) {
        for x in (640..1152).step_by(16) {
            glyph(&mut original, x, y);
        }
    }
    let video = ffmpeg(
        &format!("-f rawvideo -pix_fmt nv12 -s 2940x1912 -i pipe:0 -frames:v 1 {encode} pipe:1"),
        &original.bytes,
    );
    let pixels = ffmpeg(
        &format!("{decode} -i pipe:0 -frames:v 1 -pix_fmt nv12 -f rawvideo pipe:1"),
        &video,
    );
    assert_eq!(pixels.len(), original.bytes.len());
    let decoded = Frame {
        width: 2940,
        height: 1912,
        bytes: pixels.into(),
    };
    let error = |f: &Frame| {
        let mut total = 0u64;
        for y in 640..704 {
            for x in 640..1152 {
                let i = y * 2940 + x;
                total += u64::from(f.bytes[i].abs_diff(original.bytes[i]));
            }
        }
        total as f64 / (512.0 * 64.0)
    };
    let before = error(&decoded);
    let (result, size) = refine(&mut Source::default(), original.clone(), decoded, true);
    let after = error(&result);
    eprintln!("2940x1912 {decode} {} B, lossless payload {size} B, 512x64 luma MAE {before:.4} -> {after:.4}", video.len());
    assert!(before > 0.0);
    assert_eq!(after, 0.0);
}

#[test]
#[ignore = "requires local FFmpeg with libx264"]
fn h264_text_probe() {
    probe(
        "-c:v libx264 -preset veryfast -qp 34 -threads 1 -f h264",
        "-f h264",
    );
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires a Mac with hardware HEVC and local FFmpeg with VideoToolbox"]
fn hevc_feasibility_probe() {
    probe(
        "-c:v hevc_videotoolbox -allow_sw 0 -profile:v main -realtime 1 -bf 0 -b:v 8M -f hevc",
        "-hwaccel videotoolbox -f hevc",
    );
}

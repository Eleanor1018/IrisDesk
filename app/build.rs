use std::{env, path::PathBuf};

fn main() {
    // Build inputs are public. Reject routes containing credentials before
    // rustc can capture them in an installer. Keep self-hosted builds usable.
    println!("cargo:rerun-if-env-changed=IRISDESK_DESK_ORIGIN");
    if let Ok(value) = env::var("IRISDESK_DESK_ORIGIN") {
        if !value.is_empty() {
            let parsed = url::Url::parse(&value).expect("Invalid device gateway origin");
            assert!(
                parsed.scheme() == "wss" && parsed.host().is_some()
                    && parsed.origin().ascii_serialization() == value
                    && parsed.port() != Some(0),
                "Expected a public canonical wss://host[:port] without a path, credentials or parameters"
            );
        }
    }

    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../native/out");
    let target = env::var("CARGO_CFG_TARGET_OS").unwrap();
    println!("cargo:rerun-if-changed={}", dir.display());
    println!("cargo:rustc-link-search=native={}", dir.display());
    println!("cargo:rustc-link-lib=dylib=iris_native");
    if target == "linux" {
        println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN/../lib/irisdesk");
    }
    if env::var("PROFILE").unwrap() == "debug" && target != "windows" {
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}", dir.display());
    }
    tauri_build::build()
}

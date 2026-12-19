use std::{env, path::PathBuf};
fn main() {
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap();
    // Mobile hosts link rtc.cpp and the platform-specific MiniRTC build themselves.
    if os == "android" || os == "ios" {
        return;
    }
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../native/out");
    println!("cargo:rerun-if-changed={}", dir.display());
    println!("cargo:rustc-link-search=native={}", dir.display());
    println!("cargo:rustc-link-lib=dylib=iris_native");
    if os != "windows" {
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}", dir.display());
    }
}

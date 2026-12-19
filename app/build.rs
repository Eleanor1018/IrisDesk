use std::{env, path::PathBuf};

fn main() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../native/out");
    let target = env::var("CARGO_CFG_TARGET_OS").unwrap();
    println!("cargo:rerun-if-changed={}", dir.display());
    println!("cargo:rustc-link-search=native={}", dir.display());
    println!("cargo:rustc-link-lib=dylib=iris_native");
    match target.as_str() {
        "macos" => println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path/../Frameworks"),
        "linux" => println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN/../lib/irisdesk"),
        _ => {}
    }
    if env::var("PROFILE").unwrap() == "debug" && target != "windows" {
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}", dir.display());
    }
    tauri_build::build()
}

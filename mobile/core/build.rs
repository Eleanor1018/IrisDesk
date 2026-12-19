// Host-side tests use the desktop MiniRTC bridge; on device it is statically linked.
fn main() {
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap();
    if os == "macos" || os == "linux" {
        let root = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        println!("cargo:rustc-link-arg=-Wl,-rpath,{root}/../../native/out");
    }
}

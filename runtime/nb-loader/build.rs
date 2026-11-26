fn main() {
    // The loader is a freestanding static executable on Android. On any other
    // target it builds as an empty program so `cargo build` works on the
    // development machine.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        // Fixed link address: docs/specs/address-space.md section 1.
        let base = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
            Ok("aarch64") => "0x2000000000",
            Ok("arm") => "0xBF000000",
            other => panic!("unsupported loader architecture: {other:?}"),
        };
        let image_base = format!("-Wl,--image-base={base}");
        for arg in ["-nostdlib", "-nostartfiles", "-static", &image_base] {
            println!("cargo:rustc-link-arg-bins={arg}");
        }
    }
}

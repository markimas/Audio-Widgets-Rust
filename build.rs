// Embeds app.manifest into both .exe files when building with Microsoft's
// toolchain (the normal setup on Windows). The manifest turns on sharp
// per-monitor DPI scaling and the modern look for menus and tooltips.
fn main() {
    println!("cargo:rerun-if-changed=app.manifest");
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV")
        .map(|v| v == "msvc")
        .unwrap_or(false);
    if msvc {
        let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}\\app.manifest",
            dir
        );
    }
}

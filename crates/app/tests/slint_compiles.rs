//! Headless check that the Slint source compiles.
//!
//! `build.rs` already compiles the UI for the binary; this test compiles it
//! again into a temporary OUT_DIR so `cargo test` fails if the .slint file
//! breaks, without creating a window or a backend.

#[test]
fn main_slint_compiles_headlessly() {
    let out = std::env::temp_dir().join(format!("charlotte-ui-slint-test-{}", std::process::id()));
    std::fs::create_dir_all(&out).expect("create temp OUT_DIR");
    // SAFETY: this is the only test that touches OUT_DIR, and it runs before
    // the compiler call. Cargo's own build script has already finished.
    unsafe {
        std::env::set_var("OUT_DIR", &out);
    }
    // The style build.rs pins.
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-dark".to_owned());
    slint_build::compile_with_config("ui/main.slint", config).expect("ui/main.slint must compile");
}

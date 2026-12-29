// Exposes the target triple so the updater can pick the matching release asset.
fn main() {
    println!(
        "cargo:rustc-env=KILOCORE_TARGET={}",
        std::env::var("TARGET").expect("cargo sets TARGET")
    );
    println!("cargo:rerun-if-changed=build.rs");
}

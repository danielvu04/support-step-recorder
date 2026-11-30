// macOS: the `screencapturekit` Swift bridge links `@rpath/libswift_Concurrency.dylib`.
// Cargo does not forward a dependency's `rustc-link-arg` to downstream binaries, so every
// test, example and binary here needs its own rpath. Point it at the OS Swift runtime
// (`/usr/lib/swift`, served from the dyld shared cache) so only one runtime is loaded.
// Upstream: https://github.com/doom-fish/screencapturekit-rs/issues/171
// An Xcode toolchain rpath would load a second copy and trigger Objective-C
// "implemented in both" duplicate-class warnings.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    }
}

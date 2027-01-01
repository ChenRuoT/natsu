fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    // The NDK r27 linker still defaults to 4 KiB pages. Keep the Android
    // JNI library loadable on 16 KiB devices even when built outside Expo.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android")
        && std::env::var("CARGO_CFG_TARGET_POINTER_WIDTH").as_deref() == Ok("64")
    {
        println!("cargo::rustc-link-arg-cdylib=-Wl,-z,max-page-size=16384");
        println!("cargo::rustc-link-arg-cdylib=-Wl,-z,common-page-size=16384");
    }
}

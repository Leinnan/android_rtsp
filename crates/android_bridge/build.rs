//! Links the JNI code that `boltffi generate kotlin` writes into the Android
//! library, so that Kotlin's `external fun`s resolve.
//!
//! Nothing in Rust calls that code, so the linker would drop it. Passing the
//! object file itself, with a version script naming the JNI symbols, keeps it.
//! Off Android, and before the code is generated, this does nothing.

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("android") {
        return;
    }
    let generated =
        PathBuf::from(env("CARGO_MANIFEST_DIR")).join("../../android/generated/kotlin/jni");
    println!("cargo:rerun-if-changed={}", generated.display());
    let glue = generated.join("jni_glue.c");
    if !glue.is_file() {
        return;
    }

    let out = PathBuf::from(env("OUT_DIR"));
    let object = out.join("boltffi_jni_glue.o");
    let status = cc::Build::new()
        .warnings(false)
        .get_compiler()
        .to_command()
        .arg("-c")
        .arg("-o")
        .arg(&object)
        .arg("-I")
        .arg(&generated)
        .arg(&glue)
        .status()
        .expect("the NDK's C compiler runs");
    assert!(status.success(), "compiling {} failed", glue.display());
    println!("cargo:rustc-link-arg={}", object.display());

    let script = out.join("jni.map");
    std::fs::write(
        &script,
        "{ global: Java_*; JNI_OnLoad*; JNI_OnUnload*; boltffi_*; local: *; };\n",
    )
    .expect("the version script is writable");
    println!(
        "cargo:rustc-link-arg=-Wl,--version-script={}",
        script.display()
    );
}

fn env(key: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| panic!("Cargo sets {key}"))
}

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let plist = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../dist/macos/Info-unbundled.plist");
        println!("cargo:rerun-if-changed={}", plist.display());
        // `cargo run` has no .app Info.plist. NSBundle also reads privacy
        // declarations from this Mach-O section, so source builds can request
        // microphone access without requiring a separate packaging step.
        println!(
            "cargo:rustc-link-arg-bin=zuse=-Wl,-sectcreate,__TEXT,__info_plist,{}",
            plist.display()
        );
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=../../dist/windows/zuse.rc");
        println!("cargo:rerun-if-changed=../../dist/windows/zuse.ico");
        // As for the installer: the version people read, and its numbers alone.
        let release = env!("CARGO_PKG_VERSION");
        let numbers = release.split('-').next().unwrap().replace('.', ",");
        embed_resource::compile_for(
            "../../dist/windows/zuse.rc",
            &["zuse"],
            [
                format!("RELEASE_VERSION=\"{release}\""),
                format!("NUMERIC_VERSION={numbers},0"),
            ],
        )
        .manifest_required()
        .expect("Windows app resource compilation failed");
    }
}

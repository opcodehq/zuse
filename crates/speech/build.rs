//! Compiles the bridge to the recognizer in macOS. Swift is its only API.
use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    println!("cargo:rerun-if-changed=native/AppleSpeech.swift");
    println!("cargo:rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        _ => "x86_64",
    };
    // Concurrency is part of the system from 12.0 on.
    let oldest = env::var("MACOSX_DEPLOYMENT_TARGET").expect(".cargo/config.toml sets it");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    let status = Command::new("xcrun")
        .args(["--sdk", "macosx", "swiftc", "-O", "-parse-as-library"])
        .args(["-emit-library", "-static", "-module-name", "ZuseSpeech"])
        .args(["-target", &format!("{arch}-apple-macosx{oldest}")])
        .arg("native/AppleSpeech.swift")
        .arg("-o")
        .arg(out.join("libzuse_apple_speech.a"))
        .status()
        .expect("Xcode's command line tools are required");
    assert!(status.success(), "The macOS speech bridge didn't compile");

    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=zuse_apple_speech");
    let ask = |arguments: &[&str]| {
        let output = Command::new("xcrun").args(arguments).output().ok()?;
        Some(String::from_utf8(output.stdout).ok()?.trim().to_owned())
    };
    // Where the linker finds the Swift libraries the object names itself.
    if let Some(sdk) = ask(&["--sdk", "macosx", "--show-sdk-path"]) {
        println!("cargo:rustc-link-search=native={sdk}/usr/lib/swift");
    }
    if let Some(swiftc) = ask(&["--find", "swiftc"])
        && let Some(toolchain) = PathBuf::from(swiftc).parent().and_then(|bin| bin.parent())
    {
        println!(
            "cargo:rustc-link-search=native={}/lib/swift/macosx",
            toolchain.display()
        );
    }
    // The recognizer asks at run time which macOS it is on. The compiler's own
    // library answers that, and Rust links without it.
    let resources =
        ask(&["clang", "-print-resource-dir"]).expect("Xcode's command line tools are required");
    println!("cargo:rustc-link-search=native={resources}/lib/darwin");
    println!("cargo:rustc-link-lib=static:-bundle=clang_rt.osx");
    for framework in ["AVFoundation", "Foundation", "Speech"] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}

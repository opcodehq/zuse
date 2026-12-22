use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

fn find_go() -> Option<PathBuf> {
    if let Ok(explicit) = env::var("ZUSE_GO_BIN") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Some(p);
        }
    }
    if Command::new("go")
        .arg("version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        return Some(PathBuf::from("go"));
    }
    let mut candidates = vec![
        PathBuf::from("/opt/homebrew/bin/go"),
        PathBuf::from("/usr/local/bin/go"),
        PathBuf::from("/usr/local/go/bin/go"),
    ];
    if let Ok(home) = env::var("HOME") {
        candidates.insert(0, Path::new(&home).join(".local/go/bin/go"));
    }
    candidates.into_iter().find(|candidate| candidate.is_file())
}

fn go_target(target_os: &str, target_arch: &str) -> Option<(&'static str, &'static str)> {
    let goos = match target_os {
        "linux" => "linux",
        "macos" => "darwin",
        "windows" => "windows",
        _ => return None,
    };
    let goarch = match target_arch {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        _ => return None,
    };
    Some((goos, goarch))
}

fn main() {
    println!("cargo::rustc-check-cfg=cfg(has_tsnet)");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let workspace_root = manifest_dir.parent().unwrap().parent().unwrap();
    let go_dir = workspace_root.join("packages/tailnet-go");

    println!("cargo:rerun-if-env-changed=ZUSE_DISABLE_TSNET");
    println!("cargo:rerun-if-env-changed=ZUSE_REQUIRE_TSNET");
    println!("cargo:rerun-if-env-changed=ZUSE_TAILNET_LIB_DIR");
    println!("cargo:rerun-if-env-changed=ZUSE_GO_BIN");
    for rel in ["go.mod", "go.sum", "pkg/tailnet/node.go", "cabi/main.go"] {
        println!("cargo:rerun-if-changed={}", go_dir.join(rel).display());
    }

    let require_tsnet = env::var("ZUSE_REQUIRE_TSNET").ok().as_deref() == Some("1");
    if env::var("ZUSE_DISABLE_TSNET").ok().as_deref() == Some("1") {
        return;
    }

    let target = env::var("TARGET").unwrap_or_default();
    let host = env::var("HOST").unwrap_or_default();
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

    if target_os == "wasm" || target_arch == "wasm32" {
        return;
    }

    // MinGW c-archive does not link cleanly with MSVC targets without an explicit prebuilt lib.
    let explicit_dir = env::var("ZUSE_TAILNET_LIB_DIR")
        .ok()
        .map(PathBuf::from)
        .filter(|d| d.join("libzuse_tailnet.a").is_file());

    let lib_dir = if let Some(dir) = explicit_dir {
        dir
    } else {
        if target_os == "windows" && target_env == "msvc" {
            println!(
                "cargo:warning=skipping embedded tsnet on windows-msvc (set ZUSE_TAILNET_LIB_DIR to provide a prebuilt archive)"
            );
            return;
        }
        let Some((goos, goarch)) = go_target(&target_os, &target_arch) else {
            return;
        };
        let same_os_macos_cross = target_os == "macos"
            && host.contains("apple-darwin")
            && target.contains("apple-darwin");
        if target != host && !same_os_macos_cross {
            println!(
                "cargo:warning=skipping embedded tsnet for cross target {target} on host {host} (set ZUSE_TAILNET_LIB_DIR to provide a prebuilt archive)"
            );
            return;
        }
        let Some(go) = find_go() else {
            if require_tsnet {
                panic!(
                    "ZUSE_REQUIRE_TSNET=1 but no Go toolchain was found; install Go 1.27+ or set ZUSE_GO_BIN"
                );
            }
            println!("cargo:warning=go toolchain not found; building without embedded tsnet");
            return;
        };
        let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
        let out_lib = out_dir.join("libzuse_tailnet.a");
        let mut cmd = Command::new(go);
        cmd.current_dir(&go_dir)
            .env("CGO_ENABLED", "1")
            .env("GOOS", goos)
            .env("GOARCH", goarch)
            .args(["build", "-buildmode=c-archive", "-o"])
            .arg(&out_lib)
            .arg("./cabi");
        if same_os_macos_cross && target != host {
            let clang_arch = if goarch == "arm64" { "arm64" } else { "x86_64" };
            cmd.env("CC", format!("clang -arch {clang_arch}"));
        }
        match cmd.output() {
            Ok(out) if out.status.success() && out_lib.is_file() => out_dir,
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                if require_tsnet {
                    panic!(
                        "ZUSE_REQUIRE_TSNET=1 and go build for zuse-tailnet exited with {}:\n{stderr}",
                        out.status
                    );
                }
                println!(
                    "cargo:warning=go build for zuse-tailnet exited with {}; building without embedded tsnet ({})",
                    out.status,
                    stderr.trim()
                );
                return;
            }
            Err(err) => {
                if require_tsnet {
                    panic!("ZUSE_REQUIRE_TSNET=1 and failed to invoke go for zuse-tailnet: {err}");
                }
                println!(
                    "cargo:warning=failed to invoke go for zuse-tailnet ({err}); building without embedded tsnet"
                );
                return;
            }
        }
    };

    println!("cargo:rustc-cfg=has_tsnet");
    println!("cargo:rustc-link-search=native={}", lib_dir.display());
    println!("cargo:rustc-link-lib=static=zuse_tailnet");

    match target_os.as_str() {
        "macos" | "ios" => {
            println!("cargo:rustc-link-lib=framework=CoreFoundation");
            println!("cargo:rustc-link-lib=framework=Security");
            println!("cargo:rustc-link-lib=framework=SystemConfiguration");
            if target_os == "macos" {
                println!("cargo:rustc-link-lib=framework=IOKit");
            }
            println!("cargo:rustc-link-lib=resolv");
        }
        "linux" => {
            println!("cargo:rustc-link-lib=pthread");
            println!("cargo:rustc-link-lib=dl");
            println!("cargo:rustc-link-lib=m");
        }
        "windows" => {
            println!("cargo:rustc-link-lib=ws2_32");
            println!("cargo:rustc-link-lib=iphlpapi");
            println!("cargo:rustc-link-lib=ntdll");
            println!("cargo:rustc-link-lib=userenv");
        }
        _ => {}
    }
}

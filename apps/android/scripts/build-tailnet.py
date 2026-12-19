#!/usr/bin/env python3
"""Build Zuse's embedded Go tsnet Android library (zusetailnet.aar) via gomobile."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess


def find_bin(name: str, extra_dirs: list[Path]) -> str:
    found = shutil.which(name)
    if found:
        return found
    for directory in extra_dirs:
        candidate = directory / name
        if candidate.is_file():
            return str(candidate)
    raise SystemExit(f"{name} not found on PATH or in {[str(d) for d in extra_dirs]}")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--sdk", default=os.environ.get("ANDROID_HOME") or os.environ.get("ANDROID_SDK_ROOT"))
    parser.add_argument("--ndk", default=os.environ.get("ANDROID_NDK_HOME"))
    parser.add_argument(
        "--output",
        default=str(Path(__file__).resolve().parents[1] / "app/libs/zusetailnet.aar"),
    )
    args = parser.parse_args()

    root = Path(__file__).resolve().parents[3]
    go_dir = root / "packages/tailnet-go"
    home = Path.home()
    extra = [home / ".local/go/bin", home / ".local/gopath/bin", Path("/usr/local/go/bin")]

    go_bin = find_bin("go", extra)
    gomobile_bin = find_bin("gomobile", extra)

    sdk = args.sdk or (str(home / "Android/Sdk") if (home / "Android/Sdk").is_dir() else None)
    if not sdk:
        raise SystemExit("Set ANDROID_HOME or pass --sdk")
    ndk = args.ndk
    if not ndk:
        ndk_root = Path(sdk) / "ndk"
        versions = sorted(ndk_root.iterdir()) if ndk_root.is_dir() else []
        if not versions:
            raise SystemExit(f"No Android NDK found under {ndk_root}")
        ndk = str(versions[-1])

    env = os.environ.copy()
    path_parts = [str(Path(go_bin).parent), str(Path(gomobile_bin).parent)]
    if not shutil.which("javac"):
        for jdk_root in [home / ".local/share/jdks", Path("/usr/lib/jvm")]:
            if jdk_root.is_dir():
                for candidate in sorted(jdk_root.iterdir(), reverse=True):
                    if (candidate / "bin/javac").is_file():
                        env["JAVA_HOME"] = str(candidate)
                        path_parts.append(str(candidate / "bin"))
                        break
            if "JAVA_HOME" in env:
                break
    path_parts.append(env.get("PATH", ""))
    env["PATH"] = ":".join(path_parts)
    env["GOPATH"] = env.get("GOPATH") or str(home / ".local/gopath")
    env["ANDROID_HOME"] = sdk
    env["ANDROID_SDK_ROOT"] = sdk
    env["ANDROID_NDK_HOME"] = ndk

    output = Path(args.output).resolve()
    output.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(
        [
            gomobile_bin,
            "bind",
            "-target=android",
            "-androidapi",
            "28",
            "-o",
            str(output),
            "./mobile",
        ],
        cwd=go_dir,
        env=env,
        check=True,
    )
    print(f"Built {output}")


if __name__ == "__main__":
    main()

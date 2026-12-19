#!/usr/bin/env python3
"""Package Zuse's embedded Go tsnet node for iOS, Simulator and macOS (requires Xcode + gomobile)."""
import os
from pathlib import Path
import platform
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
    if platform.system() != "Darwin":
        raise SystemExit("Apple tailnet packaging requires macOS and full Xcode.")
    root = Path(__file__).resolve().parents[3]
    go_dir = root / "packages/tailnet-go"
    home = Path.home()
    extra = [home / ".local/go/bin", home / ".local/gopath/bin", Path("/usr/local/go/bin"), Path("/opt/homebrew/bin")]

    go_bin = find_bin("go", extra)
    gomobile_bin = find_bin("gomobile", extra)

    env = os.environ.copy()
    env["PATH"] = ":".join([str(Path(go_bin).parent), str(Path(gomobile_bin).parent), env.get("PATH", "")])
    env["GOPATH"] = env.get("GOPATH") or str(home / ".local/gopath")

    output = root / "apps/ios/Native/ZuseTailnet.xcframework"
    output.parent.mkdir(parents=True, exist_ok=True)
    if output.exists():
        shutil.rmtree(output)

    subprocess.run(
        [
            gomobile_bin,
            "bind",
            "-target=ios,iossimulator,macos",
            "-iosversion=18.0",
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

#!/usr/bin/env python3
"""Launch native Linux clients against an already-running loopback team stack."""

import argparse
import json
import os
from pathlib import Path
import select
import signal
import socket
import subprocess
import tempfile
import time

from launch import API, CLIENT, DIRECTORY, PEOPLE, STATE, TARGET, json_http, wait_http


def display(processes, log):
    read_fd, write_fd = os.pipe()
    try:
        processes.append(subprocess.Popen(
            ["Xvfb", "-displayfd", str(write_fd), "-screen", "0", "1440x1000x24",
             "-nolisten", "tcp"],
            pass_fds=(write_fd,), stdout=log, stderr=log,
        ))
    finally:
        os.close(write_fd)
    with os.fdopen(read_fd) as reader:
        if not select.select([reader], [], [], 10)[0]:
            raise RuntimeError("Xvfb did not announce a display")
        number = reader.readline().strip()
        if not number.isdecimal():
            raise RuntimeError("Xvfb exited before announcing a display")
        return f":{number}"


def launch(args, processes, runtime_root):
    wait_http(f"{API}/readyz")
    harness = STATE / "harness"
    gh = harness / "gh"
    if not gh.exists():
        gh.symlink_to(Path(__file__).with_name("github-cli.py").resolve())
    targets = {}
    for index, person in enumerate(args.people):
        port = args.ipc_port + index
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", port))
        profile = args.state / "profiles" / person
        account = profile / "account"
        account.mkdir(parents=True, exist_ok=True)
        home = profile / "home"
        runtime = runtime_root / person
        home.mkdir(exist_ok=True)
        runtime.mkdir(mode=0o700, exist_ok=True)
        signed_in = json_http(f"{DIRECTORY}/fixture/sign-in/{person}")
        user = signed_in["user"]
        (account / "session.json").write_text(json.dumps({
            "refreshToken": signed_in["refresh_token"],
            "user": {"id": user["id"], "email": user["email"], "name": person.title()},
        }))
        with (args.state / f"{person}-desktop.log").open("w") as log:
            screen = display(processes, log)
            env = os.environ.copy()
            env.pop("WAYLAND_DISPLAY", None)
            env.update({
                "DISPLAY": screen,
                "HOME": str(home),
                "XDG_CONFIG_HOME": str(home / ".config"),
                "XDG_DATA_HOME": str(home / ".local/share"),
                "XDG_CACHE_HOME": str(home / ".cache"),
                "XDG_STATE_HOME": str(home / ".local/state"),
                "XDG_RUNTIME_DIR": str(runtime),
                "PATH": f"{harness}:{os.environ['PATH']}",
                "NO_PROXY": "127.0.0.1",
                "HTTP_PROXY": "http://127.0.0.1:1",
                "HTTPS_PROXY": "http://127.0.0.1:1",
                "DO_NOT_TRACK": "1",
                "ZUSE_DATA_DIR": str(profile),
                "ZUSE_IPC_PORT": str(port),
                "ZUSE_API_URL": API,
                "ZUSE_CLOUD_API_URL": API,
                "ZUSE_WORKOS_CLIENT_ID": CLIENT,
                "ZUSE_LOCAL_DIRECTORY_ORIGIN": DIRECTORY,
                "ZUSE_ALLOW_LOOPBACK_ACCOUNT_HTTP": "1",
            })
            software_vulkan = Path("/usr/share/vulkan/icd.d/lvp_icd.x86_64.json")
            if software_vulkan.is_file():
                env.setdefault("VK_ICD_FILENAMES", str(software_vulkan))
            processes.append(subprocess.Popen(
                [str(args.binary), "app"], env=env, stdin=subprocess.DEVNULL,
                stdout=log, stderr=log,
            ))
        targets[person] = {"display": screen, "ipcPort": port}

    manifest = args.state / "desktops.json"
    manifest.write_text(json.dumps(targets, indent=2) + "\n")
    print(f"Desktop clients are starting. Input targets are in {manifest}.", flush=True)
    while True:
        for process in processes:
            if process.poll() is not None:
                raise RuntimeError(f"Desktop process exited with status {process.returncode}")
        time.sleep(0.25)


def stop(*_):
    raise KeyboardInterrupt


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("people", nargs="*", metavar="PERSON")
    parser.add_argument("--binary", type=Path, default=TARGET / "debug/zuse")
    parser.add_argument("--state", type=Path, default=STATE / "desktop")
    parser.add_argument("--ipc-port", type=int, default=18660)
    args = parser.parse_args()
    for person in args.people:
        if person not in PEOPLE:
            parser.error(f"Unknown fixture account {person!r}. Choose from {', '.join(PEOPLE)}.")
    args.people = list(dict.fromkeys(args.people or PEOPLE))
    args.binary = args.binary.resolve()
    args.state = args.state.resolve()
    if not args.binary.is_file():
        parser.error(f"Desktop binary missing: {args.binary}")
    if not 1024 <= args.ipc_port <= 65536 - len(args.people):
        parser.error("The desktop IPC ports must be between 1024 and 65535")
    args.state.mkdir(parents=True, exist_ok=True)
    signal.signal(signal.SIGTERM, stop)
    processes = []
    with tempfile.TemporaryDirectory(prefix="zuse-desktop-") as runtime:
        try:
            launch(args, processes, Path(runtime))
        except KeyboardInterrupt:
            pass
        finally:
            for process in reversed(processes):
                if process.poll() is None:
                    process.terminate()
                    try:
                        process.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait()


if __name__ == "__main__":
    main()

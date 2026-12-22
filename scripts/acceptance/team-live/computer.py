#!/usr/bin/env python3
"""One local computer: its files, its resident supervisor and its launcher.

    computer.py boot <root>                    power on: becomes the supervisor
    computer.py launch <root> NAME=value...    hand it a launch, as the server does
    computer.py kill-runtime <root>            SIGKILL the runtime, nothing else

The supervisor and the launcher are the ones installed on real computers
(infra/cloud), so a killed runtime is relaunched, a runtime asleep with its
memory is woken and a cold one is started from its disk by the same code.
Linux only: they read /proc.
"""
import json
import os
from pathlib import Path
import shlex
import shutil
import signal
import subprocess
import sys

INFRA = Path(__file__).resolve().parents[3] / "infra/cloud"
SUPERVISOR = INFRA / "runtime-supervisor.py"


def paths(root):
    return {name: root / name for name in ("data", "checkout", "home", "status", "recovery", "updates")}


def boot(root):
    place = paths(root)
    for path in place.values():
        path.mkdir(mode=0o700, parents=True, exist_ok=True)
        path.chmod(0o700)
    # The supervisor clears the environment it hands on, so the runtime's own
    # wrapper carries what this computer's processes start with.
    guest = os.environ.pop("ZUSE_LOCAL_GUEST")
    runtime = root / "runtime"
    exports = "\n".join(f"export {name}={shlex.quote(value)}" for name, value in os.environ.items()
                        if name.isidentifier() and name not in ("_", "PWD", "SHLVL"))
    runtime.write_text(f"#!/usr/bin/env bash\n{exports}\nexec {shlex.quote(guest)} --ipc-port 0 \"$@\"\n")
    runtime.chmod(0o700)
    launcher = root / "launcher"
    shutil.copyfile(INFRA / "launch-runtime.sh", launcher)
    launcher.chmod(0o700)
    log = root / "runtime.log"
    if not log.is_symlink():
        log.unlink(missing_ok=True)
        log.symlink_to(place["status"] / "rust-runtime.log")
    os.execv(sys.executable, [
        sys.executable, str(SUPERVISOR), "--data-dir", str(place["data"]),
        "--workspace-root", str(place["checkout"]), "--status-dir", str(place["status"]),
        "--launcher", str(launcher), "--binary", str(runtime),
        "--recovery-root", str(place["recovery"]), "--update-state", str(place["updates"]),
        "--update-helper", str(root / "no-update-helper"), "--update-layout", "root", "serve"])


def launch(root, words):
    place = paths(root)
    environment = {**os.environ, **dict(word.split("=", 1) for word in words),
                   "ZUSE_USER_DATA": str(place["data"]),
                   "ZUSE_CLOUD_WORKSPACE_ROOT": str(place["checkout"]),
                   "ZUSE_WORKSPACE_RUNTIME_STATUS_DIR": str(place["status"]),
                   "ZUSE_RUNTIME_BINARY": str(root / "runtime"),
                   "ZUSE_RUNTIME_SUPERVISOR": str(SUPERVISOR)}
    os.execve(str(root / "launcher"), [str(root / "launcher")], environment)


def ping(root):
    return json.loads(subprocess.check_output(
        [sys.executable, str(SUPERVISOR), "--data-dir", str(root / "data"), "ping"], timeout=15))


def kill_runtime(root):
    pid = ping(root)["childPid"]
    if not pid:
        raise SystemExit("the computer's runtime is not running")
    os.kill(pid, signal.SIGKILL)
    return pid


if __name__ == "__main__":
    os.umask(0o077)
    verb, where, *rest = sys.argv[1:]
    if verb == "boot":
        boot(Path(where))
    elif verb == "launch":
        launch(Path(where), rest)
    elif verb == "kill-runtime":
        print(kill_runtime(Path(where)))
    else:
        raise SystemExit(__doc__)

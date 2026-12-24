#!/usr/bin/env python3
"""One local computer: its files, its resident supervisor and its launcher.

    computer.py boot <root>                    power on: becomes the supervisor
    computer.py launch <root> NAME=value...    hand it a launch, as the server does
    computer.py kill-runtime <root>            SIGKILL the runtime, nothing else
    computer.py pause-runtime <root>           SIGSTOP it: it takes nothing up
    computer.py resume-runtime <root>          SIGCONT it

The supervisor and the launcher are the ones installed on real computers
(infra/cloud), so a killed runtime is relaunched, a runtime asleep with its
memory is woken and a cold one is started from its disk by the same code.
Linux only: they read /proc.
"""
import hashlib
import json
import os
from pathlib import Path
import shlex
import shutil
import signal
import subprocess
import sys
import time

INFRA = Path(__file__).resolve().parents[3] / "infra/cloud"
SUPERVISOR = INFRA / "runtime-supervisor.py"


# The supervisor and the runtime listen on Unix sockets under the data folder,
# and a socket's path holds 107 bytes: a computer's own folder, named by its
# long id, is too deep for them. The data lives here, linked from that folder.
SHORT = Path(f"/tmp/zuse-computers-{os.getuid()}")


def data_folder(root):
    return SHORT / hashlib.sha256(str(root.resolve()).encode()).hexdigest()[:16] / "data"


def paths(root):
    return {"data": data_folder(root),
            **{name: root / name for name in ("checkout", "home", "status", "recovery", "updates")}}


def link_data(root):
    """Make the short folder and its link, and drop those of deleted computers."""
    SHORT.mkdir(mode=0o700, exist_ok=True)
    if SHORT.is_symlink() or SHORT.stat().st_uid != os.getuid():
        raise SystemExit(f"{SHORT} is not this user's folder")
    for old in SHORT.iterdir():
        # A folder this young may be another computer's, still without its link.
        if not (old / "computer").exists() and time.time() - old.lstat().st_mtime > 60:
            shutil.rmtree(old, ignore_errors=True)
    folder = data_folder(root).parent
    folder.mkdir(mode=0o700, exist_ok=True)
    for link, target in ((folder / "computer", root.resolve()), (root / "data", folder / "data")):
        if not link.is_symlink():
            link.symlink_to(target)


def remove_data(computers):
    """Remove the short folders of the computers kept in `computers`, whose
    stack has stopped. Those of any other run stay: they may be in use."""
    if SHORT.is_symlink() or not SHORT.is_dir():
        return
    for folder in SHORT.iterdir():
        link = folder / "computer"
        if link.is_symlink() and Path(os.readlink(link)).parent == computers.resolve():
            shutil.rmtree(folder, ignore_errors=True)


def boot(root):
    link_data(root)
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
        [sys.executable, str(SUPERVISOR), "--data-dir", str(data_folder(root)), "ping"], timeout=15))


RUNTIME_SIGNALS = {"kill-runtime": signal.SIGKILL, "pause-runtime": signal.SIGSTOP,
                   "resume-runtime": signal.SIGCONT}


def signal_runtime(root, sent):
    pid = ping(root)["childPid"]
    if not pid:
        raise SystemExit("the computer's runtime is not running")
    os.kill(pid, sent)
    return pid


if __name__ == "__main__":
    os.umask(0o077)
    verb, where, *rest = sys.argv[1:]
    if verb == "boot":
        boot(Path(where))
    elif verb == "launch":
        launch(Path(where), rest)
    elif verb in RUNTIME_SIGNALS:
        print(signal_runtime(Path(where), RUNTIME_SIGNALS[verb]))
    else:
        raise SystemExit(__doc__)

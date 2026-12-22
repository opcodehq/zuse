"""Fault switches for the loopback stack: what the gate's `fault(...)` pulls.

    flows.py fault restart-runtime <workspace> [crash]   the computer's runtime
        stops (SIGTERM, or SIGKILL with `crash`) and starts again with the same
        command line, as the supervisor does on a real computer
    flows.py fault model <mode> [count]   the scripted model's next `count`
        requests (default 1) behave as `mode`: stall (accepts the request and
        sends nothing), keepalive (sends only keepalives), error (fails once),
        or ok (clears the switch)
"""
import json
import os
from pathlib import Path
import signal
import subprocess
import time

from launch import DIRECTORY, STATE, json_http


def guest(workspace):
    """The running guest for `workspace`: (pid, argv, environment, cwd)."""
    root = STATE / "computers" / workspace
    starts = [line.split() for line in (root / "usage.log").read_text().splitlines()
              if line.startswith("start ")]
    relaunched = root / "relaunched.pid"
    pid = int(relaunched.read_text()) if relaunched.exists() else int(starts[-1][2])
    proc = Path("/proc") / str(pid)
    argv = (proc / "cmdline").read_bytes().split(b"\0")[:-1]
    environment = dict(item.split(b"=", 1) for item in (proc / "environ").read_bytes().split(b"\0") if b"=" in item)
    return pid, argv, environment, os.readlink(proc / "cwd")


def restart_runtime(workspace, how="stop"):
    pid, argv, environment, cwd = guest(workspace)
    os.kill(pid, signal.SIGKILL if how == "crash" else signal.SIGTERM)
    for _ in range(200):
        if not (Path("/proc") / str(pid)).exists() or "zombie" in (Path("/proc") / str(pid) / "status").read_text().lower():
            break
        time.sleep(0.05)
    else:
        os.kill(pid, signal.SIGKILL)
    root = STATE / "computers" / workspace
    with (root / "runtime.log").open("ab") as log:
        child = subprocess.Popen(argv, env=environment, cwd=cwd, stdin=subprocess.DEVNULL,
                                 stdout=subprocess.DEVNULL, stderr=log, start_new_session=True)
    (root / "relaunched.pid").write_text(str(child.pid))
    with (STATE / "fault-pids").open("a") as pids:
        pids.write(f"{child.pid}\n")
    return {"stopped": pid, "started": child.pid, "how": how}


def model(mode, count="1"):
    return json_http(f"{DIRECTORY}/fixture/model-fault", {"mode": mode, "count": int(count)})


def main(arguments):
    switches = {"restart-runtime": restart_runtime, "model": model}
    if not arguments or arguments[0] not in switches:
        print(__doc__)
        return 2
    print(json.dumps(switches[arguments[0]](*arguments[1:])))
    return 0

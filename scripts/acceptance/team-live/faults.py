"""Fault switches for the loopback stack: what the gate's `fault(...)` pulls.

    flows.py fault kill-runtime <workspace>   SIGKILL the runtime of that
        computer and nothing else; its supervisor starts it again
    flows.py fault model <mode> [count]   the credit models' next `count` turn
        requests (default 1) behave as `mode`: stall (accepts the request and
        sends nothing), keepalive (sends only keepalives), error (fails), or
        ok (clears the switch)
    flows.py fault prompts <text>   how often a model was given a message
        containing <text>, and how many images came with it (a reading, not a
        fault)

A computer's sleep and the server's restart are not here: the app's own Sleep
and the target's `restartApiCommand` do those.
"""
import json
from pathlib import Path
import subprocess
import sys

from launch import DIRECTORY, STATE, json_http

COMPUTER = Path(__file__).resolve().with_name("computer.py")


def computer(workspace):
    """The running computer whose supervisor was launched for `workspace`."""
    for root in (STATE / "computers").iterdir():
        supervised = root / "data/cloud-runtime-supervision.json"
        if supervised.is_file() and workspace in supervised.read_text():
            return root
    raise SystemExit(f"no local computer runs {workspace}")


def kill_runtime(workspace):
    killed = subprocess.run([sys.executable, str(COMPUTER), "kill-runtime", str(computer(workspace))],
                            check=True, capture_output=True, text=True).stdout.strip()
    return {"killed": int(killed)}


def model(mode, count="1"):
    return json_http(f"{DIRECTORY}/fixture/model-fault", {"mode": mode, "count": int(count)})


def prompts(text):
    rows = [json.loads(line) for line in (STATE / "services.jsonl").read_text().splitlines()]
    seen = [row for row in rows if row["service"] in ("model", "credit-model") and row.get("turn")
            and text in row["prompt"]]
    return {"requests": len(seen), "images": sum(row.get("images", 0) for row in seen)}


def main(arguments):
    switches = {"kill-runtime": kill_runtime, "model": model, "prompts": prompts}
    if not arguments or arguments[0] not in switches:
        print(__doc__)
        return 2
    print(json.dumps(switches[arguments[0]](*arguments[1:])))
    return 0

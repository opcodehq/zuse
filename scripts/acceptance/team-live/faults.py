"""Fault switches for the loopback stack: what the gate's `fault(...)` pulls.

    flows.py fault kill-runtime <workspace>   SIGKILL the runtime of that
        computer and nothing else; its supervisor starts it again. It waits
        ZUSE_FAULT_KILL_AFTER seconds first (default 0)
    flows.py fault pause-runtime|resume-runtime <workspace>   that runtime
        stands still, so its computer takes no message up, and goes on
    flows.py fault kill-starting arm|status   SIGKILL the runtime of the next
        new computer the moment it says its chat is ready, the first instant
        a relaunch has only the disk to start from (KILL-13)
    flows.py fault model <mode> [count]   the credit models' next `count` turn
        requests (default 1) behave as `mode`: stall (accepts the request and
        sends nothing), keepalive (sends only keepalives), error (its stream
        says server_error), unavailable (answers 502), slow (a long answer, a
        line every quarter second for 30 s), or ok (clears the switch)
    flows.py fault drop-connection <seconds>   the app's connections to the
        server are cut and new ones refused for that long; the server and the
        computers stay up and connected (link.py)
    flows.py fault prompts <text>   how often a model was given a message
        containing <text>, and how many images came with it (a reading, not a
        fault)
    flows.py fault given <text>     the messages containing <text> that reached
        the scripted Claude agent, in the order it got them (a reading, not a
        fault)
    flows.py fault heavy-account <workspace>   gives that chat's account what a
        year of use leaves (heavy-account.sql)
    flows.py fault database-sent    what the database sent the API since the
        last time this was asked, and the statements most of it was for (a
        reading, not a fault)
    flows.py fault failures-told    how often a model was told that a worker
        thread failed (a reading, not a fault)
    flows.py fault slow-answer <text>   how far the last slow answer to a
        message containing <text> got (`ended`: null while it runs, `cut` or
        `finished`), and the server's record of what it cost (a reading)

A computer's sleep and the server's restart are not here: the app's own Sleep
and the target's `restartApiCommand` do those.
"""
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import time

import database_link
from database import DATABASE, PG, SCHEMA
from launch import DIRECTORY, STATE, json_http

COMPUTER = Path(__file__).resolve().with_name("computer.py")


def computer(workspace):
    """The running computer whose supervisor was launched for `workspace`."""
    for root in (STATE / "computers").iterdir():
        supervised = root / "data/cloud-runtime-supervision.json"
        if supervised.is_file() and workspace in supervised.read_text():
            return root
    raise SystemExit(f"no local computer runs {workspace}")


def on_runtime(verb, workspace):
    return int(subprocess.run([sys.executable, str(COMPUTER), verb, str(computer(workspace))],
                              check=True, capture_output=True, text=True).stdout.strip())


def kill_runtime(workspace):
    time.sleep(float(os.environ.get("ZUSE_FAULT_KILL_AFTER", "0")))
    return {"killed": on_runtime("kill-runtime", workspace)}


def pause_runtime(workspace):
    return {"paused": on_runtime("pause-runtime", workspace)}


def resume_runtime(workspace):
    return {"resumed": on_runtime("resume-runtime", workspace)}


READY = b"serving workspace gateway"


def kill_starting(verb):
    result = STATE / "kill-starting.json"
    if verb == "status":
        return json.loads(result.read_text()) if result.exists() else {"armed": True}
    computers = STATE / "computers"
    known = {root.name for root in computers.iterdir()} if computers.is_dir() else set()
    if verb == "arm":
        result.unlink(missing_ok=True)
        subprocess.Popen([sys.executable, str(Path(__file__).resolve()), *sorted(known)],
                         stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                         stderr=subprocess.DEVNULL, start_new_session=True)
        return {"armed": True}
    raise SystemExit("kill-starting takes arm or status")


def watch_starting(known):
    from computer import ping
    deadline = time.time() + 180
    pids = {}
    while time.time() < deadline:
        for root in (STATE / "computers").glob("*"):
            if root.name in known:
                continue
            log = root / "runtime.log"
            # The child's pid is asked for ahead of time: the kill itself
            # must not wait for an answer from the supervisor.
            if root not in pids:
                try:
                    if pid := ping(root)["childPid"]:
                        pids[root] = pid
                except (OSError, ValueError, KeyError, subprocess.SubprocessError):
                    pass
            elif log.exists() and READY in log.read_bytes():
                os.kill(pids[root], signal.SIGKILL)
                draft = STATE / "kill-starting.new"
                draft.write_text(json.dumps({"killed": pids[root], "computer": root.name}))
                draft.rename(STATE / "kill-starting.json")
                return
        time.sleep(0.002)


def drop_connection(seconds):
    # The gate ran this through a shell: the app is the nearest test process.
    pid = os.getpid()
    while not Path(f"/proc/{pid}/comm").read_text().startswith("zuse_ui"):
        pid = int(Path(f"/proc/{pid}/stat").read_text().rpartition(")")[2].split()[1])
        if pid <= 1:
            raise SystemExit("drop-connection is run by the gate: no app process above this one")
    order = STATE / "link-cut.json"
    draft = order.with_suffix(".new")
    draft.write_text(json.dumps({"pid": pid, "until": time.time() + float(seconds)}))
    draft.rename(order)
    while order.exists():
        time.sleep(0.02)
    return {"cut": pid, "seconds": float(seconds)}


def model(mode, count="1"):
    return json_http(f"{DIRECTORY}/fixture/model-fault", {"mode": mode, "count": int(count)})


def prompts(text):
    rows = [json.loads(line) for line in (STATE / "services.jsonl").read_text().splitlines()]
    seen = [row for row in rows if row["service"] in ("model", "credit-model") and row.get("turn")
            and text in row["prompt"]]
    return {"requests": len(seen), "images": sum(row.get("images", 0) for row in seen)}


def given(text):
    messages = []
    for line in (STATE / "model-wire.log").read_text(errors="replace").splitlines():
        if " < user " not in line or text not in line:
            continue
        # The fields before the message hold neither a quote nor a bracket.
        content = json.loads(re.search(r'["\[].*', line).group())
        messages.append(content if isinstance(content, str) else json.dumps(content))
    return {"messages": messages}


def failures_told():
    # The engine words every thread's outcome as "## name (kind, event id)".
    return {"times": prompts("(failed, event ")["requests"]}


def heavy_account(workspace):
    made = subprocess.run(
        ["psql", *PG, "-XAtq", "-v", "ON_ERROR_STOP=1", "-v", f"chat={workspace}", "-d", DATABASE,
         "-f", str(COMPUTER.with_name("heavy-account.sql"))],
        env={**os.environ, "PGOPTIONS": f"-c search_path={SCHEMA}"},
        check=True, stdout=subprocess.PIPE, text=True).stdout
    return json.loads(made)


def database_sent():
    time.sleep(0.6)   # the link writes its count every quarter of a second
    now = database_link.sent(STATE)
    last = STATE / database_link.READ
    before = json.loads(last.read_text()) if last.exists() else {"bytes": 0, "statements": {}}
    last.write_text(json.dumps(now))
    return database_link.between(before, now)


def slow_answer(text):
    from evidence import sql
    rows = [json.loads(line) for line in (STATE / "services.jsonl").read_text().splitlines()]
    asked = [row["request"] for row in rows if row["service"] == "credit-model" and row["fault"] == "slow"
             and text in row["prompt"]]
    if not asked:
        return {"requests": 0}
    seen = [row for row in rows if row["service"] == "slow-answer" and row["request"] == asked[-1]]
    state, charged, written = (sql("SELECT state, coalesce(actual_micros, 0), coalesce(output_tokens, 0) "
                                   f"FROM zuse_inference_requests WHERE request_id='{asked[-1]}'").strip()
                               or "||").split("|")
    return {"requests": len(asked), "lines": seen[-1]["lines"] if seen else 0,
            "ended": seen[-1]["ended"] if seen else None, "state": state, "chargedMicros": int(charged or 0),
            "outputTokens": int(written or 0)}


def main(arguments):
    switches = {"kill-runtime": kill_runtime, "pause-runtime": pause_runtime,
                "resume-runtime": resume_runtime, "kill-starting": kill_starting, "drop-connection": drop_connection, "model": model, "prompts": prompts,
                "given": given, "failures-told": failures_told,
                "heavy-account": heavy_account, "database-sent": database_sent,
                "slow-answer": slow_answer}
    if not arguments or arguments[0] not in switches:
        print(__doc__)
        return 2
    print(json.dumps(switches[arguments[0]](*arguments[1:])))
    return 0


# `kill-starting arm` runs this file on its own, to outlive the switch.
if __name__ == "__main__":
    watch_starting(set(sys.argv[1:]))

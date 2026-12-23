#!/usr/bin/env python3
"""Start one fixture person's engine on the running loopback stack (scripts/acceptance/team-live), the way launch.py
does without --api-only, serving the given web build. The stack's own environment variables (ZUSE_TEAM_LIVE_STATE,
ZUSE_TEAM_LIVE_PORT, CARGO_TARGET_DIR, ...) must be the ones the stack was started with.

    python3 apps/web-solid/e2e/real-stack/engine.py alice <folder of the built web app>

Writes the engine's origin and browser token to <state>/clients.json and leaves the engine running; its log is
<state>/<person>-client.log and its process id <state>/<person>-client.pid.
"""
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[4]
sys.path.insert(0, str(ROOT / "scripts/acceptance/team-live"))

import launch  # noqa: E402
from services import PEOPLE  # noqa: E402

person, assets = sys.argv[1], Path(sys.argv[2]).resolve()
index = list(PEOPLE).index(person)
signed_in = launch.json_http(f"{launch.DIRECTORY}/fixture/sign-in/{person}")
profile = launch.STATE / "profiles" / person
(profile / "account").mkdir(parents=True, exist_ok=True)
(profile / "account" / "session.json").write_text(json.dumps({
    "refreshToken": signed_in["refresh_token"],
    "user": {"id": signed_in["user"]["id"], "email": signed_in["user"]["email"], "name": person.title()}}))
port = launch.PORT + 10 + index
token = secrets.token_urlsafe(32)
with (launch.STATE / f"{person}-client.log").open("w") as log:
    engine = subprocess.Popen(
        [launch.CLI, "--ipc-port", str(launch.PORT + 20 + index), "serve", "--listen", f"127.0.0.1:{port}",
         "--assets", assets, f"--token={token}"],
        cwd=ROOT, env={**launch.local_environment(), "ZUSE_DATA_DIR": str(profile)},
        stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
(launch.STATE / f"{person}-client.pid").write_text(str(engine.pid))
origin = f"http://127.0.0.1:{port}"
for _ in range(200):
    try:
        socket.create_connection(("127.0.0.1", port), timeout=1).close()
        break
    except OSError:
        if engine.poll() is not None:
            raise SystemExit(f"the engine exited, see {launch.STATE / (person + '-client.log')}")
        time.sleep(0.1)
else:
    raise SystemExit("the engine never listened")
clients = launch.STATE / "clients.json"
known = json.loads(clients.read_text()) if clients.exists() else {}
old = os.umask(0o077)
clients.write_text(json.dumps({**known, person: {"origin": origin, "browserToken": token}}))
os.umask(old)
print(f"{person}'s engine serves {assets} at {origin}")

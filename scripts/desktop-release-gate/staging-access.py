#!/usr/bin/env python3
"""Staging access for the desktop release gate (scripts/desktop-release-gate.sh).

Installed on the staging host as /root/e2e/desktop-gate-access.py:

  desktop-gate-access.py token        # print a fresh owner access token (stdout only)
  desktop-gate-access.py restart-api  # restart the staging API container

CI reaches it with a key that can run nothing else, in authorized_keys:

  command="/root/e2e/desktop-gate-access.py",no-port-forwarding,no-agent-forwarding,no-X11-forwarding,no-pty ssh-ed25519 AAAA… desktop-release-gate

so the verb comes from SSH_ORIGINAL_COMMAND. Prints nothing else: never
logs the token. Refreshes go through the owner-canary operation.lock so the
gate never races another kit for the rotating refresh token.
"""
import fcntl
import importlib.util
import os
import subprocess
import sys
from pathlib import Path

CANARY = Path("/etc/zuse/cloud/staging/owner-canary")
OWNER = "user_01M0HA239JJ7P73AA1X5M8KDHF"
API_CONTAINER = "zuse-staging-api-1"


def token():
    spec = importlib.util.spec_from_file_location("canary", CANARY / "staging-github-canary.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    descriptor = os.open(CANARY / "operation.lock", os.O_RDWR | os.O_CREAT, 0o600)
    try:
        fcntl.flock(descriptor, fcntl.LOCK_EX)
        canary = module.Canary(CANARY, OWNER)
        session = module.device.read_private(CANARY / "session.json") or {}
        # Hand out tokens with at least three minutes left, so the desktop
        # engine never needs to refresh on its own.
        if session.get("expiresAt", 0) <= canary.flow.now() + 180:
            canary.flow.refresh()
        value = canary.credential()
    finally:
        os.close(descriptor)
    sys.stdout.write(value)


def restart_api():
    subprocess.run(["docker", "restart", API_CONTAINER], check=True, stdout=subprocess.DEVNULL)
    print("restarted")


def main():
    words = sys.argv[1:] or os.environ.get("SSH_ORIGINAL_COMMAND", "").split()
    verb = words[-1] if words else ""
    if verb == "token":
        token()
    elif verb == "restart-api":
        restart_api()
    else:
        raise SystemExit("usage: desktop-gate-access.py token|restart-api")


if __name__ == "__main__":
    main()

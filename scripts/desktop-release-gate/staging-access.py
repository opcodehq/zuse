#!/usr/bin/env python3
"""Staging access for the desktop release gate (scripts/desktop-release-gate.sh).

Installed on the staging host as /root/e2e/desktop-gate-access.py:

  desktop-gate-access.py token        # print a fresh owner access token (stdout only)
  desktop-gate-access.py restart-api  # restart the staging API container
  desktop-gate-access.py slack-mention NONCE [THREAD_TS]
      # sign and deliver a Slack @mention of the bot to the staging API, as
      # Slack would; prints {"channel", "ts"}. The signing secret stays here.

CI reaches it with a key that can run nothing else, in authorized_keys:

  command="/root/e2e/desktop-gate-access.py",no-port-forwarding,no-agent-forwarding,no-X11-forwarding,no-pty ssh-ed25519 AAAA… desktop-release-gate

so the verb comes from SSH_ORIGINAL_COMMAND. Prints nothing else: never
logs the token. Refreshes go through the owner-canary operation.lock so the
gate never races another kit for the rotating refresh token.
"""
import fcntl
import hashlib
import hmac
import importlib.util
import json
import os
import re
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

CANARY = Path("/etc/zuse/cloud/staging/owner-canary")
OWNER = "user_01M0HA239JJ7P73AA1X5M8KDHF"
API_CONTAINER = "zuse-staging-api-1"
# The staging Slack workspace the gate mentions the bot in:
# {"team_id", "user_id" (a linked member), "bot_user_id", "channel"}.
SLACK_GATE = Path("/etc/zuse/cloud/staging/slack-gate.json")
SLACK_EVENTS = "https://api-rust-stag.zuse.sh/slack/events"
WORD = re.compile(r"^[A-Za-z0-9.-]{1,64}$")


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


def slack_mention(nonce, thread=None):
    if not WORD.match(nonce) or (thread and not WORD.match(thread)):
        raise SystemExit("slack-mention: bad arguments")
    if not SLACK_GATE.exists():
        raise SystemExit(f"slack-mention: {SLACK_GATE} is missing (slack-gate not set up)")
    gate = json.loads(SLACK_GATE.read_text())
    secret = subprocess.run(
        ["docker", "exec", API_CONTAINER, "printenv", "SLACK_SIGNING_SECRET"],
        check=True, capture_output=True, text=True,
    ).stdout.strip()
    now = time.time()
    ts = f"{now:.6f}"
    event = {
        "type": "app_mention",
        "user": gate["user_id"],
        "text": f"<@{gate['bot_user_id']}> Release gate {nonce}: reply with one short sentence. Use no tools.",
        "ts": ts,
        "channel": gate["channel"],
        "event_ts": ts,
    }
    if thread:
        event["thread_ts"] = thread
    body = json.dumps({
        "team_id": gate["team_id"],
        "api_app_id": gate.get("api_app_id", ""),
        "event": event,
        "type": "event_callback",
        "event_id": f"EvGate{nonce.replace('-', '').replace('.', '')}",
        "event_time": int(now),
        "authorizations": [{"team_id": gate["team_id"], "user_id": gate["bot_user_id"], "is_bot": True}],
    }).encode()
    stamp = str(int(now))
    signature = "v0=" + hmac.new(secret.encode(), b"v0:" + stamp.encode() + b":" + body, hashlib.sha256).hexdigest()
    request = urllib.request.Request(SLACK_EVENTS, data=body, method="POST", headers={
        "content-type": "application/json",
        "x-slack-request-timestamp": stamp,
        "x-slack-signature": signature,
    })
    with urllib.request.urlopen(request, timeout=20) as response:
        response.read()
    sys.stdout.write(json.dumps({"channel": gate["channel"], "ts": ts}))


def main():
    words = sys.argv[1:] or os.environ.get("SSH_ORIGINAL_COMMAND", "").split()
    # The verb follows the script's own path when SSH passes the command.
    words = [word for word in words if not word.endswith("desktop-gate-access.py")]
    verb, args = (words[0], words[1:]) if words else ("", [])
    if verb == "token" and not args:
        token()
    elif verb == "restart-api" and not args:
        restart_api()
    elif verb == "slack-mention" and 1 <= len(args) <= 2:
        slack_mention(*args)
    else:
        raise SystemExit("usage: desktop-gate-access.py token|restart-api|slack-mention NONCE [THREAD_TS]")


if __name__ == "__main__":
    main()

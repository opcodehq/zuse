#!/usr/bin/env python3
"""Model credential verifier for the local provider CLI."""
import json
import sys

request = json.load(sys.stdin)
if request["agent"] != "claude" or request["method"] not in ("api-key", "setup-token"):
    print(json.dumps({"event": "error", "code": "auth_method_unsupported"}))
    sys.exit(1)
if not request["secret"].startswith("team-live-"):
    print(json.dumps({"event": "error", "code": "auth_verification_failed"}))
    sys.exit(1)
print(json.dumps({"event": "verified", "credential": {
    "formatVersion": 1, "agent": request["agent"], "method": request["method"],
    "secret": request["secret"], "expiresAt": None, "accountLabel": "Team Live",
    "providerAccountId": None}}))

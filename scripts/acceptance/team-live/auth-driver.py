#!/usr/bin/env python3
"""Model credential verifier against the loopback provider."""
import json
import os
import sys
from urllib.error import URLError
from urllib.parse import urlsplit
from urllib.request import Request, urlopen

request = json.load(sys.stdin)
if request["agent"] != "claude" or request["method"] not in ("api-key", "setup-token"):
    print(json.dumps({"event": "error", "code": "auth_method_unsupported"}))
    sys.exit(1)
secret = request["secret"]

if request["method"] == "api-key":
    origin = os.environ.get("ZUSE_LOCAL_DIRECTORY_ORIGIN", "").rstrip("/")
    parsed = urlsplit(origin)
    verified = False
    if parsed.scheme == "http" and parsed.hostname == "127.0.0.1":
        try:
            probe = Request(origin + "/v1/models", headers={
                "Accept": "application/json",
                "x-api-key": secret,
                "anthropic-version": "2023-06-01",
            })
            with urlopen(probe, timeout=5) as response:
                verified = response.status == 200 and bool(json.load(response).get("data"))
        except (URLError, ValueError):
            pass
else:
    verified = secret.startswith("team-live-")

if not verified:
    print(json.dumps({"event": "error", "code": "auth_verification_failed"}))
    sys.exit(1)
print(json.dumps({"event": "verified", "credential": {
    "formatVersion": 1, "agent": request["agent"], "method": request["method"],
    "secret": secret, "expiresAt": None, "accountLabel": "Team Live",
    "providerAccountId": None}}))

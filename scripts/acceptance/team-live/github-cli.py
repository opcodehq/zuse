#!/usr/bin/env python3
"""Serve the fixture pull request through the desktop's read-only gh command."""

import json
import os
import sys
from urllib.request import ProxyHandler, build_opener


def main(args):
    if len(args) != 5 or args[:4] != ["pr", "view", "https://github.com/team-live/test/pull/1", "--json"]:
        raise SystemExit("This command is unavailable in the loopback GitHub fixture.")

    # A computer's processes know the stack by its services' origin only.
    port = int(os.environ.get("ZUSE_TEAM_LIVE_PORT", "18540")) + 1
    origin = os.environ.get("ZUSE_LOCAL_DIRECTORY_ORIGIN") or f"http://127.0.0.1:{port}"
    opener = build_opener(ProxyHandler({}))
    with opener.open(f"{origin.rstrip('/')}/repos/team-live/test/pulls/1", timeout=5) as response:
        pull = json.load(response)
    detail = {
        "number": pull["number"],
        "title": pull["title"],
        "body": pull.get("body", ""),
        "url": pull["html_url"],
        "baseRefName": pull["base"]["ref"],
        "headRefName": pull["head"]["ref"],
        "headRefOid": pull["head"]["sha"],
        "headRepository": {"nameWithOwner": pull["head"]["repo"]["full_name"]},
        "isDraft": pull["draft"],
        "state": pull["state"].upper(),
    }
    fields = args[4].split(",")
    print(json.dumps({field: detail[field] for field in fields if field in detail}))


if __name__ == "__main__":
    main(sys.argv[1:])

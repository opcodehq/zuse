#!/usr/bin/env python3
"""Preserve the real guest credential broker when Git rewrites its transport."""
import os
import re
import subprocess
import sys
from urllib.parse import urlsplit


if sys.argv[1:] == ["get"]:
    values = dict(line.strip().split("=", 1) for line in sys.stdin if "=" in line)
    origin = urlsplit(os.environ["ZUSE_LOCAL_DIRECTORY_ORIGIN"])
    path = values.get("path", "").removeprefix("git/")
    if (origin.scheme == "http" and origin.hostname == "127.0.0.1"
            and values.get("protocol") == "http" and values.get("host") == origin.netloc
            and values.get("path", "").startswith("git/")
            and re.fullmatch(r"(?:team-live|alice|bruno|chen|dana|eli)/test\.git", path)):
        env = {name: value for name, value in os.environ.items()
               if name not in ("GIT_CONFIG_PARAMETERS", "GIT_CONFIG_COUNT")}
        env["GIT_TERMINAL_PROMPT"] = "0"
        result = subprocess.run(["/usr/bin/git", "credential", "fill"], env=env,
                                input=f"protocol=https\nhost=github.com\npath={path}\n\n",
                                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        if result.returncode == 0:
            for line in result.stdout.splitlines():
                if line.startswith(("username=", "password=")):
                    print(line)

#!/bin/bash
# Prepares a job on the maintainer's Mac (see mac-runner.yml), the one
# self-hosted runner. Its checkout is shared by every job on that Mac, so it
# keeps the compile jobs' build output instead of a full clean, and it uses
# the Mac's own Python in a throwaway virtual environment: setup-python's
# macOS builds only install on GitHub's runners, and a system or Homebrew
# Python refuses pip installs.
set -euo pipefail
git clean -ffdx -e /target/ -e /target-review/
py=$(command -v python3.12 || command -v python3.13 || command -v python3 || true)
if [ -z "$py" ] || ! "$py" -c 'import sys; sys.exit(sys.version_info < (3, 11))'; then
  echo "::error::Install Python 3.11 or newer on this Mac (for example: brew install python@3.12)"
  exit 1
fi
venv="$RUNNER_TEMP/python"
rm -rf "$venv"
"$py" -m venv "$venv"
echo "$venv/bin" >> "$GITHUB_PATH"
"$venv/bin/python" --version

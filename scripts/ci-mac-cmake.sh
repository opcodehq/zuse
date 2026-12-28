#!/usr/bin/env bash
# The speech engine compiles with CMake. GitHub's Macs come with it; on the
# maintainer's Mac, use an installed one or fetch it for this run only.
set -euo pipefail

for candidate in "$(command -v cmake || true)" /opt/homebrew/bin/cmake /usr/local/bin/cmake /Applications/CMake.app/Contents/bin/cmake; do
  if [ -n "$candidate" ] && [ -x "$candidate" ]; then
    dirname "$candidate" >> "$GITHUB_PATH"
    "$candidate" --version
    exit 0
  fi
done
python3 -m venv "$RUNNER_TEMP/cmake"
"$RUNNER_TEMP/cmake/bin/pip" install --disable-pip-version-check cmake==3.31.6
echo "$RUNNER_TEMP/cmake/bin" >> "$GITHUB_PATH"
"$RUNNER_TEMP/cmake/bin/cmake" --version

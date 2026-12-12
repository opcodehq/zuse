#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
# Timer and subprocess regressions need isolation from other suites on small CI runners.
swift test --no-parallel

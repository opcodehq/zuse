#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
# Timer and subprocess regressions need isolation from other suites on small CI runners.
export ZUSE_CONTRACT="$(bash "$(dirname "$0")/contract.sh")"
swift test --no-parallel

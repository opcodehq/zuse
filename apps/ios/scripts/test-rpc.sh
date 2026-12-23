#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
# Timer and subprocess regressions need isolation from other suites on small CI runners.
export ZUSE_CONTRACT="$(bash "$(dirname "$0")/contract.sh")"
export ZUSE_TRACE_FIXTURES="$ZUSE_CONTRACT/crates/message-trace/fixtures"
swift test --no-parallel

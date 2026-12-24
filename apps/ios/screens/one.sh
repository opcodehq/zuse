#!/bin/bash
# one.sh <name> <test>: one screen test, its result lines, and red unless that very test passed.
export ONLY=$2 ACTION=${ACTION:-test}
log=results/$1.log
bash apps/ios/scripts/test-simulator-one.sh "$DESTINATION" "$PWD/results/$1.xcresult" > "$log" 2>&1; code=$?
grep -E "Test Case .*(passed|failed|skipped)|NativeChatTests.*error: |\.swift:[0-9]+:[0-9]+: error: |BUILD (SUCC|FAIL)|TEST BUILD" "$log" | cut -c1-300 | sort -u | head -30
[ "$ACTION" = test ] || exit $code
[ $code = 0 ] && grep -q "$2.* passed" "$log"

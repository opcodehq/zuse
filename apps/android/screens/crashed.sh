#!/bin/bash
# Red when the phone's log says that our app crashed or stopped answering.
log=$(mktemp)
adb logcat -d > "$log" || exit 2
[ -s "$log" ] || exit 2
if grep -oE '(ANR in|Process:) com\.zuse\.sh[a-z.]*' "$log" | sort | uniq -c | grep .; then exit 1; fi
echo "no crash of the app in $(wc -l < "$log") lines"

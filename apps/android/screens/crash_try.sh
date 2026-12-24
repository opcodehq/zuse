#!/bin/bash
# Shows that crashed.sh passes on a healthy app and fails on one that crashed or hangs.
app=com.zuse.sh.staging; check() { bash apps/android/screens/crashed.sh; }; bad=0
adb logcat -c; adb shell monkey -p $app -c android.intent.category.LAUNCHER 1 > /dev/null 2>&1; sleep 15
adb shell pidof $app > /dev/null || { echo "the app isn't running"; exit 1; }
echo "== healthy"; check && echo "GREEN as it should" || { echo "WRONG"; bad=1; }
echo "== forced crash"; adb shell am crash $app; sleep 5; check; [ $? = 1 ] && echo "RED as it should" || { echo "WRONG"; bad=1; }
adb logcat -c; adb shell am force-stop $app; adb shell monkey -p $app -c android.intent.category.LAUNCHER 1 > /dev/null 2>&1; sleep 15
echo "== healthy again"; check && echo "GREEN as it should" || { echo "WRONG"; bad=1; }
echo "== forced hang"; adb shell "run-as $app kill -STOP \$(pidof $app)"; for i in 1 2 3; do adb shell input tap 500 1200; sleep 10; done; check; [ $? = 1 ] && echo "RED as it should" || { echo "WRONG"; bad=1; }
exit $bad

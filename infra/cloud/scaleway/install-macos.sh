#!/bin/bash
# Run as root on the rented Mac, with a locally verified arm64 runtime binary.
set -euo pipefail
umask 077
[[ "$(uname -s)" == Darwin && "$(uname -m)" == arm64 && "$(id -u)" == 0 ]]
runtime="${1:?path to verified macOS runtime binary}"
scripts="${2:?path to infra/cloud scripts}"
[[ -f "$runtime" && ! -L "$runtime" ]]
"$runtime" --version
for file in launch-runtime.sh launch-recovery.sh runtime-supervisor.py; do
  [[ -f "$scripts/$file" && ! -L "$scripts/$file" ]]
done
# Create one dedicated task identity, preserving an existing identity on retry.
if ! id zuse >/dev/null 2>&1; then
  task_uid="$(dscl . -list /Users UniqueID | awk 'BEGIN {m=500} $2>m {m=$2} END {print m+1}')"
  dscl . -create /Users/zuse
  dscl . -create /Users/zuse UniqueID "$task_uid"
  dscl . -create /Users/zuse PrimaryGroupID 20
  dscl . -create /Users/zuse NFSHomeDirectory /Users/zuse
  dscl . -create /Users/zuse UserShell /bin/bash
fi
if ! dscl . -read /Groups/zuse >/dev/null 2>&1; then
  task_gid="$(dscl . -list /Groups PrimaryGroupID | awk 'BEGIN {m=500} $2>m {m=$2} END {print m+1}')"
  dscl . -create /Groups/zuse
  dscl . -create /Groups/zuse PrimaryGroupID "$task_gid"
fi
[[ "$(dscl . -read /Users/zuse NFSHomeDirectory | awk '{print $2}')" == /Users/zuse ]]
mkdir -p /usr/local/bin /usr/local/lib/zuse /var/lib/zuse/workspace /var/lib/zuse/recovery
chmod 755 /usr/local /usr/local/bin /usr/local/lib /usr/local/lib/zuse
install -m 755 "$runtime" /usr/local/bin/zuse-cloud-runtime
install -m 755 "$scripts/launch-runtime.sh" /usr/local/lib/zuse/launch-rust-runtime-common
install -m 755 "$scripts/launch-recovery.sh" /usr/local/lib/zuse/launch-rust-recovery-common
install -m 644 "$scripts/runtime-supervisor.py" /usr/local/lib/zuse/runtime-supervisor.py
for pair in 'runtime runtime' 'recovery recovery'; do
  read -r name common <<< "$pair"
  cat > "/usr/local/lib/zuse/launch-rust-$name" <<WRAPPER
#!/bin/bash
export ZUSE_USER_DATA=/Users/zuse/.zuse-data
export ZUSE_CLOUD_WORKSPACE_ROOT=/Users/zuse/workspace
exec /usr/local/lib/zuse/launch-rust-$common-common "\$@"
WRAPPER
  chmod 755 "/usr/local/lib/zuse/launch-rust-$name"
done
mkdir -p /Users/zuse/workspace /Users/zuse/.zuse-data
chown zuse:zuse /Users/zuse/workspace /Users/zuse/.zuse-data /var/lib/zuse/workspace /var/lib/zuse/recovery
chmod 700 /Users/zuse/.zuse-data /var/lib/zuse/workspace /var/lib/zuse/recovery
cat > /Library/LaunchDaemons/dev.zuse.workspace-supervisor.plist <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>dev.zuse.workspace-supervisor</string>
<key>ProgramArguments</key><array>
<string>/usr/bin/python3</string><string>/usr/local/lib/zuse/runtime-supervisor.py</string>
<string>--data-dir</string><string>/Users/zuse/.zuse-data</string>
<string>--workspace-root</string><string>/Users/zuse/workspace</string><string>serve</string>
</array>
<key>UserName</key><string>zuse</string>
<key>EnvironmentVariables</key><dict>
<key>HOME</key><string>/Users/zuse</string>
<key>ZUSE_USER_DATA</key><string>/Users/zuse/.zuse-data</string>
<key>ZUSE_CLOUD_WORKSPACE_ROOT</key><string>/Users/zuse/workspace</string>
<key>PATH</key><string>/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin</string>
</dict>
<key>RunAtLoad</key><true/><key>KeepAlive</key><true/>
</dict></plist>
PLIST
chmod 644 /Library/LaunchDaemons/dev.zuse.workspace-supervisor.plist
chown root:wheel /Library/LaunchDaemons/dev.zuse.workspace-supervisor.plist
if launchctl print system/dev.zuse.workspace-supervisor >/dev/null 2>&1; then
  launchctl kickstart -k system/dev.zuse.workspace-supervisor
else
  launchctl bootstrap system /Library/LaunchDaemons/dev.zuse.workspace-supervisor.plist
fi
supervisor_ready=0
for attempt in {1..20}; do
  if sudo -n -u zuse /usr/bin/python3 /usr/local/lib/zuse/runtime-supervisor.py --data-dir /Users/zuse/.zuse-data ping; then
    supervisor_ready=1
    break
  fi
  sleep 1
done
[[ "$supervisor_ready" == 1 ]]
touch /usr/local/lib/zuse/macos-base-installed
chmod 644 /usr/local/lib/zuse/macos-base-installed

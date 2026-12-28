#!/usr/bin/env bash
# Commit a generated package definition to the repository that serves it.
#   PACKAGE_SSH_KEY=... push_package.sh git@host:path.git BRANCH MESSAGE FILES_DIR
# Does nothing when that repository already has the same files.
set -euo pipefail

repository=$1 branch=$2 message=$3 files=$(realpath "$4")
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT

(umask 077 && printf '%s\n' "$PACKAGE_SSH_KEY" > "$work/key")
# https://api.github.com/meta and https://aur.archlinux.org publish these.
cat > "$work/known_hosts" <<'HOSTS'
github.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl
aur.archlinux.org ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEuBKrPzbawxA/k2g6NcyV5jmqwJ2s+zpgZGZ7tpLIcN
HOSTS
export GIT_SSH_COMMAND="ssh -i $work/key -o IdentitiesOnly=yes -o StrictHostKeyChecking=yes -o UserKnownHostsFile=$work/known_hosts"

git clone --depth 1 "$repository" "$work/repository"
cp -R "$files/." "$work/repository/"
cd "$work/repository"
git add -A
if git diff --cached --quiet; then
  echo "$repository is already current."
  exit 0
fi
git -c user.name='Zuse releases' -c user.email='releases@users.noreply.github.com' commit -m "$message"
git push origin "HEAD:$branch"

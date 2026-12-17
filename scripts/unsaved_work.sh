#!/usr/bin/env bash
# List every worktree of this repository whose work exists only on this disk:
# uncommitted changes, or commits its upstream does not have.
# Run before ending a session and right after a restart.
# See internal-docs/reliability/lost-in-flight-work.md.
# Exit status: 0 when nothing is at risk, 1 when something is listed.
set -u
repo=${1:-$(git rev-parse --show-toplevel)} || exit 2
at_risk=0
while read -r key value; do
  [ "$key" = worktree ] || continue
  wt=$value
  [ -d "$wt" ] || continue
  branch=$(git -C "$wt" branch --show-current 2>/dev/null)
  dirty=$(git -C "$wt" status --porcelain 2>/dev/null | wc -l)
  if [ -z "$branch" ]; then
    ahead=0
    note="detached"
  elif git -C "$wt" rev-parse --verify -q '@{upstream}' >/dev/null; then
    ahead=$(git -C "$wt" rev-list --count '@{upstream}..HEAD')
    note="$branch"
  else
    ahead=$(git -C "$wt" rev-list --count HEAD --not --remotes 2>/dev/null || echo 0)
    note="$branch (never pushed)"
  fi
  if [ "$dirty" -gt 0 ] || [ "$ahead" -gt 0 ]; then
    at_risk=1
    printf '%s\t%s\tuncommitted=%s\tunpushed=%s\n' "$wt" "$note" "$dirty" "$ahead"
  fi
done < <(git -C "$repo" worktree list --porcelain)
exit $at_risk

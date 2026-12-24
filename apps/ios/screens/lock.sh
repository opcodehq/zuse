#!/usr/bin/env bash
# GitHub gives a lock to a whole job, never to a step. So a small Linux job holds it for the Mac job:
#   ask   (no lock)  ends when the Mac job is waiting for the lock and nobody else has it or wants it
#   hold  (the lock) ends when the Mac job has cleaned up, or is over in any other way
#   wait  (Mac job)  ends when the holder runs
#   held  (Mac job)  is the holder still running?
set -uo pipefail
every=${EVERY:-10}
# "status conclusion" of a job, or of one of its steps; empty when GitHub does not answer.
job() { gh api "repos/$GITHUB_REPOSITORY/actions/runs/$GITHUB_RUN_ID/jobs?per_page=50" --jq ".jobs[]|select(.name==\"$1\")|\"\(.status) \(.conclusion)\"" 2> /dev/null; }
step() { gh api "repos/$GITHUB_REPOSITORY/actions/runs/$GITHUB_RUN_ID/jobs?per_page=50" --jq ".jobs[]|select(.name==\"iphone\")|.steps[]|select(.name==\"$1\")|.status" 2> /dev/null; }
others() {
  local flow state count total=0
  for flow in desktop-release-gate.yml release.yml; do
    for state in queued in_progress pending waiting requested; do
      count=$(gh api "repos/$GITHUB_REPOSITORY/actions/workflows/$flow/runs?status=$state&per_page=1" --jq .total_count 2> /dev/null) || return 0
      total=$((total + count))
    done
  done
  [ "$total" -gt 0 ]
}
case "$1" in
  ask)
    while :; do
      case "$(job iphone)" in completed*) echo "the Mac job ended without needing the lock"; exit 1 ;; esac
      # A second one waiting would throw the first one out of the queue.
      if [ "$(step 'Wait for the release-gate lock')" = in_progress ] && ! others; then exit 0; fi
      sleep "$every"
    done ;;
  hold)
    while :; do
      case "$(job iphone)" in completed*) break ;; esac
      [ "$(step 'Delete what this run made')" = completed ] && break
      sleep "$every"
    done
    echo "lock released" ;;
  wait)
    end=$((SECONDS + ${LIMIT:-2400}))
    while [ "$SECONDS" -lt "$end" ]; do
      case "$(job lock)" in
        in_progress*) echo "lock taken"; exit 0 ;;
        completed*) echo "the lock job ended early"; exit 1 ;;
      esac
      sleep "$every"
    done
    echo "somebody else had the lock for too long"; exit 1 ;;
  held)
    # No answer from GitHub is not the same as a lost lock.
    case "$(job lock)" in completed*) echo "the lock is gone"; exit 1 ;; esac ;;
esac

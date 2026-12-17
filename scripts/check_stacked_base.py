#!/usr/bin/env python3
"""Keep stacked pull requests from landing on a branch that already merged.

A stacked PR targets its parent's branch. Once the parent is squash-merged,
that branch is dead: merging the child there puts its change nowhere (#1024
landed on #1017's branch 90 minutes after #1017 merged and had to be re-landed
as #1030). See internal-docs/reliability/wrong-merge-base.md.

  check_stacked_base.py pr <number>        before `gh pr merge`: exit 1 when the
                                           PR's base belongs to a merged or
                                           closed PR
  check_stacked_base.py landed <number>    after a merge: exit 1 when the merge
                                           commit is not on main and never will
                                           be (its base PR is already done)
  check_stacked_base.py retarget <number>  after a merge: move open PRs stacked
                                           on the merged PR's branch to the base
                                           it merged into

Needs `gh` signed in (GH_TOKEN in Actions).
"""
import json
import subprocess
import sys

DEFAULT = 'main'


def gh(*args):
    return subprocess.check_output(['gh', *args], text=True)


def gh_json(*args):
    return json.loads(gh(*args))


def dead_base(base_prs):
    """The merged or closed PR that owned a base branch, when no open PR still
    does. `base_prs` are the PRs whose head is the base ({number, state, mergedAt})."""
    if any(pr['state'] == 'OPEN' for pr in base_prs):
        return None
    done = [pr for pr in base_prs if pr['state'] in ('MERGED', 'CLOSED')]
    return max(done, key=lambda p: p.get('mergedAt') or '') if done else None


def describe(base, pr):
    how = f"merged at {pr['mergedAt']}" if pr['state'] == 'MERGED' else 'was closed'
    return f'base {base} belonged to #{pr["number"]}, which {how}'


def base_verdict(base, base_prs, default=DEFAULT):
    """Whether a PR may merge into `base`. Returns (ok, message)."""
    if base == default:
        return True, f'base is {default}'
    dead = dead_base(base_prs)
    if dead:
        return False, (f'{describe(base, dead)}. Merging here never reaches {default}: '
                       f'retarget (gh pr edit <n> --base {default}) and rebase first.')
    if base_prs:
        return True, f'base {base} is still an open PR; the change reaches {default} with it'
    return True, f'base {base} has no PR; check by hand that it will reach {default}'


def landed_verdict(base, base_prs, on_default, merged_at, default=DEFAULT):
    """After a merge into `base` at `merged_at`: (ok, message). `on_default`
    says whether the merge commit is already contained in `default`. A base PR
    that merged after this one carried the change along in its own squash."""
    if base == default or on_default:
        return True, f'the merge commit is on {default}'
    dead = dead_base(base_prs)
    if dead and dead['state'] == 'MERGED' and (dead.get('mergedAt') or '') > merged_at:
        return True, f'folded into #{dead["number"]}, which merged afterwards'
    if dead:
        return False, (f'this change did NOT reach {default}: {describe(base, dead)}. '
                       f'Re-land it with a new PR against {default}.')
    return True, f'not on {default} yet; base {base} is still open or has no PR'


def prs_with_head(branch):
    return gh_json('pr', 'list', '--state', 'all', '--head', branch, '--limit', '20',
                   '--json', 'number,state,mergedAt')


def contained_in(sha, default=DEFAULT):
    compare = gh_json('api', f'repos/{{owner}}/{{repo}}/compare/{default}...{sha}')
    return compare['status'] in ('identical', 'behind')


def main(argv):
    if len(argv) != 3 or argv[1] not in ('pr', 'landed', 'retarget'):
        print(__doc__, file=sys.stderr)
        return 2
    mode, number = argv[1], argv[2]
    pr = gh_json('pr', 'view', number, '--json',
                 'number,state,baseRefName,headRefName,mergeCommit,mergedAt')
    base = pr['baseRefName']
    if mode == 'pr':
        ok, why = base_verdict(base, prs_with_head(base))
    elif mode == 'landed':
        if pr['state'] != 'MERGED':
            print(f'#{number} is not merged')
            return 0
        sha = (pr.get('mergeCommit') or {}).get('oid')
        ok, why = landed_verdict(base, prs_with_head(base), bool(sha) and contained_in(sha),
                                 pr['mergedAt'])
    else:
        if pr['state'] != 'MERGED':
            print(f'#{number} is not merged; nothing to retarget')
            return 0
        children = gh_json('pr', 'list', '--state', 'open', '--base', pr['headRefName'],
                           '--json', 'number')
        for child in children:
            gh('pr', 'edit', str(child['number']), '--base', base)
            gh('pr', 'comment', str(child['number']), '--body',
               f'Retargeted to `{base}`: its base #{number} merged, so `{pr["headRefName"]}` '
               f'is done. Rebase onto `{base}` (`git rebase --onto origin/{base} '
               f'origin/{pr["headRefName"]}`) and re-run checks before merging.')
            print(f'retargeted #{child["number"]} to {base}')
        return 0
    print(('ok: ' if ok else 'WRONG BASE: ') + why)
    return 0 if ok else 1


if __name__ == '__main__':
    sys.exit(main(sys.argv))

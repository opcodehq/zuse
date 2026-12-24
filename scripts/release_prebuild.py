#!/usr/bin/env python3
"""Reuse an exact-commit prebuild, waiting only for the platform being released.

With just --commit, record the prebuild run for that commit without waiting.
With --run-id, --platform and --arch, wait for that platform's artifacts in
that run; print an empty run id when its build failed, so the release
compiles that platform itself.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import time
from urllib.parse import urlencode

EXPECTED = {'web-assets', 'unsigned-linux-x86_64', 'unsigned-linux-aarch64',
            'unsigned-macos-aarch64', 'unsigned-macos-x86_64', 'unsigned-windows-x86_64',
            'wsl-engine-x86_64'}
PENDING = ('queued', 'in_progress', 'waiting', 'pending', 'requested')


def api(path):
    return json.loads(subprocess.check_output(['gh', 'api', path], text=True))


def complete_artifacts(repository, run_id, request, expected=EXPECTED):
    names = set()
    page = 1
    while True:
        result = request(f'repos/{repository}/actions/runs/{run_id}/artifacts?per_page=100&page={page}')
        names.update(item['name'] for item in result['artifacts'] if not item['expired'])
        if len(result['artifacts']) < 100:
            return expected <= names
        page += 1


def find_prebuild(repository, commit, request=api):
    """Return (run id, complete) for the exact-commit prebuild, without waiting."""
    query = urlencode({'head_sha': commit, 'event': 'push', 'branch': 'main', 'per_page': 100})
    runs = request(f'repos/{repository}/actions/workflows/prebuild.yml/runs?{query}')['workflow_runs']
    # A successful rerun may exist alongside a failed or pending attempt.
    matching = [run for run in runs if run['head_sha'] == commit and run['head_branch'] == 'main'
                and run['event'] == 'push']
    for run in matching:
        if run['conclusion'] == 'success' and complete_artifacts(repository, run['id'], request):
            return str(run['id']), True
    # An unfinished or partly failed run still has some platforms worth reusing.
    partial = [run for run in matching if run['status'] in PENDING] or matching
    return (str(partial[0]['id']) if partial else ''), False


def platform_artifacts(platform, arch):
    """What one platform's package is made from."""
    names = {'web-assets', f'unsigned-{platform}-{arch}'}
    # The Windows app carries the Linux engine it installs in WSL.
    return names | {f'wsl-engine-{arch}'} if platform == 'windows' else names


def platform_jobs(repository, run_id, platform, arch, request):
    """The prebuild's web job and its compile jobs for this platform."""
    jobs = []
    page = 1
    while True:
        result = request(f'repos/{repository}/actions/runs/{run_id}/jobs?per_page=100&page={page}')
        jobs += result['jobs']
        if len(result['jobs']) < 100:
            break
        page += 1
    # Matrix job names list os, platform, arch and target in that order.
    return [job for job in jobs if job['name'].startswith('binaries / web /') or
            (platform == 'windows' and job['name'].startswith('binaries / wsl-engine /')) or
            (job['name'].startswith('binaries / build (') and f', {platform}, {arch}, ' in job['name'])]


def wait_for_platform(repository, commit, run_id, platform, arch, request=api,
                      sleep=time.sleep, clock=time.monotonic, timeout=7200, queue_timeout=90):
    """Return run_id once this platform's artifacts exist, or '' if it must compile."""
    if not run_id:
        return ''
    expected = platform_artifacts(platform, arch)
    started = clock()
    deadline = started + timeout
    queued_since = None
    announced = False
    while True:
        run = request(f'repos/{repository}/actions/runs/{run_id}')
        # Never accept a different commit, even if the API response changes.
        if run['head_sha'] != commit:
            raise ValueError('Prebuild commit changed while waiting')
        if complete_artifacts(repository, run_id, request, expected):
            return str(run_id)
        failed = [job['name'] for job in platform_jobs(repository, run_id, platform, arch, request)
                  if job['status'] == 'completed' and job['conclusion'] != 'success']
        if failed or run['status'] == 'completed':
            print(f'Prebuild {run_id} has no usable {platform}-{arch} artifacts'
                  f'{" (" + ", ".join(failed) + ")" if failed else ""}; compiling in this release', flush=True)
            return ''
        now = clock()
        if run['status'] in ('queued', 'waiting', 'pending', 'requested'):
            if queued_since is None:
                queued_since = now
            elif now - queued_since >= queue_timeout:
                print(f'Prebuild {run_id} is still {run["status"]} after {queue_timeout}s; '
                      f'compiling {platform}-{arch} in this release instead of waiting', flush=True)
                return ''
        else:
            queued_since = None
        if now >= deadline:
            # Fail rather than silently starting a second multi-hour build.
            raise TimeoutError(f'Prebuild {run_id} is still building {platform}-{arch} after {timeout}s; '
                               'retry after it finishes')
        if not announced:
            print(f'Waiting for {platform}-{arch} in exact-commit prebuild {run_id}', flush=True)
            announced = True
        sleep(30)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--commit', required=True)
    parser.add_argument('--run-id')
    parser.add_argument('--platform')
    parser.add_argument('--arch')
    args = parser.parse_args()
    repository = os.environ['GITHUB_REPOSITORY']
    if args.run_id is None:
        run_id, complete = find_prebuild(repository, args.commit)
        lines = [f'run_id={run_id}', f'complete={str(complete).lower()}']
        print(f'Prebuild run for {args.commit}: {run_id or "none, compiling now"}'
              f'{"" if complete or not run_id else " (still building or partly failed)"}')
    else:
        if not (args.platform and args.arch):
            parser.error('--run-id needs --platform and --arch')
        run_id = wait_for_platform(repository, args.commit, args.run_id, args.platform, args.arch)
        lines = [f'run_id={run_id}']
        print(f'{args.platform}-{args.arch} for {args.commit}: '
              f'{"prebuild run " + run_id if run_id else "compiling in this release"}')
    with Path(os.environ['GITHUB_OUTPUT']).open('a') as output:
        output.write(''.join(line + '\n' for line in lines))


if __name__ == '__main__':
    main()

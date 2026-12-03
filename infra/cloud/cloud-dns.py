#!/usr/bin/env python3
"""Cloud computer name resolution that survives a flaky provider DNS server.

Some provider DNS servers answer a share of lookups with SERVFAIL. glibc, Go,
c-ares and hickory all move on to the next `nameserver` line on SERVFAIL or no
reply, so the fix is a resolv.conf that keeps the provider server first and
lists public resolvers after it:

  nameserver <provider>   (always asked first; private names keep working)
  nameserver 1.1.1.1      (asked only when the provider fails or times out)
  nameserver 8.8.8.8
  options timeout:1 attempts:3

Hostnames reach the public resolvers only for lookups the provider failed.
A local resolver (systemd-resolved, a container's embedded DNS, any loopback
nameserver) already owns retries and is left alone.

The cloud runtime embeds this file and runs it as root at startup and whenever
the provider rewrites /etc/resolv.conf (snapshot restore, boot), so every
command is idempotent. Standard library only; no secret is read or written.

  apply   [--path P]                         rewrite resolv.conf if needed
  certify [--host H] [--count N] [--budget S] resolve H N times, zero failures
"""
import argparse
import ipaddress
import json
import os
import socket
import stat
import sys
import time

VERSION = 1
MARKER = '# zuse-cloud-dns v1'
FALLBACK = ('1.1.1.1', '8.8.8.8')
OPTIONS = ('timeout:1', 'attempts:3')
# glibc reads at most three nameserver lines (MAXNS).
MAX_NAMESERVERS = 3
MAX_BYTES = 65536
DROPPED_OPTIONS = ('timeout:', 'attempts:')


def loopback(address):
    try:
        return ipaddress.ip_address(address.split('%', 1)[0]).is_loopback
    except ValueError:
        return False


def render(text):
    """(new resolv.conf text, None) or (None, skip reason). Idempotent."""
    nameservers, keep, options = [], [], []
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line[0] in '#;':
            continue
        words = line.split()
        key = words[0]
        if key == 'nameserver' and len(words) >= 2:
            if words[1] not in nameservers:
                nameservers.append(words[1])
        elif key == 'options':
            options.extend(words[1:])
        elif key in ('search', 'domain', 'sortlist'):
            keep.append(' '.join(words))
    if not nameservers:
        return None, 'no_nameserver'
    if any(loopback(address) for address in nameservers):
        return None, 'local_resolver'
    provider = [address for address in nameservers if address not in FALLBACK]
    # Order: provider first, then public fallbacks, never more than glibc reads.
    chosen = provider[:MAX_NAMESERVERS - 1]
    for address in FALLBACK:
        if len(chosen) < MAX_NAMESERVERS and address not in chosen:
            chosen.append(address)
    # `rotate` would send a share of every lookup to a public resolver first.
    kept = [option for option in options
            if option != 'rotate' and not option.startswith(DROPPED_OPTIONS)]
    merged = []
    for option in kept + list(OPTIONS):
        if option not in merged:
            merged.append(option)
    lines = [MARKER + ': provider DNS first; public resolvers answer only when it fails.']
    lines += ['nameserver ' + address for address in chosen]
    lines += keep
    lines.append('options ' + ' '.join(merged))
    return '\n'.join(lines) + '\n', None


def nameservers_of(text):
    return [line.split()[1] for line in text.splitlines()
            if line.split()[:1] == ['nameserver'] and len(line.split()) >= 2]


def read_text(path):
    with open(path, 'rb') as source:
        data = source.read(MAX_BYTES + 1)
    if len(data) > MAX_BYTES:
        raise ValueError('resolv_conf_too_large')
    return data.decode('utf-8', 'replace')


def write_text(path, text):
    """Atomic replace; in place when the file is a bind mount (containers)."""
    directory = os.path.dirname(path) or '.'
    temporary = os.path.join(directory, '.zuse-resolv.conf.' + str(os.getpid()))
    data = text.encode()
    fd = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_CLOEXEC, 0o644)
    try:
        try:
            os.write(fd, data)
            os.fchmod(fd, 0o644)
            os.fsync(fd)
        finally:
            os.close(fd)
        try:
            os.replace(temporary, path)
            return 'replaced'
        except OSError as error:
            # A container runtime bind-mounts resolv.conf; it cannot be renamed over.
            if error.errno not in (16, 18):  # EBUSY, EXDEV
                raise
    finally:
        try:
            os.unlink(temporary)
        except FileNotFoundError:
            pass
    fd = os.open(path, os.O_WRONLY | os.O_TRUNC | os.O_CLOEXEC)
    try:
        os.write(fd, data)
        os.fsync(fd)
    finally:
        os.close(fd)
    return 'in-place'


def apply(path='/etc/resolv.conf'):
    try:
        info = os.lstat(path)
    except FileNotFoundError:
        return dict(version=VERSION, status='skipped', reason='missing')
    linked = stat.S_ISLNK(info.st_mode)
    try:
        current = read_text(path)
    except FileNotFoundError:
        return dict(version=VERSION, status='skipped', reason='dangling_link')
    rendered, reason = render(current)
    if rendered is None:
        return dict(version=VERSION, status='skipped', reason=reason)
    if rendered == current and not linked:
        return dict(version=VERSION, status='unchanged', nameservers=nameservers_of(rendered))
    # A link points at a generated file whose manager is not a local resolver
    # (checked above); a regular file keeps the fallback across its rewrites.
    mode = write_text(path, rendered)
    return dict(version=VERSION, status='applied', write=mode, replacedLink=linked,
                nameservers=nameservers_of(rendered))


def certify(host='github.com', count=50, budget=30.0, resolve=None, clock=time.monotonic):
    """Every lookup must succeed, and all of them within the time budget."""
    resolve = resolve or (lambda name: socket.getaddrinfo(name, 443, type=socket.SOCK_STREAM))
    started = clock()
    failures, errors = 0, {}
    for _ in range(count):
        try:
            if not resolve(host):
                raise OSError('empty_answer')
        except OSError as error:
            failures += 1
            name = type(error).__name__ + (':' + str(error.errno) if getattr(error, 'errno', None) else '')
            errors[name] = errors.get(name, 0) + 1
    elapsed = clock() - started
    ok = failures == 0 and elapsed <= budget
    return dict(version=VERSION, status='certified' if ok else 'failed', host=host, count=count,
                failures=failures, errors=errors, elapsedMs=int(elapsed * 1000), budgetMs=int(budget * 1000))


def main(argv):
    parser = argparse.ArgumentParser(prog='cloud-dns')
    commands = parser.add_subparsers(dest='command', required=True)
    apply_parser = commands.add_parser('apply')
    apply_parser.add_argument('--path', default='/etc/resolv.conf')
    certify_parser = commands.add_parser('certify')
    certify_parser.add_argument('--host', default='github.com')
    certify_parser.add_argument('--count', type=int, default=50)
    certify_parser.add_argument('--budget', type=float, default=30.0)
    args = parser.parse_args(argv)
    try:
        if args.command == 'apply':
            result = apply(args.path)
            code = 0
        else:
            if not 1 <= args.count <= 1000 or not 0 < args.budget <= 600:
                raise ValueError('certify_arguments_invalid')
            result = certify(args.host, args.count, args.budget)
            code = 0 if result['status'] == 'certified' else 1
    except (OSError, ValueError) as error:
        result = dict(version=VERSION, status='error', error=type(error).__name__, detail=str(error)[:200])
        code = 2
    print(json.dumps(result, sort_keys=True, separators=(',', ':')))
    return code


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))

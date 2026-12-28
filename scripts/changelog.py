#!/usr/bin/env python3
"""Unreleased changelog entries: one file per pull request in changelog.d/.

    changelog.py check [BASE]                    validate the files; with BASE, also
                                                 refuse entries added to CHANGELOG.md
    changelog.py release X.Y.Z [--hold NAME]...  move the files into CHANGELOG.md
"""
import argparse
from datetime import date
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parent.parent
SECTIONS = ('Added', 'Changed', 'Fixed')
VERSION = re.compile(r'\d+\.\d+\.\d+')
HEADING = re.compile(r'^## \[?([^\]\s]+)', re.MULTILINE)


def parse(name, text):
    """The entries of one file by section. An entry may wrap over several lines."""
    entries, section = {}, None
    for number, line in enumerate(text.splitlines(), 1):
        where = f'changelog.d/{name}:{number}'
        if not line.strip():
            continue
        if line.startswith('#'):
            section = line.removeprefix('### ').strip()
            if section not in SECTIONS:
                raise ValueError(f'{where}: expected ### Added, ### Changed or ### Fixed')
        elif section is None:
            raise ValueError(f'{where}: put the entry under ### Added, ### Changed or ### Fixed')
        elif line.startswith('- ') and line[2:].strip():
            entries.setdefault(section, []).append(line.rstrip())
        elif line[0].isspace() and section in entries:
            entries[section][-1] += '\n' + line.rstrip()
        else:
            raise ValueError(f'{where}: start each entry with "- "')
    if not entries:
        raise ValueError(f'changelog.d/{name}: no entries')
    return entries


def read(root):
    directory = root / 'changelog.d'
    paths = sorted(p for p in directory.iterdir() if p.is_file() and p.name != 'README.md')
    for path in paths:
        if path.suffix != '.md':
            raise ValueError(f'changelog.d/{path.name}: use a .md file')
    return {path: parse(path.name, path.read_text(encoding='utf-8')) for path in paths}


def edit_problem(before, after):
    """Why a pull request may not change CHANGELOG.md this way, or None.

    A release adds a version, and rewording old notes adds no entry.
    """
    def versions(text):
        return {v for v in HEADING.findall(text) if VERSION.match(v)}

    def count(text):
        return len(re.findall(r'^- ', text, re.MULTILINE))

    if versions(after) - versions(before) or count(after) <= count(before):
        return None
    return ('This pull request adds an entry to CHANGELOG.md, which makes every other open '
            'pull request conflict. Put it in its own file instead; see changelog.d/README.md.')


def release(changelog, fragments, version, day):
    """CHANGELOG.md with the fragments as the newest version."""
    if not VERSION.fullmatch(version):
        raise ValueError(f'Expected a version such as 0.31.0, not {version}')
    if version in HEADING.findall(changelog):
        raise ValueError(f'CHANGELOG.md already has {version}')
    if not fragments:
        raise ValueError('No entries in changelog.d to release')
    unreleased = re.search(r'^## Unreleased[ \t]*\n(.*?)(?=^## |\Z)', changelog,
                           re.MULTILINE | re.DOTALL | re.IGNORECASE)
    if unreleased:
        if re.search(r'^- ', unreleased[1], re.MULTILINE):
            raise ValueError('CHANGELOG.md still has entries under Unreleased. '
                             'Move them to a file in changelog.d first.')
        changelog = changelog[:unreleased.start()] + changelog[unreleased.end():]
    notes = f'## {version} - {day}\n\n'
    for section in SECTIONS:
        entries = [entry for fragment in fragments for entry in fragment.get(section, ())]
        if entries:
            notes += f'### {section}\n\n' + '\n'.join(entries) + '\n\n'
    newest = HEADING.search(changelog)
    at = newest.start() if newest else len(changelog)
    return (changelog[:at] + notes + changelog[at:]).rstrip('\n') + '\n'


def main(argv, root=ROOT):
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest='command', required=True)
    check = commands.add_parser('check')
    check.add_argument('base', nargs='?', help='commit to compare CHANGELOG.md with')
    prepare = commands.add_parser('release')
    prepare.add_argument('version')
    prepare.add_argument('--hold', action='append', default=[], metavar='NAME',
                         help='file in changelog.d to leave for a later release')
    args = parser.parse_args(argv)

    path = root / 'CHANGELOG.md'
    fragments = read(root)
    changelog = path.read_text(encoding='utf-8')
    if args.command == 'check':
        if args.base:
            before = subprocess.run(['git', 'show', f'{args.base}:CHANGELOG.md'], cwd=root,
                                    check=True, capture_output=True, encoding='utf-8').stdout
            problem = edit_problem(before, changelog)
            if problem:
                raise ValueError(problem)
        return
    held = {name.removesuffix('.md') for name in args.hold}
    unknown = held - {p.stem for p in fragments}
    if unknown:
        raise ValueError(f'Not in changelog.d: {", ".join(sorted(unknown))}')
    released = {p: entries for p, entries in fragments.items() if p.stem not in held}
    path.write_text(release(changelog, list(released.values()), args.version,
                            date.today().isoformat()), encoding='utf-8')
    for fragment in released:
        fragment.unlink()


if __name__ == '__main__':
    try:
        main(sys.argv[1:])
    except ValueError as error:
        raise SystemExit(str(error)) from error

"""Build the experimental native renderer without modifying the production lockfile.

Requires the gpui-fast-migration checkout of zkit at vendor/zkit.
Run python3 scripts/gpui-fast.py build (or check). Output: target/gpui-fast/ci/.
"""

import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
KIT = ROOT / 'vendor/zkit/crates'


def prepare(workspace):
    # Include local edits, but not ignored builds or developer configuration.
    files = subprocess.check_output(
        ['git', 'ls-files', '-z', '--cached', '--others', '--exclude-standard',
         '--', 'apps', 'crates', '.cargo', 'packages', 'scripts', 'dist',
         'Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml', 'README.md', 'LICENSE'],
        cwd=ROOT,
    )
    for name in files.decode().split('\0'):
        if name and (ROOT / name).is_file():
            dest = workspace / name
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / name, dest)

    manifest = workspace / 'Cargo.toml'
    text = manifest.read_text()
    replacements = {
        'gpui': 'package = "gpui-fast", version = "=0.1.16"',
        'gpui_platform': 'package = "gpui-fast-platform", version = "=0.1.16"',
    }
    for name, directory in [('gpui-base', 'component-base'), ('gpui_tokio', 'gpui_tokio'),
                            ('zkit-dither', 'dither')]:
        replacements[name] = 'path = ' + json.dumps(str(KIT / directory), ensure_ascii=False)
        if name != 'zkit-dither':
            replacements[name] += ', default-features = false, features = ["gpui-fast"]'
    for name, fields in replacements.items():
        pin = r'git = "https://github.com/opcodehq/zkit", rev = "[0-9a-f]+"'
        prefix = name + ' = { '
        text, count = re.subn('^' + re.escape(prefix) + pin, lambda _: prefix + fields,
                              text, flags=re.MULTILINE)
        if count != 1:
            raise SystemExit(f'Unexpected dependency declaration: {name}')
    manifest.write_text(text)
    ui = workspace / 'crates/ui/Cargo.toml'
    ui.write_text(ui.read_text().replace('[features]', '[features]\n'
                  'gpui-fast = ["zuse-viewport/gpui-fast"]\ndefault = ["gpui-fast"]', 1))
    with (workspace / 'crates/viewport/Cargo.toml').open('a') as viewport:
        viewport.write('\n[features]\ngpui-fast = []\n')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('command', choices=['check', 'build'])
    args = parser.parse_args()
    if not (KIT / 'component-base/Cargo.toml').is_file():
        parser.error('Place the gpui-fast-migration checkout at vendor/zkit first.')
    with tempfile.TemporaryDirectory(prefix='zuse-fast-') as folder:
        prepare(Path(folder))
        return subprocess.call(['cargo', args.command, '--profile', 'ci', '-p', 'zuse',
                                '--target-dir', ROOT / 'target/gpui-fast'], cwd=folder)


if __name__ == '__main__':
    raise SystemExit(main())

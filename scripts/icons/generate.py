#!/usr/bin/env python3
"""Writes the Zuse icon set from glyphs.py.

Shared control icons (crates/icons/mapping.tsv) go to
crates/icons/assets/zuse, which desktop and web prefer over the mapped
fallback set. Desktop-only glyphs replace their files in
crates/ui/assets/icons. Needs shapely: `pip install shapely`.

    python3 scripts/icons/generate.py            # write every icon
    python3 scripts/icons/generate.py --sheet out.png   # also a contact sheet (needs resvg-py, pillow)
"""
import argparse
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))

import kit  # noqa: E402
from glyphs import G  # noqa: E402

# Desktop-only glyphs, served from crates/ui/assets/icons.
DESKTOP = [
    'flag', 'qr', 'agent', 'alert-circle', 'bookmark', 'check-circle', 'dashboard-speed', 'help-circle', 'coffee', 'contact-x',
    'device-camera', 'device-home', 'device-recents', 'diff-collapse-all',
    'diff-copy', 'diff-expand-all', 'diff-plus-minus', 'diff-split',
    'diff-stacked', 'diff-turn', 'diff-wrap', 'folder-add', 'fork-split',
    'git-lane-branch', 'git-lane-merge', 'git-lane-pr', 'git-lane-pr-closed',
    'git-lane-pr-draft', 'git-state-branch', 'git-state-closed',
    'git-state-draft', 'git-state-merged', 'git-state-open', 'git-state-review',
    'history', 'model-favorite-filled', 'panel-bottom', 'pause', 'restore', 'skill',
    'status-failed', 'status-permission', 'status-plan', 'status-question',
    'status-queued', 'tool-agent', 'tool-edit', 'tool-generic', 'tool-thinking',
    'tool-todo', 'tool-web', 'tool-intern', 'upload', 'contact-discord',
]


# Brand marks are not redrawn: these reuse an existing solid mark.
COPIES = {'pr-github': 'crates/ui/assets/icons/site-github.svg'}


# Brand marks that fill their whole box, framed to the set's 19 units.
FRAMED = {'contact-discord': 'discord-mark'}


def render(name):
    if name in FRAMED:
        mark = (ROOT / 'crates/ui/assets/icons' / f'{FRAMED[name]}.svg').read_text()
        edge = 24 * 24 / 19
        frame = f'viewBox="{(24 - edge) / 2:.2f} {(24 - edge) / 2:.2f} {edge:.2f} {edge:.2f}"'
        return re.sub('fill="#[0-9A-Fa-f]+"', 'fill="currentColor"', mark.replace('viewBox="0 0 24 24"', frame))
    if name in COPIES:
        return (ROOT / COPIES[name]).read_text()
    drawn = G[name]()
    solid, secondary = drawn if isinstance(drawn, tuple) else (drawn, None)
    return kit.svg(solid, secondary) + '\n'


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--only', nargs='+', help='write only these icons')
    parser.add_argument('--sheet', help='write a contact sheet PNG of every glyph')
    args = parser.parse_args()
    shared = [row.split('\t')[0] for row in (ROOT / 'crates/icons/mapping.tsv').read_text().splitlines() if row]
    missing = [name for name in shared + DESKTOP if name not in G and name not in COPIES and name not in FRAMED]
    if missing:
        sys.exit(f'No glyph drawn for: {", ".join(missing)}')
    out = ROOT / 'crates/icons/assets/zuse'
    out.mkdir(exist_ok=True)
    only = set(args.only or shared + DESKTOP)
    for name in filter(only.__contains__, shared):
        (out / f'{name}.svg').write_text(render(name))
    for name in filter(only.__contains__, DESKTOP):
        (ROOT / 'crates/ui/assets/icons' / f'{name}.svg').write_text(render(name))
    print(f'Wrote {len(only.intersection(shared + DESKTOP))} icons')
    if args.sheet:
        sheet(sorted(set(shared + DESKTOP)), args.sheet)


def sheet(names, path):
    import io
    import resvg_py
    from PIL import Image, ImageDraw
    cell, cols = 64, 12
    image = Image.new('RGBA', (cell * cols, cell * ((len(names) + cols - 1) // cols)), (22, 22, 22, 255))
    draw = ImageDraw.Draw(image)
    for ix, name in enumerate(names):
        x, y = ix % cols * cell, ix // cols * cell
        png = resvg_py.svg_to_bytes(svg_string=render(name).replace('currentColor', '#dfdfdf'), width=28, height=28)
        image.alpha_composite(Image.open(io.BytesIO(bytes(png))).convert('RGBA'), (x + 18, y + 8))
        draw.text((x + 2, y + 44), name[:12], fill=(139, 139, 139, 255))
    image.save(path)


if __name__ == '__main__':
    main()

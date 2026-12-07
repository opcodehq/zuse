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
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))

import kit  # noqa: E402
from glyphs import G  # noqa: E402

# Desktop-only glyphs, served from crates/ui/assets/icons.
DESKTOP = [
    'agent', 'alert-circle', 'bookmark', 'check-circle', 'dashboard-speed',
    'device-camera', 'device-home', 'device-recents', 'diff-collapse-all',
    'diff-copy', 'diff-expand-all', 'diff-plus-minus', 'diff-split',
    'diff-stacked', 'diff-turn', 'diff-wrap', 'folder-add', 'fork-split',
    'git-lane-branch', 'git-lane-merge', 'git-lane-pr', 'git-lane-pr-closed',
    'git-lane-pr-draft', 'git-state-branch', 'git-state-closed',
    'git-state-draft', 'git-state-merged', 'git-state-open', 'git-state-review',
    'history', 'model-favorite-filled', 'panel-bottom', 'restore', 'skill',
    'status-failed', 'status-permission', 'status-plan', 'status-question',
    'status-queued', 'tool-agent', 'tool-edit', 'tool-generic', 'tool-thinking',
    'tool-todo', 'tool-web', 'tool-zapper', 'upload',
]


# Not redrawn: the GitHub mark, and the custom dither icons that already
# stand for these (the cloud of a cloud thread, the plugins plug, the
# settings gear), so each reads the same everywhere.
COPIES = {
    'pr-github': 'crates/ui/assets/icons/site-github.svg',
    'cloud': 'crates/ui/assets/icons/cloud-dither.svg',
    'settings': 'crates/ui/assets/icons/dither-gear.svg',
    'settings-general': 'crates/ui/assets/icons/dither-gear.svg',
    'settings-plugins': 'crates/ui/assets/icons/dither-plug.svg',
}


def render(name):
    if name in COPIES:
        return (ROOT / COPIES[name]).read_text()
    drawn = G[name]()
    solid, dithered = drawn if isinstance(drawn, tuple) else (drawn, None)
    return kit.svg(solid, textured=dithered) + '\n'


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--sheet', help='write a contact sheet PNG of every glyph')
    args = parser.parse_args()
    shared = [row.split('\t')[0] for row in (ROOT / 'crates/icons/mapping.tsv').read_text().splitlines() if row]
    missing = [name for name in shared + DESKTOP if name not in G and name not in COPIES]
    if missing:
        sys.exit(f'No glyph drawn for: {", ".join(missing)}')
    out = ROOT / 'crates/icons/assets/zuse'
    out.mkdir(exist_ok=True)
    for name in shared:
        (out / f'{name}.svg').write_text(render(name))
    for name in DESKTOP:
        (ROOT / 'crates/ui/assets/icons' / f'{name}.svg').write_text(render(name))
    print(f'Wrote {len(shared)} shared and {len(DESKTOP)} desktop icons')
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

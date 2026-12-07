"""Geometry primitives for the Zuse icon set: shapes on a 24-unit grid,
combined with boolean operations and written out as single-path SVGs."""
import math
from shapely.geometry import Polygon, Point, LineString, MultiPolygon, GeometryCollection
from shapely.ops import unary_union
from shapely import affinity

# Corner treatment for every rounded shape: 'squircle' (continuous
# superellipse corners) or 'stepped' (two-step pixel corners).
STYLE = {'corner': 'squircle'}
QS = 12

def _squircle_corner(cx, cy, r, quadrant, n=4.0, steps=10):
    # quadrant: angle range start in degrees
    pts = []
    a0 = math.radians(quadrant)
    for i in range(steps + 1):
        t = a0 + (math.pi / 2) * i / steps
        c, s = math.cos(t), math.sin(t)
        x = cx + r * math.copysign(abs(c) ** (2 / n), c)
        y = cy + r * math.copysign(abs(s) ** (2 / n), s)
        pts.append((x, y))
    return pts

def rr(x, y, w, h, r=0, corners=(1, 1, 1, 1)):
    """Rounded rect; corners = (tl, tr, br, bl) flags."""
    r = min(r, w / 2, h / 2)
    if r <= 0:
        return Polygon([(x, y), (x + w, y), (x + w, y + h), (x, y + h)])
    pts = []
    for quad, on, px, py in ((180, corners[0], x, y), (270, corners[1], x + w, y),
                             (0, corners[2], x + w, y + h), (90, corners[3], x, y + h)):
        if not on:
            pts.append((px, py))
        elif STYLE['corner'] == 'stepped':
            pts.extend(_step_corner(px, py, quad, r))
        else:
            pts.extend(_sq(px, py, quad, min(r * 1.28, w / 2, h / 2)))
    # Corners that meet at a pill's middle repeat points; buffer(0) heals it.
    return Polygon(pts).buffer(0)

def _sq(px, py, quad, rs):
    # center of the corner's superellipse
    dx = rs if quad in (180, 90) else -rs
    dy = rs if quad in (180, 270) else -rs
    cx, cy = px + dx, py + dy
    return _squircle_corner(cx, cy, rs, quad)

def _step_corner(px, py, quad, r):
    # two-step pixel corner (like a 2px-rounded pixel rect)
    a = r * 0.45
    b = r
    sx = 1 if quad in (180, 90) else -1
    sy = 1 if quad in (180, 270) else -1
    if quad == 180:   # TL: from left edge going up to top edge
        seq = [(0, b), (a * 0 + 0, b), (0, b), (a, b), (a, a), (b, a), (b, 0)]
        seq = [(0, b), (a, b), (a, a), (b, a), (b, 0)]
    elif quad == 270: # TR
        seq = [(b, 0), (b, a), (a, a), (a, b), (0, b)]
    elif quad == 0:   # BR
        seq = [(0, b), (a, b), (a, a), (b, a), (b, 0)]
    else:             # BL
        seq = [(b, 0), (b, a), (a, a), (a, b), (0, b)]
    return [(px + sx * u, py + sy * v) for u, v in seq]

def circle(cx, cy, r):
    return Point(cx, cy).buffer(r, quad_segs=QS * 2)

def ring(cx, cy, r, w):
    return circle(cx, cy, r + w / 2).difference(circle(cx, cy, r - w / 2))

def ellipse(cx, cy, rx, ry):
    return affinity.translate(affinity.scale(circle(0, 0, 1), rx, ry, origin=(0, 0)), cx, cy)

def line(pts, w=2.0, cap='round', join='round'):
    caps = {'round': 'round', 'square': 'square', 'flat': 'flat'}
    joins = {'round': 'round', 'mitre': 'mitre', 'bevel': 'bevel'}
    return LineString(pts).buffer(w / 2, cap_style=caps[cap], join_style=joins[join], quad_segs=QS, mitre_limit=4)

def bezier(p0, p1, p2, p3, n=24):
    out = []
    for i in range(n + 1):
        t = i / n
        mt = 1 - t
        x = mt**3*p0[0] + 3*mt*mt*t*p1[0] + 3*mt*t*t*p2[0] + t**3*p3[0]
        y = mt**3*p0[1] + 3*mt*mt*t*p1[1] + 3*mt*t*t*p2[1] + t**3*p3[1]
        out.append((x, y))
    return out

def arc_pts(cx, cy, r, a0, a1, n=32):
    return [(cx + r * math.cos(math.radians(a0 + (a1 - a0) * i / n)), cy + r * math.sin(math.radians(a0 + (a1 - a0) * i / n))) for i in range(n + 1)]

def arc(cx, cy, r, a0, a1, w=2.0, cap='round'):
    return line(arc_pts(cx, cy, r, a0, a1), w, cap)

def poly(pts, r=0.0):
    p = Polygon(pts)
    if r > 0:
        if STYLE['corner'] == 'stepped':
            return p
        p = p.buffer(-r, join_style='round', quad_segs=QS).buffer(r, join_style='round', quad_segs=QS)
    return p

def soften(g, r=0.6):
    """Round concave joins where shapes meet."""
    if STYLE['corner'] == 'stepped':
        return g
    return g.buffer(r, join_style='round', quad_segs=QS).buffer(-r, join_style='round', quad_segs=QS)

def U(*gs):
    return unary_union([g for g in gs if g is not None])

def cut(base, *holes, gap=0.0):
    h = U(*holes)
    if gap:
        h = h.buffer(gap, quad_segs=QS)
    return base.difference(h)

def rot(g, deg, origin=(12, 12)):
    return affinity.rotate(g, deg, origin=origin)

def move(g, dx, dy):
    return affinity.translate(g, dx, dy)

def scale_about(g, f, origin=(12, 12)):
    return affinity.scale(g, f, f, origin=origin)

def flipx(g):
    return affinity.scale(g, -1, 1, origin=(12, 12))

def flipy(g):
    return affinity.scale(g, 1, -1, origin=(12, 12))

def _rings(geom):
    if geom.is_empty:
        return []
    if isinstance(geom, Polygon):
        geoms = [geom]
    elif isinstance(geom, (MultiPolygon, GeometryCollection)):
        geoms = [g for g in geom.geoms if isinstance(g, Polygon)]
    else:
        return []
    out = []
    for g in geoms:
        out.append(g.exterior.coords)
        out.extend(i.coords for i in g.interiors)
    return out

def fmt(v):
    s = f"{v:.2f}".rstrip('0').rstrip('.')
    return '0' if s in ('-0', '') else s

def path_d(geom):
    geom = geom.simplify(0.04, preserve_topology=True)
    parts = []
    for coords in _rings(geom):
        coords = list(coords)[:-1]
        if len(coords) < 3:
            continue
        seg = 'M' + fmt(coords[0][0]) + ' ' + fmt(coords[0][1])
        for x, y in coords[1:]:
            seg += 'L' + fmt(x) + ' ' + fmt(y)
        parts.append(seg + 'Z')
    return ''.join(parts)

# The retro texture, as in the dither icons: a light-to-dark gradient
# ordered-dithered on their 16-cell grid (dense near the top, thinning
# toward the bottom) with a little per-cell jitter, so it reads as shading
# rather than a regular checkerboard. Unlit cells keep a faint base.
CELL = 24 / 16
DITHER_BASE = 0.22
DITHER_TOP = 0.86
DITHER_BOTTOM = 0.4
JITTER = 0.14
BAYER = ((0, 8, 2, 10), (12, 4, 14, 6), (3, 11, 1, 9), (15, 7, 13, 5))

def _jitter(c, r):
    h = (c * 374761393 + r * 668265263) & 0xFFFFFFFF
    h = ((h ^ (h >> 13)) * 1274126177) & 0xFFFFFFFF
    return ((h & 0xFFFF) / 0xFFFF - 0.5) * JITTER

def dither_cells(region):
    """The lit cells of `region`'s dithered gradient."""
    _, top, _, bottom = region.bounds
    span = max(bottom - top, CELL)
    cells = []
    for r in range(16):
        y = (r + 0.5) * CELL
        t = min(max((y - top) / span, 0.0), 1.0)
        level = DITHER_TOP + (DITHER_BOTTOM - DITHER_TOP) * t
        for c in range(16):
            if level + _jitter(c, r) > (BAYER[r % 4][c % 4] + 0.5) / 16:
                cells.append(rr(c * CELL, r * CELL, CELL, CELL))
    return region.intersection(U(*cells))

def svg(primary, secondary=None, secondary_opacity=0.4, textured=None):
    """Layers back to front: a faded surface, a dithered surface, the solid glyph."""
    layers = []
    if secondary is not None and not secondary.is_empty:
        layers.append(f'<path fill="currentColor" fill-rule="evenodd" fill-opacity="{secondary_opacity}" d="{path_d(secondary)}"/>')
    if textured is not None and not textured.is_empty:
        cells = dither_cells(textured)
        layers.append(f'<path fill="currentColor" fill-rule="evenodd" fill-opacity="{DITHER_BASE}" d="{path_d(textured.difference(cells))}"/>')
        layers.append(f'<path fill="currentColor" fill-rule="evenodd" d="{path_d(cells)}"/>')
    if primary is not None and not primary.is_empty:
        layers.append(f'<path fill="currentColor" fill-rule="evenodd" d="{path_d(primary)}"/>')
    return f'<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">{"".join(layers)}</svg>'

"""Zuse icons: every control glyph, drawn on a 24-unit grid.

Rules: forms sit inside 2.5..21.5 with room to breathe; detail is carved
out of them (K wide); inner marks stay small; open glyphs (arrows, check,
plus) use an S stroke. A glyph returns its solid shape, or a pair of
(front, back) shapes separated by negative space. Small dots and git nodes are
rounded squares.
"""
import math
from kit import *

G = {}
def icon(*names):
    def deco(fn):
        for n in names:
            G[n] = fn
        return fn
    return deco

K = 1.5    # carved detail
S = 2.0    # open-glyph stroke
W = 1.8    # connector stroke (git lines, cables)
M = 1.7    # marks inside discs and plates

def dot(cx, cy, s=2.0):
    return rr(cx - s / 2, cy - s / 2, s, s, s * .3)

def node(cx, cy, s=4.4):
    return rr(cx - s / 2, cy - s / 2, s, s, 1.4)

def disk_with(*marks):
    return cut(circle(12, 12, 9.5), *marks)

def chevron(points, w=S):
    return line(points, w, 'round', 'round')

def arrow_head(tip, direction, size=4.2, w=S):
    dx, dy = direction
    n = math.hypot(dx, dy); dx, dy = dx / n, dy / n
    px, py = -dy, dx
    a = (tip[0] - dx * size + px * size, tip[1] - dy * size + py * size)
    b = (tip[0] - dx * size - px * size, tip[1] - dy * size - py * size)
    return chevron([a, tip, b], w)

def arrow(start, end, size=5.0, w=S):
    return U(line([start, end], w), arrow_head(end, (end[0] - start[0], end[1] - start[1]), size, w))

def arc_arrow(cx, cy, r, a0, a1, w=S, size=3.2):
    pts = arc_pts(cx, cy, r, a0, a1, 48)
    d = (pts[-1][0] - pts[-3][0], pts[-1][1] - pts[-3][1])
    return U(line(pts, w), arrow_head(pts[-1], d, size, w))

def sparkle(cx, cy, r, waist=.3):
    pts = []
    for i in range(8):
        a = math.radians(-90 + 45 * i)
        rad = r if i % 2 == 0 else r * waist
        pts.append((cx + rad * math.cos(a), cy + rad * math.sin(a)))
    return soften(poly(pts), .35).buffer(.2, quad_segs=8)

def star(cx=12, cy=12.5, r=9.4, inner=.47):
    pts = []
    for i in range(10):
        a = math.radians(-90 + 36 * i)
        rad = r if i % 2 == 0 else r * inner
        pts.append((cx + rad * math.cos(a), cy + rad * math.sin(a)))
    return poly(pts, 1.0)

def check_mark(scale=1.0, cx=12, cy=12, w=S):
    pts = [(4.5, 12.5), (9.5, 17.5), (19.5, 6.5)]
    return line([(cx + (x - 12) * scale, cy + (y - 12) * scale) for x, y in pts], w, 'round', 'round')

def plus_mark(cx=12, cy=12, r=7, w=S):
    return U(line([(cx, cy - r), (cx, cy + r)], w), line([(cx - r, cy), (cx + r, cy)], w))

def x_mark(cx=12, cy=12, r=5.5, w=S):
    return U(line([(cx - r, cy - r), (cx + r, cy + r)], w), line([(cx + r, cy - r), (cx - r, cy + r)], w))

def over(solid, back, gap=1.2):
    """`solid` in front of a solid `back`, split by a gap."""
    return solid, cut(back, solid, gap=gap)

def shield():
    return poly([(12, 2.5), (20, 5.3)] + bezier((20, 11), (20, 16), (16.3, 19.4), (12, 21.5), 16)
                + bezier((12, 21.5), (7.7, 19.4), (4, 16), (4, 11), 16)[1:] + [(4, 5.3)], 1.5)

def page():
    sheet = cut(rr(4.5, 2.5, 15, 19, 3), poly([(14.5, 1.5), (20.5, 1.5), (20.5, 7.5)]))
    crease = line([(13.6, 1.5), (13.6, 8.4), (20.5, 8.4)], 1.3, 'flat', 'mitre')
    return cut(sheet.buffer(-.5).buffer(.5, quad_segs=QS), crease)

def page_with(*marks):
    return cut(page(), *marks)

def folder_parts():
    back = U(rr(2.5, 4, 8, 6, 2.2), rr(2.5, 5.5, 19, 7, 3))
    front = rr(2.5, 9, 19, 11, 3.2)
    return front, back

def bubble(r=5):
    return soften(U(rr(3, 4, 18, 13.5, r), poly([(6, 14), (6, 20.5), (11.5, 16.5)], .7)), .5)

def clipboard():
    board = rr(4, 4, 16, 17.5, 3.2)
    clip = rr(8.5, 2.2, 7, 4, 1.4)
    return U(cut(board, clip, gap=1.1), clip)

def lock_shape(open_=False):
    body = cut(rr(4.5, 10.5, 15, 11, 3.2), circle(12, 15.4, 1.5), line([(12, 15.6), (12, 18)], 1.4))
    end = arc_pts(12, 7.6, 4, 0, -180, 24)
    legs = [(16, 11), (16, 7.6)] + end + ([] if open_ else [(8, 11)])
    if open_:
        legs = [(16, 11), (16, 6.6)] + arc_pts(12, 6.6, 4, 0, -180, 24)
    return U(body, line(legs, 2.0, 'flat'))

def eye_lens():
    return circle(12, 22, 14).intersection(circle(12, 2, 14))

def eye_shape():
    return U(cut(eye_lens(), circle(12, 12, 4.2)), circle(12, 12, 2.4))

def slashed(drawn, a=(4.5, 4), b=(19.5, 19)):
    solid, back = drawn if isinstance(drawn, tuple) else (drawn, None)
    bar = line([a, b], 2.0)
    solid = U(cut(solid, bar, gap=1.1), bar)
    return (solid, cut(back, bar, gap=1.1)) if back is not None else solid

def gear(teeth=8, body_r=6.6, hole=4.2, tooth_w=3.2):
    t = U(*[rot(rr(12 - tooth_w / 2, 2.4, tooth_w, 5, 1.1), a) for a in range(0, 360, 360 // teeth)])
    return cut(soften(U(circle(12, 12, body_r), t), .7), circle(12, 12, hole))

def clock_face(cx=12, cy=12, r=9.5, w=M):
    return cut(circle(cx, cy, r), line([(cx, cy - r * .48), (cx, cy), (cx + r * .34, cy + r * .22)], w, 'round', 'round'))

def git_pr_base():
    return U(node(6, 5), node(6, 19), line([(6, 7), (6, 17)], W, 'flat'))

# ---- containers -----------------------------------------------------------
@icon('folder', 'project-default')
def _(): return over(*folder_parts())

@icon('folder-open')
def _():
    back = U(rr(2.5, 4, 8, 6, 2.2), rr(2.5, 5.5, 17, 10, 3))
    front = poly([(5.6, 10.2), (22, 10.2), (19.4, 20), (2.5, 20), (2.5, 14)], 1.4)
    return over(front, back)

@icon('folder-add')
def _():
    front, back = folder_parts()
    return over(cut(front, plus_mark(12, 14.5, 2.6, K)), back)

@icon('folder-tree')
def _():
    front = U(rr(2.5, 6.5, 8, 5, 2.2), rr(2.5, 9, 19, 11.5, 3.2))
    return over(front, rr(6, 3, 15.5, 8, 2.6))

@icon('folder-with-files')
def _():
    front = U(rr(2.5, 7, 7.5, 5, 2.2), rr(2.5, 10, 19, 10.5, 3.2))
    return over(front, rr(6, 2.5, 12, 10, 2.2))

@icon('archive-minimalistic', 'project-archive')
def _():
    return rr(2.5, 3.5, 19, 5, 2), cut(rr(4, 10, 16, 10.5, 2.6), line([(10, 13.3), (14, 13.3)], K))

@icon('archive-up-minimalistic', 'project-unarchive')
def _():
    up = U(line([(12, 18), (12, 13)], M), chevron([(9.8, 15.2), (12, 13), (14.2, 15.2)], M))
    return U(rr(2.5, 3.5, 19, 5, 2), up), cut(rr(4, 10, 16, 10.5, 2.6), up, gap=1.0)

# ---- devices --------------------------------------------------------------
@icon('remote-server')
def _():
    def unit(y):
        return cut(rr(3, y, 18, 7.5, 2.8), dot(6.6, y + 3.75, 1.7), line([(10, y + 3.75), (17.4, y + 3.75)], K))
    return unit(3.5), unit(13)

def stand():
    return soften(U(rr(10.75, 16, 2.5, 3, 0), rr(7.5, 18.6, 9, 2, 1)), .4)

@icon('monitor')
def _(): return stand(), rr(2.5, 3.5, 19, 13, 3)

@icon('summary-background')
def _():
    screen = cut(rr(2.5, 3.5, 19, 13, 3), chevron([(7, 7.8), (9.4, 10), (7, 12.2)], K), line([(11.4, 12.2), (15, 12.2)], K))
    return U(screen, stand())

@icon('laptop')
def _():
    return cut(rr(1.5, 16.5, 21, 3.5, 1.5), rr(9.5, 16.5, 5, 1.2, .5, (0, 0, 1, 1))), rr(4.5, 4, 15, 11, 2.6)

@icon('smartphone', 'settings-remote')
def _(): return cut(rr(6, 2.5, 12, 19, 3.4), line([(10.6, 18.4), (13.4, 18.4)], K))

@icon('hard-drive')
def _():
    top = rr(2.5, 5, 19, 6.2, 3, (1, 1, 0, 0))
    bottom = cut(rr(2.5, 12.6, 19, 6.4, 3, (0, 0, 1, 1)), dot(17, 15.8, 1.7), dot(13.8, 15.8, 1.7))
    return bottom, top

@icon('keyboard')
def _():
    keys = [dot(x, y, 1.6) for y in (9.4, 12.4) for x in (6, 9.3, 12.6, 15.9, 19.2) if x < 19]
    keys += [dot(18.6, 9.4, 1.6), dot(18.6, 12.4, 1.6)]
    return cut(rr(2, 5.5, 20, 13, 3.2), *keys, line([(8.5, 15.6), (15.5, 15.6)], K))

@icon('cloud-cpu')
def _():
    pins = [line([(x, 3), (x, 5.2)], 1.6) for x in (9.5, 14.5)] + [line([(x, 18.8), (x, 21)], 1.6) for x in (9.5, 14.5)]
    pins += [line([(3, y), (5.2, y)], 1.6) for y in (9.5, 14.5)] + [line([(18.8, y), (21, y)], 1.6) for y in (9.5, 14.5)]
    core = rr(9.3, 9.3, 5.4, 5.4, 1.4)
    return U(core, *pins), cut(rr(5.5, 5.5, 13, 13, 3), core, gap=1.1)

@icon('cloud-memory')
def _():
    stick = cut(rr(2, 6, 20, 10.5, 2.4), *[rr(x, 9, 3.2, 4.4, .9) for x in (5, 10.4, 15.8)], rr(11, 15, 2, 1.5, .4, (1, 1, 0, 0)))
    return U(stick, *[line([(x, 18.6), (x, 20.4)], 1.6) for x in (5.5, 9, 15, 18.5)])

@icon('device-camera', 'browser-camera')
def _():
    body = cut(soften(U(rr(2.5, 7, 19, 13.5, 3.4), rr(8, 4.2, 8, 4.6, 1.8)), .5), circle(12, 13.8, 4.6))
    return body, circle(12, 13.8, 3.2)

@icon('device-home', 'home')
def _():
    house = poly([(12, 2.8), (21, 9.8), (21, 20.5), (3, 20.5), (3, 9.8)], 1.8)
    door = rr(10, 14.2, 4, 6.3, 1.2, (1, 1, 0, 0))
    return door, cut(house, rr(9, 13.2, 6, 9, 1.6))

@icon('device-recents', 'automation-templates')
def _():
    return U(rr(3, 3, 8, 10, 2.4), rr(13, 11, 8, 10, 2.4)), U(rr(13, 3, 8, 6, 2.4), rr(3, 15, 8, 6, 2.4))

# ---- agents ---------------------------------------------------------------
@icon('agent')
def _():
    head = cut(rr(4, 8, 16, 12, 3.8), rr(8.4, 12.2, 2.2, 3, .6), rr(13.4, 12.2, 2.2, 3, .6))
    return U(line([(12, 8), (12, 5.4)], 1.8, 'flat'), rr(10.6, 2.6, 2.8, 2.8, .9)), head

@icon('bot')
def _():
    head = cut(rr(4, 7, 16, 13, 4.4), circle(9.2, 12.8, 1.5), circle(14.8, 12.8, 1.5), line([(10.2, 16.4), (13.8, 16.4)], 1.4))
    ears = U(rr(2, 11, 1.8, 4.4, .9), rr(20.2, 11, 1.8, 4.4, .9))
    return U(head, ears, line([(12, 7), (12, 4.6)], 1.8, 'flat'), circle(12, 3.8, 1.6))

@icon('tool-agent')
def _():
    shoulders = soften(circle(12, 22.5, 8.4).intersection(rr(0, 14, 24, 7.5, 0)).union(rr(3.6, 18, 16.8, 3.5, 1.7)), .6)
    return circle(12, 8, 4.2), shoulders

@icon('summary-agents')
def _():
    links = U(line([(5.5, 5.5), (12, 12)], 1.5), line([(18.5, 5.5), (12, 12)], 1.5), line([(12, 12), (12, 19.5)], 1.5))
    core = rr(9, 9, 6, 6, 1.8)
    return U(cut(U(node(5, 5, 3.6), node(19, 5, 3.6), node(12, 20, 3.6), links), core, gap=1.0), core)

@icon('brain', 'tool-thinking')
def _():
    blob = soften(U(circle(8.8, 7.6, 4.2), circle(15.2, 7.6, 4.2), circle(6.8, 12.8, 4.1), circle(17.2, 12.8, 4.1),
                    circle(9.2, 16.8, 3.9), circle(14.8, 16.8, 3.9)), 1.0)
    left = blob.intersection(rr(0, 0, 11.25, 24, 0))
    right = blob.intersection(rr(12.75, 0, 12, 24, 0))
    return cut(left, line([(6.6, 11.2), (9, 12.6)], 1.3)), right

@icon('skill')
def _():
    top = poly([(12, 2.5), (21, 7.2), (12, 11.9), (3, 7.2)], 1.1)
    mid = poly([(3, 11.6), (5.3, 10.4), (12, 13.9), (18.7, 10.4), (21, 11.6), (12, 16.3)], .7)
    return top, U(mid, move(mid, 0, 4.4))

@icon('tool-intern', 'fast-tier', 'fast-tier-bold')
def _(): return poly([(13.6, 2.5), (4.6, 13.4), (11.1, 13.4), (9.9, 21.5), (19.4, 10.4), (12.9, 10.4)], 1.1)

@icon('magic-stick-3')
def _():
    return U(line([(4.5, 19.5), (13.6, 10.4)], 2.4), sparkle(17.6, 6.4, 4), sparkle(8, 5.4, 2), sparkle(18.8, 15.4, 1.9))

@icon('automation-suggest')
def _(): return U(sparkle(10.2, 13.4, 7.8, .28), sparkle(18.4, 5.6, 3.3, .3))

# ---- chat -----------------------------------------------------------------
def bubble_lines():
    return U(line([(8.5, 9.4), (15.5, 9.4)], K), line([(8.5, 12.6), (12.5, 12.6)], K))

@icon('chat-round-line')
def _(): return cut(bubble(), bubble_lines())

@icon('pr-comments', 'git-state-review')
def _():
    b = soften(U(rr(3, 4, 18, 13.5, 3.2), poly([(7.5, 15), (7.5, 20.5), (12.5, 16.5)], .6)), .5)
    return cut(b, bubble_lines())

@icon('pr-add-to-chat')
def _(): return cut(bubble(), plus_mark(12, 10.7, 2.8, K))

@icon('chat-import')
def _(): return cut(bubble(), line([(12, 7.4), (12, 13.4)], K), chevron([(9.6, 11.2), (12, 13.6), (14.4, 11.2)], K))

@icon('automation-describe')
def _(): return cut(bubble(), sparkle(12, 10.7, 3.8))

# ---- open glyphs ----------------------------------------------------------
@icon('plus')
def _(): return plus_mark()

@icon('close', 'queue-close')
def _(): return x_mark()

@icon('check', 'queue-check')
def _(): return check_mark(.9)

@icon('task-stopped', 'window-minimize')
def _(): return line([(5.5, 12), (18.5, 12)], S)

@icon('alt-arrow-down')
def _(): return chevron([(7, 9.5), (12, 14.5), (17, 9.5)])
@icon('alt-arrow-up', 'queue-send')
def _(): return chevron([(7, 14.5), (12, 9.5), (17, 14.5)])
@icon('alt-arrow-left')
def _(): return chevron([(14.5, 7), (9.5, 12), (14.5, 17)])
@icon('alt-arrow-right')
def _(): return chevron([(9.5, 7), (14.5, 12), (9.5, 17)])

@icon('arrow-up')
def _(): return arrow((12, 19.5), (12, 5), 5.5)
@icon('arrow-down')
def _(): return arrow((12, 4.5), (12, 19), 5.5)
@icon('arrow-left')
def _(): return arrow((19.5, 12), (5, 12), 5.5)
@icon('arrow-right')
def _(): return arrow((4.5, 12), (19, 12), 5.5)
@icon('arrow-up-right')
def _(): return arrow((6, 18), (17.5, 6.5), 7.5)

@icon('return')
def _():
    return U(line([(18.5, 5), (18.5, 9.5)] + arc_pts(14.5, 9.5, 4, 0, 90, 12) + [(6, 13.5)], S), arrow_head((5.5, 13.5), (-1, 0), 3.8))

@icon('collapse-arrows')
def _():
    a = U(line([(19.5, 4.5), (14.5, 9.5)], S), chevron([(14, 5.5), (14, 10), (18.5, 10)]))
    return U(a, rot(a, 180))

@icon('expand-arrows')
def _():
    a = U(line([(14.5, 9.5), (19, 5)], S), chevron([(14.5, 4.5), (19.5, 4.5), (19.5, 9.5)]))
    return U(a, rot(a, 180))

@icon('fold-vertical', 'diff-collapse-all')
def _(): return U(chevron([(8, 4), (12, 8), (16, 4)]), chevron([(8, 20), (12, 16), (16, 20)]), line([(5, 12), (19, 12)], S))

@icon('diff-expand-all')
def _(): return U(chevron([(8, 7.5), (12, 3.5), (16, 7.5)]), chevron([(8, 16.5), (12, 20.5), (16, 16.5)]), line([(5, 12), (19, 12)], S))

@icon('sort')
def _(): return U(arrow((8.5, 19.5), (8.5, 5), 3.8), arrow((15.5, 4.5), (15.5, 19), 3.8))

@icon('sort-vertical')
def _(): return U(line([(4.5, 6.5), (19.5, 6.5)], S), line([(4.5, 12), (15, 12)], S), line([(4.5, 17.5), (10, 17.5)], S))

@icon('list')
def _(): return U(*[line([(4.5, y), (19.5, y)], S) for y in (6.5, 12, 17.5)])

@icon('more-horizontal')
def _(): return U(*[dot(x, 12, 3.0) for x in (5.5, 12, 18.5)])

@icon('drag-handle', 'queue-drag-handle')
def _(): return U(*[dot(x, y, 2.8) for x in (9, 15) for y in (6, 12, 18)])

@icon('command')
def _():
    w = 1.8
    return U(line([(9.2, 7), (9.2, 17)], w), line([(14.8, 7), (14.8, 17)], w), line([(7, 9.2), (17, 9.2)], w), line([(7, 14.8), (17, 14.8)], w),
             arc(7, 7, 2.2, 0, -270, w), arc(17, 7, 2.2, 180, 450, w), arc(17, 17, 2.2, 180, -90, w), arc(7, 17, 2.2, 0, 270, w))

@icon('wrap-text', 'diff-wrap')
def _():
    return U(line([(4.5, 6.5), (19.5, 6.5)], S), line([(4.5, 12), (16, 12)] + arc_pts(16, 14.75, 2.75, -90, 90, 16) + [(13.6, 17.5)], S),
             arrow_head((13, 17.5), (-1, 0), 2.8), line([(4.5, 17.5), (8.5, 17.5)], S))

@icon('action-lint', 'browser-code')
def _(): return U(chevron([(8, 7), (3.5, 12), (8, 17)]), chevron([(16, 7), (20.5, 12), (16, 17)]), line([(13.4, 5), (10.6, 19)], S))

@icon('cloud-activity')
def _(): return line([(2.5, 12.5), (6.2, 12.5), (9, 6), (15, 18), (17.8, 12.5), (21.5, 12.5)], S, 'round', 'round')

@icon('refresh')
def _(): return U(arc_arrow(12, 12, 7.5, 200, 335), arc_arrow(12, 12, 7.5, 20, 155))

@icon('restart')
def _(): return arc_arrow(12, 12.5, 7.6, 120, 400)

@icon('restore')
def _(): return arc_arrow(12, 12.5, 7.6, 60, -220)

@icon('history', 'automation-runs')
def _():
    face = clock_face(12, 12.5, 5.6, 1.5)
    return U(face, arc_arrow(12, 12.5, 9, 50, -215, 1.8, 2.6))

# ---- status discs ---------------------------------------------------------
@icon('add-circle')
def _(): return disk_with(plus_mark(12, 12, 3.4, M))

@icon('close-circle', 'status-failed')
def _(): return disk_with(x_mark(12, 12, 2.7, M))

@icon('check-circle', 'pr-checks')
def _(): return disk_with(check_mark(.42, 12, 12.2, M))

@icon('info-circle', 'information')
def _(): return disk_with(rr(11.15, 10.6, 1.7, 5.6, .85), dot(12, 7.9, 1.9))

@icon('alert-circle')
def _(): return disk_with(rr(11.15, 7.2, 1.7, 5.6, .85), dot(12, 15.9, 1.9))

@icon('status-question', 'help-circle')
def _():
    q = line(arc_pts(12, 10, 2.4, 180, 395, 20) + [(12, 12.3), (12, 13.2)], M)
    return disk_with(q, dot(12, 16.3, 1.9))

@icon('clock-circle', 'status-queued', 'diff-turn')
def _(): return clock_face()

@icon('danger-triangle')
def _(): return cut(poly([(12, 3), (21.8, 20), (2.2, 20)], 2.0), rr(11.15, 9, 1.7, 5.4, .85), dot(12, 16.8, 1.9))

@icon('loading')
def _(): return arc(12, 12, 8, -90, 0, S + .2), ring(12, 12, 8, S + .2).difference(rr(12, 0, 12, 12.01, 0))

# ---- git ------------------------------------------------------------------
@icon('git-branch', 'worktree', 'git-lane-branch', 'git-state-branch')
def _():
    nodes = U(node(6.5, 5), node(6.5, 19), node(17.5, 6.5))
    return U(nodes, line([(6.5, 7), (6.5, 17)], W, 'flat'), line(bezier((17.5, 8.5), (17.5, 13), (8, 12), (6.8, 16.6)), W, 'flat'))

@icon('pull-request', 'git-lane-pr', 'git-state-open')
def _():
    path = line([(18, 17), (18, 9.5), (17.3, 7.4), (15.2, 6.4), (12.6, 6.4)], W, 'flat', 'round')
    return U(git_pr_base(), node(18, 19), path, poly([(10.4, 6.4), (13.4, 3.7), (13.4, 9.1)], .4))

@icon('pull-request-draft', 'git-lane-pr-draft', 'git-state-draft')
def _(): return U(git_pr_base(), node(18, 19), dot(18, 12.6, 2.2), dot(18, 7.4, 2.2))

@icon('git-lane-pr-closed', 'git-state-closed')
def _(): return U(git_pr_base(), node(18, 19), x_mark(18, 7, 2.6, W))

@icon('git-lane-merge', 'git-state-merged')
def _():
    nodes = U(node(6, 5), node(6, 19), node(18, 13))
    return U(nodes, line([(6, 7), (6, 17)], W, 'flat'), line(bezier((6.4, 7.5), (7.4, 12), (11, 13), (16, 13)), W, 'flat'))

@icon('fork', 'fork-split')
def _():
    arms = U(line(bezier((6, 7), (6, 12), (12, 10.5), (12, 17)), W, 'flat'), line(bezier((18, 7), (18, 12), (12, 10.5), (12, 17)), W, 'flat'))
    return U(node(6, 5), node(18, 5), node(12, 19), arms)

@icon('git-compare')
def _():
    a = U(line([(6, 7), (6, 13.5)] + arc_pts(10, 13.5, 4, 180, 90, 12) + [(12.6, 17.5)], W, 'flat'), poly([(15, 17.5), (12, 14.8), (12, 20.2)], .4))
    return U(node(6, 5.5), node(18, 18.5), a, rot(a, 180))

@icon('pr-conflicts')
def _():
    return U(git_pr_base(), line(bezier((18, 11), (18, 15.5), (8, 14), (6.6, 17)), W, 'flat'), x_mark(18, 6.5, 2.6, W))

# ---- documents ------------------------------------------------------------
@icon('document', 'pr-view')
def _(): return page_with(line([(8.5, 12.6), (15.5, 12.6)], K), line([(8.5, 16.2), (12.5, 16.2)], K))

@icon('document-add')
def _(): return page_with(plus_mark(12, 14.4, 2.8, K))

@icon('file-code')
def _(): return page_with(chevron([(10.2, 11.6), (8.2, 14), (10.2, 16.4)], K), chevron([(13.8, 11.6), (15.8, 14), (13.8, 16.4)], K))

@icon('file-markdown')
def _():
    return page_with(line([(8, 16.6), (8, 11.8), (10.1, 14.1), (12.2, 11.8), (12.2, 16.6)], 1.4, 'round', 'round'),
                     line([(15.6, 11.8), (15.6, 16.2)], 1.4), chevron([(14.3, 15), (15.6, 16.4), (16.9, 15)], 1.4))

@icon('file-style')
def _(): return page_with(*[dot(x, 14.4, 2.0) for x in (8.8, 12, 15.2)])

@icon('file-data')
def _():
    def disc(y):
        return U(ellipse(12, y, 7.5, 2.6), rr(4.5, y, 15, 3.6, 0), ellipse(12, y + 3.6, 7.5, 2.6))
    top = U(ellipse(12, 5.6, 7.5, 2.8))
    rest = cut(U(disc(6.6), disc(11.6), ellipse(12, 16.2, 7.5, 2.6), rr(4.5, 11.6, 15, 4.6, 0)), top.buffer(1.0))
    return top, rest

@icon('file-image', 'gallery')
def _():
    frame = rr(2.5, 4, 19, 16, 3.4)
    hills = frame.intersection(poly([(0, 21), (0, 17.5), (8.5, 11), (13, 15.5), (16, 12.8), (24, 19), (24, 21)]))
    sun = circle(15.6, 8.6, 1.9)
    return U(hills, sun), cut(frame, hills, sun, gap=1.1)

@icon('file-tree')
def _():
    links = U(line([(6.5, 8), (6.5, 18.2), (13.5, 18.2)], W, 'flat', 'round'), line([(6.5, 11), (13.5, 11)], W, 'flat'))
    return U(rr(3, 3, 7, 6, 2), links), U(rr(14, 8.2, 7, 5.6, 1.8), rr(14, 15.4, 7, 5.6, 1.8))

@icon('floppy-disk')
def _():
    body = poly([(3.5, 6), (6, 3.5), (16.2, 3.5), (20.5, 7.8), (20.5, 18), (18, 20.5), (6, 20.5), (3.5, 18)], 1.5)
    label = rr(7.5, 13, 9, 7.5, 1.4, (1, 1, 0, 0))
    return cut(body, rr(8, 2.5, 6.6, 4.6, 1.1, (0, 0, 1, 1)), label.buffer(1.0)), label

@icon('checklist', 'tool-todo')
def _():
    m = [line([(8, 11), (9.2, 12.2), (11, 10.2)], 1.4, 'round', 'round'), line([(13.2, 11.2), (16.2, 11.2)], 1.4),
         line([(8, 16), (9.2, 17.2), (11, 15.2)], 1.4, 'round', 'round'), line([(13.2, 16.2), (16.2, 16.2)], 1.4)]
    return cut(clipboard(), *m)

@icon('settings-defaults', 'automation-sidebar', 'status-plan')
def _(): return cut(clipboard(), check_mark(.4, 12, 13.6, M))

@icon('calendar')
def _():
    rings = U(rr(7, 2.2, 2.2, 4.6, 1.1), rr(14.8, 2.2, 2.2, 4.6, 1.1))
    header = cut(rr(3, 4.5, 18, 5, 3.2, (1, 1, 0, 0)), rings, gap=1.0)
    body = cut(rr(3, 11, 18, 10, 3.2, (0, 0, 1, 1)), *[dot(x, y, 1.8) for x, y in ((8, 14.4), (12, 14.4), (16, 14.4), (8, 17.8), (12, 17.8))])
    return U(body, rings), header

# ---- settings & tools -----------------------------------------------------
@icon('settings', 'settings-general')
def _(): return circle(12, 12, 2.4), gear()

@icon('settings-minimalistic', 'action-configure')
def _(): return gear(6, 7.2, 2.8, 4.4)

@icon('tuning')
def _():
    knobs = [rr(x - 2.2, y - 2.2, 4.4, 4.4, 1.4) for x, y in ((15, 6.5), (9, 12), (13.5, 17.5))]
    tracks = U(*[line([(4, y), (20, y)], 1.6) for y in (6.5, 12, 17.5)])
    return U(cut(tracks, *knobs, gap=1.0), *knobs)

@icon('action-build', 'settings-providers')
def _():
    top = poly([(12, 2.8), (20.4, 7), (12, 11.2), (3.6, 7)], .9)
    left = poly([(3.6, 8.6), (11.2, 12.4), (11.2, 21.2), (3.6, 17)], .9)
    right = poly([(12.8, 12.4), (20.4, 8.6), (20.4, 17), (12.8, 21.2)], .9)
    return U(left, right), top

@icon('settings-plugins', 'plug')
def _():
    body = rr(6, 9, 12, 7.5, 3.2, (0, 0, 1, 1))
    return U(rr(8.6, 3, 2.1, 5, 1.05), rr(13.3, 3, 2.1, 5, 1.05), line([(12, 17), (12, 21)], S)), body

@icon('widget')
def _(): return soften(U(rr(3, 7.5, 13.5, 13.5, 3), circle(9.75, 6.4, 2.5), circle(17.6, 14.25, 2.5)), .8)

@icon('pr-repair', 'tool-generic')
def _():
    head = cut(circle(15.8, 8.2, 5), rot(rr(14.5, 0, 2.6, 8, 1.1), 45, (15.8, 8.2)))
    return soften(U(head, line([(13, 11), (5, 19)], 3.0)), .5)

@icon('action-debug')
def _():
    body = ellipse(12, 14.4, 5, 6.4)
    head = circle(12, 7.2, 3.2).intersection(rr(0, 0, 24, 7.8, 0))
    legs = [line(p, 1.6) for p in (((7.2, 11.2), (4, 9.6)), ((7, 14.8), (3.6, 14.8)), ((7.4, 18.2), (4.4, 20.4)))]
    return U(head, *legs, *[flipx(l) for l in legs]), cut(body, head, gap=1.0)

@icon('action-play')
def _(): return poly([(7, 4.5), (19.5, 12), (7, 19.5)], 2.0)

@icon('pause')
def _(): return U(rr(6, 5, 4, 14, 1.4), rr(14, 5, 4, 14, 1.4))

@icon('stop')
def _(): return rr(5.5, 5.5, 13, 13, 3.2)

@icon('action-test')
def _():
    rim = rr(6.5, 2.5, 11, 2.6, 1.3)
    liquid = rr(8.5, 12, 7, 9.5, 3.5, (0, 0, 1, 1))
    glass = rr(8.5, 5.5, 7, 5.3, 0)
    return U(rim, liquid), glass

@icon('access-ask', 'status-permission')
def _(): return lock_shape()

@icon('access-full')
def _(): return lock_shape(True)

@icon('access-auto')
def _():
    s = shield()
    return s.intersection(rr(0, 0, 11.25, 24, 0)), s.intersection(rr(12.75, 0, 12, 24, 0))

@icon('automation-security')
def _(): return cut(shield(), check_mark(.4, 12, 11.8, M))

@icon('access-read-only', 'eye')
def _(): return eye_shape()

@icon('eye-closed')
def _(): return slashed(eye_shape())

@icon('key-minimalistic')
def _():
    return U(cut(circle(8.4, 15.6, 5), circle(8.4, 15.6, 1.7)), line([(11.6, 12.4), (19.5, 4.5)], 2.2), line([(16, 8), (18.3, 10.3)], 2.2), line([(13.8, 10.2), (15.4, 11.8)], 2.2))

@icon('magnifer', 'palette-search')
def _(): return U(ring(10.5, 10.5, 6, 2.0), line([(15.4, 15.4), (19.6, 19.6)], 2.6)), circle(10.5, 10.5, 4.2)

def pen_body(dx=0, dy=0):
    p = cut(soften(poly([(4.5, 15.5), (15.5, 4.5), (19.5, 8.5), (8.5, 19.5), (3.5, 20.5)], .8), .5), line([(13.2, 6.8), (17.2, 10.8)], K, 'flat'))
    return move(p, dx, dy)

@icon('pen', 'tool-edit')
def _(): return pen_body()

@icon('automation-edit')
def _(): return U(move(scale_about(pen_body(), .85), -1, -1.5), line([(12.5, 20.5), (20, 20.5)], S))

@icon('pen-new-square')
def _():
    pen = poly([(10, 14), (18.6, 5.4), (21, 7.8), (12.4, 16.4), (9, 17.4)], .6)
    return over(pen, rr(3, 4.5, 15.5, 16, 3.4), 1.2)

@icon('trash-bin-minimalistic')
def _():
    lid = U(rr(3, 4.6, 18, 2.4, 1.2), rr(9, 2.5, 6, 3.2, 1.1))
    body = cut(poly([(5, 8.8), (19, 8.8), (17.8, 21), (6.2, 21)], 1.6), line([(10.2, 12.2), (10.2, 17.6)], K), line([(13.8, 12.2), (13.8, 17.6)], K))
    return lid, body

@icon('copy', 'diff-copy', 'window-restore')
def _(): return over(rr(3, 8, 13, 13, 3), rr(8, 3, 13, 13, 3))

@icon('window-maximize')
def _(): return cut(rr(4.5, 4.5, 15, 15, 3.4), rr(6.5, 6.5, 11, 11, 1.6))

@icon('paperclip', 'queue-paperclip')
def _():
    pts = [(16, 7)] + [(16, 15.6)] + arc_pts(12, 15.6, 4, 0, 180, 20) + [(8, 6)] + arc_pts(10.9, 6, 2.9, 180, 360, 14) + [(13.8, 14.8)]
    return rot(line(pts, S), 40)

def chain_link(cx, cy):
    outer = rr(cx - 5.6, cy - 3.4, 11.2, 6.8, 3.4)
    inner = rr(cx - 3.6, cy - 1.4, 7.2, 2.8, 1.4)
    return rot(outer.difference(inner), -45, (cx, cy))

@icon('link')
def _():
    a, b = chain_link(8.8, 15.2), chain_link(15.2, 8.8)
    return U(cut(a, b, gap=1.0), b)

@icon('link-broken')
def _():
    return U(cut(G['link'](), rot(rr(4, 10.8, 16, 2.4, 0), -45)), line([(4.5, 4.5), (6.6, 6.6)], 1.6), line([(17.4, 17.4), (19.5, 19.5)], 1.6))

@icon('pin')
def _():
    body = poly([(8.8, 5), (15.2, 5), (16, 11.6), (18.4, 14.4), (5.6, 14.4), (8, 11.6)], 1.1)
    return U(rr(7.5, 2.5, 9, 3, 1.5), body, line([(12, 14.4), (12, 21)], S))

@icon('tag')
def _(): return cut(poly([(3, 3), (12, 3), (21, 12), (12, 21), (3, 12)], 2.2), circle(8, 8, 1.6))

@icon('bookmark')
def _(): return poly([(5.5, 3.5), (18.5, 3.5), (18.5, 21), (12, 16.6), (5.5, 21)], 1.7)

@icon('star', 'star-bold', 'model-favorite-filled')
def _(): return star()

@icon('bell')
def _():
    dome = U(circle(12, 10.4, 5.9).intersection(rr(0, 0, 24, 10.4, 0)), rr(6.1, 10.4, 11.8, 5.4, 0))
    body = soften(U(dome, rr(3.8, 15, 16.4, 3, 1.5)), 1.1)
    return U(rr(9.8, 19.4, 4.4, 2.2, 1.1), rr(11.1, 2.4, 1.8, 2.6, .9)), body

@icon('sun')
def _(): return U(circle(12, 12, 4.2), *[rot(line([(12, 2.6), (12, 4.6)], S), a) for a in range(0, 360, 45)])

@icon('moon')
def _(): return soften(cut(circle(11.2, 12.8, 8.4), circle(17.2, 7, 6.6)), .4)

@icon('cloud')
def _():
    return None, soften(U(circle(8, 14.6, 4.2), circle(13, 11.6, 5.2), circle(17.4, 15, 3.6), rr(4, 13.6, 16.8, 6.2, 3.1)), .7)

@icon('global', 'globe', 'tool-web')
def _():
    merid = ellipse(12, 12, 4.2 + K / 2, 11.5).difference(ellipse(12, 12, 4.2 - K / 2, 11))
    return cut(circle(12, 12, 9.5), merid, line([(1, 12), (23, 12)], K, 'flat'))

def mic():
    return U(rr(8.5, 2.5, 7, 11.5, 3.5), line(arc_pts(12, 10.6, 6.4, 0, 180, 24), W), line([(12, 17), (12, 20.5)], W), line([(8.8, 20.5), (15.2, 20.5)], W))

@icon('microphone')
def _(): return mic()

@icon('microphone-off')
def _(): return slashed(mic())

@icon('volume-loud')
def _():
    spk = poly([(3, 9.2), (6.8, 9.2), (11.6, 4.8), (11.6, 19.2), (6.8, 14.8), (3, 14.8)], 1.1)
    return U(spk, arc(12, 12, 4, -50, 50, W), arc(12, 12, 7.6, -55, 55, W))

def wifi_shape():
    return U(dot(12, 18.2, 2.8), arc(12, 18.6, 5.6, 225, 315, S), arc(12, 18.6, 10.2, 228, 312, S))

@icon('wifi')
def _(): return wifi_shape()

@icon('wifi-off')
def _(): return slashed(wifi_shape())

@icon('phone-hang-up')
def _():
    band = ellipse(12, 15, 9.8, 7).difference(ellipse(12, 18, 7, 6)).intersection(rr(0, 0, 24, 16.2, 0))
    return soften(U(band, rr(1.8, 12.6, 5.6, 4.8, 2), rr(16.6, 12.6, 5.6, 4.8, 2)), .6)

@icon('logout-2')
def _():
    out = U(line([(9.5, 12), (20, 12)], S), chevron([(16.8, 8.8), (20, 12), (16.8, 15.2)]))
    return over(out, rr(3, 3.5, 10.5, 17, 3.2))

@icon('login')
def _():
    into = U(line([(3, 12), (13.5, 12)], S), chevron([(10.3, 8.8), (13.5, 12), (10.3, 15.2)]))
    return over(into, rr(10.5, 3.5, 10.5, 17, 3.2))

@icon('upload')
def _():
    tray = line([(4, 14.5), (4, 17.2)] + arc_pts(7.2, 17.2, 3.2, 180, 90, 8) + [(16.8, 20.4)] + arc_pts(16.8, 17.2, 3.2, 90, 0, 8) + [(20, 14.5)], S)
    return U(tray, arrow((12, 15.5), (12, 4), 4.2))

# Usage, everywhere it is named: a solid dial with the needle carved out, so it
# weighs the same as its neighbours and stays readable at 14px.
@icon('analytics', 'dashboard-speed')
def _():
    dial = soften(circle(12, 13.2, 9.5).intersection(rr(0, 0, 24, 19.8, 0)), .6).buffer(-1).buffer(1, quad_segs=QS)
    return cut(dial, line([(12, 14.6), (16, 9)], 2.0), circle(12, 14.6, 2.1))

@icon('coffee')
def _():
    cup = rr(3, 9.2, 14, 11.3, 4.4, (0, 0, 1, 1)).buffer(-.7).buffer(.7, quad_segs=QS)
    handle = cut(ring(17, 13.4, 3.1, 1.9), rr(3, 9.2, 13, 11.3))
    steam = [line([(x, 3.4), (x, 6.4)], 1.9) for x in (7.4, 12.6)]
    return U(cup, handle, *steam)

# A brand mark, carved out of a plate so it has the set's weight.
@icon('contact-x')
def _():
    outer = [(17.53, 3), (20.6, 3), (13.89, 10.67), (21.78, 21), (15.6, 21), (10.76, 14.67), (5.22, 21), (2.15, 21), (9.33, 12.8), (1.76, 3), (8.1, 3), (12.47, 8.78)]
    inner = [(16.45, 19.17), (18.15, 19.17), (7.17, 4.74), (5.35, 4.74)]
    mark = Polygon(outer, [inner])
    return cut(rr(2.5, 2.5, 19, 19, 4.6), scale_about(mark, .58))

@icon('terminal')
def _():
    return cut(rr(2.5, 4, 19, 16, 3.4), chevron([(7, 9.5), (9.6, 12), (7, 14.5)], K), line([(12, 14.5), (16, 14.5)], K))

def two_tone(panel):
    return panel, cut(rr(2.5, 4.5, 19, 15, 3.2), panel.buffer(.9))

@icon('split-columns')
def _(): return two_tone(rr(2.5, 4.5, 7, 15, 3.2, (1, 0, 0, 1)))

@icon('panel-bottom')
def _(): return two_tone(rr(2.5, 13.5, 19, 6, 3.2, (0, 0, 1, 1)))

@icon('diff-split')
def _(): return two_tone(rr(2.5, 4.5, 8.8, 15, 3.2, (1, 0, 0, 1)))

@icon('diff-stacked')
def _(): return two_tone(rr(2.5, 4.5, 19, 6.8, 3.2, (1, 1, 0, 0)))

@icon('diff-plus-minus')
def _(): return U(plus_mark(12, 9, 3.8, S), line([(8.2, 18.5), (15.8, 18.5)], S))

@icon('automation-mail')
def _(): return cut(rr(2.5, 5, 19, 14, 3.2), line([(3, 8), (12, 13.4), (21, 8)], K, 'round', 'round'))

@icon('automation-manual', 'browser-select')
def _(): return poly([(5.5, 3.5), (19, 11), (13, 12.8), (10.2, 18.8)], 1.3)

@icon('automation-webhook')
def _():
    links = U(line([(12, 6), (7.8, 13.2)], W), line([(5.5, 17.5), (14, 17.5)], W), line([(18.5, 17.5), (14.4, 10.4)], W))
    return U(node(12, 5.6, 4.6), node(5.4, 17.6, 4.6), node(18.6, 17.6, 4.6), links)

@icon('browser-cookie')
def _(): return cut(circle(12, 12, 9.5), circle(20.2, 3.8, 4.6), dot(8.2, 9.2, 2.2), dot(14, 14.4, 2.2), dot(8.6, 15.6, 1.9), dot(15.2, 9.8, 1.6))

@icon('browser-brush')
def _():
    head = poly([(11.6, 9.8), (14.2, 12.4), (12.4, 17.2), (6, 20.6), (3.4, 18), (6.8, 11.6)], 1.1)
    return line([(20, 4), (14.4, 9.6)], 2.4), head


@icon('flag')
def _():
    return U(rr(4, 3, 2, 18, 1), poly([(5, 4), (12, 3), (20.5, 5), (20.5, 15),
                                      (12, 13), (5, 14)], 1.0))

@icon('qr')
def _():
    def finder(x, y):
        return cut(rr(x, y, 8, 8, 1.8), rr(x + 2.6, y + 2.6, 2.8, 2.8, .5))
    return U(finder(3, 3), finder(13, 3), finder(3, 13),
             rr(13, 13, 3, 3, .5), rr(18, 13, 3, 8, .5), rr(13, 18, 7, 3, .5))

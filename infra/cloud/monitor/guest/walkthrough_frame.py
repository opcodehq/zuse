"""Draw the walkthrough player around a finished film: its title, a bar with one part per
chapter, and the chapters beside it. GitHub plays a video but cannot show our player page,
so the comment gets this one."""
import math
import subprocess

import gi
gi.require_version("Pango", "1.0")
gi.require_version("PangoCairo", "1.0")
import cairo
from gi.repository import Pango, PangoCairo

# Sized to be read in a comment, where GitHub shows the video at under half this width.
WIDTH, HEIGHT = 1920, 960
SIDE = 470
HEAD = 78
FILM = (21, HEAD, 1408, 792)
BAR = HEAD + FILM[3] + 45
FPS = 12
CARD, WHITE, TEXT, DIM = (0.98, 0.98, 0.976), (1, 1, 1), (0.106, 0.11, 0.094), (0.463, 0.471, 0.435)
TRACK, LINE, GOOD, BAD = (0.851, 0.851, 0.839), (0.92, 0.92, 0.915), (0.173, 0.541, 0.239), (0.812, 0.227, 0.169)


def clock(seconds):
    return f"{int(seconds) // 60}:{int(seconds) % 60:02d}"


def rounded(c, x, y, w, h, r):
    c.new_sub_path()
    for cx, cy, start in ((x + w - r, y + r, -90), (x + w - r, y + h - r, 0), (x + r, y + h - r, 90), (x + r, y + r, 180)):
        c.arc(cx, cy, r, math.radians(start), math.radians(start + 90))
    c.close_path()


def text(c, value, x, y, size, color, width=None, lines=1, font="Inter", weight=400):
    """Draw text with its top left corner at x, y; return its size. Too much text ends in an ellipsis."""
    layout = PangoCairo.create_layout(c)
    face = Pango.FontDescription(font)
    face.set_absolute_size(size * Pango.SCALE)
    face.set_weight(weight)
    layout.set_font_description(face)
    layout.set_text(" ".join(value.split()), -1)
    if width:
        layout.set_width(int(width * Pango.SCALE))
        layout.set_height(-lines)
        layout.set_wrap(Pango.WrapMode.WORD_CHAR)
        layout.set_ellipsize(Pango.EllipsizeMode.END)
    if color:
        c.set_source_rgb(*color)
        c.move_to(x, y)
        PangoCairo.show_layout(c, layout)
    return layout.get_pixel_size()


def sign(c, status, x, y, color):
    """A tick, a cross or a play mark centred on x, y."""
    c.set_source_rgb(*color)
    c.set_line_width(3)
    c.set_line_cap(cairo.LINE_CAP_ROUND)
    c.set_line_join(cairo.LINE_JOIN_ROUND)
    if status == "passed":
        c.move_to(x - 9, y + 1); c.line_to(x - 3, y + 7); c.line_to(x + 9, y - 7)
        c.stroke()
    elif status == "failed":
        for way in (1, -1):
            c.move_to(x - 7, y - 7 * way); c.line_to(x + 7, y + 7 * way)
        c.stroke()
    else:
        c.move_to(x - 6, y - 9); c.line_to(x + 9, y); c.line_to(x - 6, y + 9)
        c.close_path(); c.fill()


def row(c, chapter, active, x, y, width, draw=True):
    """One chapter. Returns its height."""
    failed = chapter["status"] == "failed"
    inner = width - 56 - 78
    title = text(c, chapter["title"], 0, 0, 23, None, inner, 2)[1]
    note = chapter.get("note") if active or failed else None
    extra = text(c, note, 0, 0, 20, None, inner, 3)[1] + 5 if note else 0
    height = title + extra + 32
    if not draw:
        return height
    if active:
        rounded(c, x, y, width, height, 14)
        c.set_source_rgb(*WHITE); c.fill_preserve()
        c.set_source_rgb(*LINE); c.set_line_width(2); c.stroke()
    middle = y + height / 2
    if chapter["status"] in ("passed", "failed"):
        sign(c, chapter["status"], x + 29, middle, BAD if failed else GOOD)
    elif active:
        sign(c, "playing", x + 29, middle, TEXT)
    else:
        text(c, f"{chapter['index']:02d}", x + 16, middle - 13, 20, DIM, font="DejaVu Sans Mono")
    text(c, chapter["title"], x + 56, y + 16, 23, TEXT, inner, 2)
    if note:
        text(c, note, x + 56, y + 16 + title + 5, 20, DIM, inner, 3)
    at = clock(chapter["startSeconds"])
    wide, high = text(c, at, 0, 0, 20, None, font="DejaVu Sans Mono")
    text(c, at, x + width - 16 - wide, middle - high / 2, 20, DIM, font="DejaVu Sans Mono")
    return height


def scene(video, active):
    """Everything that only changes with the chapter. The film shows through the hole."""
    surface = cairo.ImageSurface(cairo.FORMAT_ARGB32, WIDTH, HEIGHT)
    c = cairo.Context(surface)
    c.set_source_rgb(*CARD); c.paint()
    left, top, wide, high = FILM
    c.set_operator(cairo.OPERATOR_CLEAR); rounded(c, left, top, wide, high, 12); c.fill()
    c.set_operator(cairo.OPERATOR_OVER)
    rounded(c, left, top, wide, high, 12); c.set_source_rgb(*LINE); c.set_line_width(2); c.stroke()
    side = WIDTH - SIDE
    c.set_source_rgb(*LINE); c.rectangle(side, 0, 2, HEIGHT); c.fill()
    text(c, video["title"], left + 8, 24, 25, TEXT, wide - 16, weight=500)
    chapters = video["chapters"]
    word = text(c, "Chapters", side + 28, 26, 23, DIM)[0]
    text(c, str(len(chapters)), side + 28 + word + 12, 28, 20, DIM, font="DejaVu Sans Mono")
    # A list that is too long starts further down, so the current chapter is always in it.
    foot = HEIGHT - 78
    heights = [row(c, chapter, n == active, 0, 0, SIDE - 32, draw=False) for n, chapter in enumerate(chapters)]
    first = 0
    while first < active and sum(heights[first:active + 1]) > foot - HEAD:
        first += 1
    y = HEAD
    for n in range(first, len(chapters)):
        if y + heights[n] > foot:
            break
        row(c, chapters[n], n == active, side + 16, y, SIDE - 32)
        y += heights[n]
    x = side + 44
    for status, color in (("passed", GOOD), ("failed", BAD)):
        count = video["summary"][status]
        if count:
            sign(c, status, x, HEIGHT - 40, color)
            x += 20 + text(c, f"{count} {status}", x + 20, HEIGHT - 54, 22, DIM)[0] + 40
    return surface


def bar(c, video, total, now):
    left, _, wide, _ = FILM
    text(c, clock(now), left + 8, BAR - 13, 20, TEXT, font="DejaVu Sans Mono")
    end = text(c, clock(total), 0, 0, 20, None, font="DejaVu Sans Mono")[0]
    text(c, clock(total), left + wide - 8 - end, BAR - 13, 20, DIM, font="DejaVu Sans Mono")
    start, room = left + 8 + end + 20, wide - 2 * (end + 28)
    for chapter in video["chapters"]:
        begin, stop = chapter["startSeconds"], chapter["endSeconds"]
        x, width = start + room * begin / total, max(3, room * (stop - begin) / total - 4)
        c.set_source_rgb(*TRACK); c.rectangle(x, BAR - 4, width, 8); c.fill()
        done = min(1, max(0, (now - begin) / (stop - begin))) if stop > begin else now >= begin
        c.set_source_rgb(*(BAD if chapter["status"] == "failed" else TEXT))
        c.rectangle(x, BAR - 4, width * done, 8); c.fill()


def frame(video, film, output):
    """Write `film` with the player drawn around it."""
    total = video["durationSeconds"]
    left, top, wide, high = FILM
    command = ["ffmpeg", "-v", "error", "-y", "-i", str(film),
               "-f", "rawvideo", "-pix_fmt", "bgra", "-s", f"{WIDTH}x{HEIGHT}", "-r", str(FPS), "-i", "-",
               "-filter_complex",
               f"[0:v]fps={FPS},scale={wide}:{high}:force_original_aspect_ratio=decrease:flags=lanczos,"
               f"pad={WIDTH}:{HEIGHT}:{left}+({wide}-iw)/2:{top}+({high}-ih)/2:color=0xfafaf9,tpad=stop_mode=clone:stop=-1[film];"
               "[film][1:v]overlay=shortest=1:format=auto,format=yuv420p",
               "-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-movflags", "+faststart", str(output)]
    process = subprocess.Popen(command, stdin=subprocess.PIPE, stderr=subprocess.PIPE)
    shown, base = None, None
    try:
        for n in range(max(1, round(total * FPS))):
            now = min(total, (n + 1) / FPS)
            active = max([i for i, ch in enumerate(video["chapters"]) if ch["startSeconds"] <= now], default=0)
            if active != shown:
                shown, base = active, scene(video, active)
            picture = cairo.ImageSurface(cairo.FORMAT_ARGB32, WIDTH, HEIGHT)
            c = cairo.Context(picture)
            c.set_source_surface(base); c.paint()
            bar(c, video, total, now)
            picture.flush()
            process.stdin.write(picture.get_data())
    except BrokenPipeError:
        pass
    problem = process.communicate()[1].decode(errors="replace").strip()
    if process.returncode:
        raise RuntimeError("The player could not be drawn around the video: " + problem[-300:])

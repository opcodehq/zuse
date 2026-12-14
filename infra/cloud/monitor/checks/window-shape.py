"""Check the disposable drag fixture's frame, including Openbox state changes."""
import subprocess
import time

from Xlib import X, display
from Xlib.ext import shape

connection = display.Display()
root = connection.screen().root
active = root.get_full_property(connection.intern_atom("_NET_ACTIVE_WINDOW"), X.AnyPropertyType)
client = connection.create_resource_object("window", int(active.value[0]))
assert client.get_wm_name() == "Drag", "Expected the isolated drag fixture"
frame = client.query_tree().parent


def check_frame(maximized=False, old_width=None):
    time.sleep(0.2)  # Allow Openbox to finish resetting the frame mask.
    deadline = time.monotonic() + 3
    while time.monotonic() < deadline:
        size = frame.get_geometry()
        rectangles = frame.shape_get_rectangles(shape.SK.Bounding).rectangles
        if size.width != old_width and rectangles:
            if maximized:
                if size.width == connection.screen().width_in_pixels and len(rectangles) == 1:
                    return size.width
            elif (rectangles[0].x > 0 and rectangles[-1].x > 0
                  and rectangles[-1].y + rectangles[-1].height == size.height
                  and max(r.width for r in rectangles) == size.width):
                return size.width
        time.sleep(0.05)
    raise AssertionError(f"Unexpected clipping for {size.width}x{size.height}, maximized={maximized}")


width = check_frame()
target = "720" if width > 800 else "960"
subprocess.run(["xdotool", "windowsize", str(client.id), target, "460"], check=True)
check_frame(old_width=width)
subprocess.run(["xdotool", "key", "alt+F10"], check=True)
check_frame(maximized=True)
subprocess.run(["xdotool", "key", "alt+F10"], check=True)
check_frame()

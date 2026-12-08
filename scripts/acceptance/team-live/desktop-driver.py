#!/usr/bin/env python3
"""Replay X11 input and capture native desktop windows by fixture account."""

import argparse
import json
from pathlib import Path
import subprocess
import time

from Xlib import X, XK
from Xlib.display import Display
from Xlib.ext.xtest import fake_input


class Desktop:
    def __init__(self, display, width, height):
        self.name = display
        self.connection = Display(display)
        root = self.connection.screen().root
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            visible = [
                child for child in root.query_tree().children
                if child.get_attributes().map_state == X.IsViewable
                and child.get_geometry().width >= 400
            ]
            if len(visible) == 1:
                self.window = visible[0]
                self.window.configure(x=0, y=0, width=width, height=height)
                self.window.set_input_focus(X.RevertToParent, X.CurrentTime)
                self.connection.sync()
                return
            time.sleep(0.2)
        raise RuntimeError(f"No single visible application window on {display}")

    def input(self, event, detail=0, **parameters):
        fake_input(self.connection, event, detail, **parameters)
        self.connection.sync()
        time.sleep(0.06)

    def press(self, names):
        modifiers = {"Control": "Control_L", "Alt": "Alt_L", "Shift": "Shift_L",
                     "Super": "Super_L", "Escape": "Escape"}
        codes = [self.keycode(XK.string_to_keysym(modifiers.get(name, name)))
                 for name in names.split("+")]
        for code in codes:
            self.input(X.KeyPress, code)
        for code in reversed(codes):
            self.input(X.KeyRelease, code)

    def keycode(self, keysym):
        code = self.connection.keysym_to_keycode(keysym)
        if not code:
            raise ValueError(f"No X keycode for keysym {keysym}")
        return code

    def type(self, text):
        shift = self.keycode(XK.XK_Shift_L)
        for character in text:
            keysym = XK.XK_Return if character == "\n" else ord(character)
            matches = self.connection.keysym_to_keycodes(keysym)
            pair = next(((code, level) for code, level in matches if level < 2), None)
            if not pair:
                raise ValueError(f"No X key mapping for {character!r}")
            code, level = pair
            if level:
                self.input(X.KeyPress, shift)
            self.input(X.KeyPress, code)
            self.input(X.KeyRelease, code)
            if level:
                self.input(X.KeyRelease, shift)

    def run(self, step, out):
        if "click" in step or "move" in step:
            x, y = step.get("click", step.get("move"))
            self.input(X.MotionNotify, x=x, y=y)
            if "click" in step:
                self.input(X.ButtonPress, 1)
                self.input(X.ButtonRelease, 1)
        if "press" in step:
            self.press(step["press"])
        if "type" in step:
            self.type(step["type"])
        if "scroll" in step:
            x, y, distance = step["scroll"]
            self.input(X.MotionNotify, x=x, y=y)
            button = 5 if distance > 0 else 4
            for _ in range(abs(distance)):
                self.input(X.ButtonPress, button)
                self.input(X.ButtonRelease, button)
        time.sleep(step.get("wait", 250) / 1000)
        if name := step.get("shot"):
            filename = Path(name).name
            if Path(filename).suffix != ".png":
                raise ValueError("Desktop screenshots must have a .png filename")
            subprocess.run(["import", "-display", self.name, "-window", str(self.window.id),
                            str(out / filename)], check=True)
            print(filename, flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("steps", type=Path)
    parser.add_argument("--desktops", type=Path,
                        default=Path(".context/live-test-1208/desktop/desktops.json"))
    parser.add_argument("--output", type=Path)
    parser.add_argument("--size", nargs=2, type=int, default=(1280, 1000))
    args = parser.parse_args()
    targets = json.loads(args.desktops.read_text())
    out = args.output or args.desktops.parent
    out.mkdir(parents=True, exist_ok=True)
    desktops = {}
    try:
        for step in json.loads(args.steps.read_text()):
            person = step["person"]
            if person not in desktops:
                desktops[person] = Desktop(targets[person]["display"], *args.size)
            desktops[person].run(step, out)
    finally:
        for desktop in desktops.values():
            desktop.connection.close()


if __name__ == "__main__":
    main()

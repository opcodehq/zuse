"""A person's hands on the emulator: what is on screen, taps, typing, pictures."""
import base64, json, os, re, subprocess, time
import xml.etree.ElementTree as ET

APP = "com.zuse.sh.staging"
OUT = os.environ["SCREENS"]


def adb(*args, data=None, timeout=60):
    return subprocess.run(["adb", *args], input=data, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=timeout).stdout


def shell(command, **more):
    return adb("shell", command, **more).decode(errors="replace")


class Phone:
    def __init__(self, say=print):
        self.count, self.say, self.problems = len([f for f in os.listdir(OUT) if f.endswith(".png")]), say, []
        # A signed-in part ends before its token does.
        self.until = time.time() + float(os.environ.get("PART_SECONDS", "3600"))

    def left(self):
        return self.until - time.time()

    def shot(self, name):
        self.count += 1
        path = f"{OUT}/{self.count:02d}-{name}"
        png = subprocess.run(["adb", "exec-out", "screencap", "-p"], stdout=subprocess.PIPE, timeout=60).stdout
        open(path + ".png", "wb").write(png)
        open(path + ".txt", "w").write("\n".join(f"{t}  {b}" for t, b, _ in self.seen()))
        self.say(f"shot {self.count:02d}-{name}")

    def seen(self):
        for _ in range(4):
            out = shell("rm -f /sdcard/v.xml; uiautomator dump /sdcard/v.xml >/dev/null 2>&1; cat /sdcard/v.xml", timeout=90)
            if out.lstrip().startswith("<?xml"):
                break
            time.sleep(1)
        else:
            return []
        rows = []
        for node in ET.fromstring(out[out.index("<?xml"):]).iter("node"):
            box = [int(n) for n in re.findall(r"\d+", node.get("bounds"))]
            for key in ("text", "content-desc"):
                if node.get(key):
                    rows.append((node.get(key), box, node))
            if node.get("class", "").endswith("EditText"):
                rows.append(("<field>", box, node))
        return rows

    def find(self, what, exact=False):
        hits = [r for r in self.seen() if (r[0] == what if exact else what.lower() in r[0].lower())]
        return hits

    def wait(self, what, seconds=30, exact=False):
        end = min(time.time() + seconds, self.until)
        while time.time() < end:
            hits = self.find(what, exact)
            if hits:
                return hits
            time.sleep(0.7)
        return []

    def tap(self, what, seconds=20, exact=False, last=False):
        hits = self.wait(what, seconds, exact)
        if not hits:
            self.problems.append(what)
            self.say(f"NOT FOUND to tap: step {self.count}")
            self.shot("not-found")
            return False
        l, t, r, b = hits[-1 if last else 0][1]
        shell(f"input tap {(l + r) // 2} {(t + b) // 2}")
        time.sleep(1.2)
        return True

    def hold(self, what, seconds=20):
        hits = self.wait(what, seconds)
        if not hits:
            self.problems.append(what)
            return False
        l, t, r, b = hits[0][1]
        x, y = (l + r) // 2, (t + b) // 2
        shell(f"input swipe {x} {y} {x} {y} 900")
        time.sleep(1.2)
        return True

    def focused(self, seconds=6):
        end = time.time() + seconds
        while time.time() < end:
            if any(what == "<field>" and node.get("focused") == "true" for what, _, node in self.seen()):
                return True
            time.sleep(0.5)
        return False

    def type(self, text):
        """In short pieces: the tool that types stops after 10 seconds, wherever it is. Only into a
        field: with none in focus the keys press whatever buttons are there."""
        if not self.focused():
            self.problems.append("a field to type in")
            self.say(f"NO FIELD to type in: step {self.count}")
            self.shot("no-field")
            return
        for piece in re.findall(r".{1,20}(?: |$)|\S+ ?", text):
            shell("input text " + "'" + piece.replace("'", "'\\''").replace(" ", "%s") + "'")
        time.sleep(0.6)

    def holds(self, text, seconds=8):
        """Whether the text field has exactly this."""
        end = time.time() + seconds
        while time.time() < end:
            if any(what == "<field>" and node.get("text", "").strip() == text.strip() for what, _, node in self.seen()):
                return True
            time.sleep(1)
        return False

    def back(self):
        shell("input keyevent 4")
        time.sleep(1.2)

    def swipe(self, up=True):
        a, b = (1500, 700) if up else (700, 1500)
        shell(f"input swipe 540 {a} 540 {b} 300")
        time.sleep(0.8)

    def open(self):
        shell(f"am start -W -n {APP}/sh.zuse.android.MainActivity")

    def close(self):
        shell(f"am force-stop {APP}")
        time.sleep(1)


def seed(value):
    """Handed over on stdin only, and deleted by the phone once read."""
    adb("shell", f"run-as {APP} sh -c 'mkdir -p files && cat > files/seed.json'", data=json.dumps(value).encode())
    out = shell(f"am instrument -w -e class sh.zuse.android.SeedPhone {APP}.test/androidx.test.runner.AndroidJUnitRunner", timeout=120)
    if "OK (1 test)" not in out:
        # The report can't be shown for a real account: say only which kind of failure it was.
        raise SystemExit("the phone could not be signed in: " + ", ".join(sorted(set(re.findall(r"\b\w+(?:Exception|Error)\b", out)))))


def b64(value):
    return base64.urlsafe_b64encode(json.dumps(value).encode()).decode().rstrip("=")

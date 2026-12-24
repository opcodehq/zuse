"""Every state staging can't be made to show, one chat each, against standin.py."""
import json, os, re, sys, time, urllib.request
import xml.etree.ElementTree as ET
from phone import Phone, seed, b64, shell
from standin import CHATS, HISTORY, INTERN_HISTORY

p = Phone()
seed({"account": {"access_token": f"e30.{b64({'sub': 'user_test', 'email': 'ada@zuse.invalid', 'exp': 4102444800})}.test",
                  "refresh_token": "test", "user": {"first_name": "Sam"}},
      "chats": {f"w-{c}|s-{c}": INTERN_HISTORY if c == "intern" else HISTORY for c in CHATS}})


covered, missed = [], []


def need(what, good):
    """A state counts only when it was seen; one that was not makes the job fail."""
    (covered if good else missed).append(what)
    p.say(f"{'SEEN' if good else 'NOT SEEN'}: {what}")
    return bool(good)


def asked(end):
    """How many requests ending so the app has made."""
    return len(re.findall(rf"^POST \S*{end} ", open(os.environ["SCREENS"] + "/requests.log").read(), re.M))


def chat(title, name):
    p.close()
    p.open()
    p.wait("Needs credits", 40)
    if not p.find(title):
        p.tap("Show ")
    p.tap(title)
    time.sleep(4)
    p.shot(name)
    need(name + ": the chat is open", p.find("Back to chats") and p.find(title, True))


def write(text, name, send=True, leaves=True):
    p.tap("<field>", exact=True, last=True)
    p.type(text)
    whole = p.holds(text) or name == "picker"  # that one adds to what is there
    p.shot(name + "-typed")
    if not need(name + ": the field holds all of the text", whole):
        return
    if send:
        before = asked("/messages")
        p.tap("Send message", exact=True, last=True)
        time.sleep(1)
        p.shot(name + "-just-sent")
        # The exact word: "Don't allow" holds it too.
        if p.find("Allow", True):
            p.tap("Allow", exact=True)
            time.sleep(1)
            p.shot(name + "-allowed")
        time.sleep(2)
        if leaves:
            need(name + ": the message left the phone", asked("/messages") > before)


def step(what):
    try:
        what()
    except Exception as error:
        p.say(f"STEP FAILED {what.__name__}: {error!r}")
        missed.append(what.__name__ + " broke off")
        p.shot("failed-" + what.__name__)


def home():
    p.open()
    p.wait("Needs credits", 40)
    p.shot("chats")
    if not need("the chat list", p.find("Computer awake")):
        sys.exit("the phone never showed the app")


def normal():
    chat("Fix the login redirect", "chat")
    write("Please also check the sign-up page.", "asleep")
    time.sleep(6)
    p.shot("asleep-after-6s")
    need("asleep: the sent message shows", p.find("Please also check the sign-up page."))


LONG = "Run this in the shell and wait for it: sleep 60; echo done. Then reply with only the word camel spelled backwards."


def longtext():
    """On staging the ends of long typed messages were missing: is it the app or the typing tool?"""
    chat("Fix the login redirect", "long-text")
    p.tap("<field>", exact=True, last=True)
    write(LONG, "long-text")
    need("long text: the server got all of it", "TEXT normal " + json.dumps(LONG) in open(os.environ["SCREENS"] + "/requests.log").read())
    need("long text: the sent message is on screen", p.find(LONG, True))


def neverran():
    chat("Never ran", "never-ran")
    p.swipe()
    p.shot("never-ran-end")
    need("never ran: Retry and Dismiss show", p.find("Retry") and p.find("Dismiss"))
    p.tap("Dismiss", last=True)
    time.sleep(3)
    p.shot("never-ran-dismissed")
    need("never ran: one was dismissed", asked("/act") == 1)
    p.tap("Retry", last=True)
    time.sleep(3)
    p.shot("never-ran-retried")
    need("never ran: the other was tried again", asked("/act") == 2)


def button(label, name):
    """What holds this label can do. The node with the class Button is an extra one that never says it is disabled."""
    hits = p.find(label, True)
    text = shell("cat /sdcard/v.xml")
    open(os.environ["SCREENS"] + f"/{name}.xml", "w").write(text)
    if not hits:
        return None
    x, y = (hits[-1][1][0] + hits[-1][1][2]) // 2, (hits[-1][1][1] + hits[-1][1][3]) // 2
    around = []
    for node in ET.fromstring(text[text.index("<?xml"):]).iter("node"):
        l, top, right, low = [int(n) for n in re.findall(r"\d+", node.get("bounds"))]
        if l <= x <= right and top <= y <= low:
            around.append(((right - l) * (low - top), node.get("class"), "enabled=" + node.get("enabled"), "clickable=" + node.get("clickable")))
    return [a[1:] for a in sorted(around)[:4]]


def keyboard():
    return "mInputShown=true" in shell("dumpsys input_method")


def picker():
    chat("Choose a model", "picker")
    p.tap("<field>", exact=True, last=True)
    p.type("Which model?")
    time.sleep(4)
    for open_ in (True, False):
        if not open_:
            p.back()
            time.sleep(3)
        name = "keyboard-" + ("open" if open_ else "closed")
        if not need(name + ": as wanted", keyboard() == open_):
            continue
        p.say(f"{name}: around the label = {button('Opus 5', name)}")
        p.shot("picker-before-" + name)
        p.tap("Opus 5", exact=True, last=True)
        time.sleep(2)
        p.shot("picker-tapped-" + name)
        if not need(name + ": one tap opens the chat's own models", p.find("Haiku 5") and p.find("Sonnet 5")):
            continue
        if open_:
            p.tap("Close models")
        else:
            p.tap("Sonnet 5", exact=True)
        time.sleep(2)
        p.shot("picker-after-" + name)
    if p.find("Close models"):
        p.tap("Close models")
        time.sleep(2)
    need("picker: the button names the chosen model", p.find("Sonnet 5", True))
    write(" This one.", "picker")
    log = open(os.environ["SCREENS"] + "/requests.log").read()
    need("picker: the message asked for the chosen model", "ASKED picker claude-code claude-sonnet-5" in log)


def early():
    """A model picked and a message sent while the chat's settings can't be read yet, across a restart."""
    chat("Settings on their way", "early")
    p.tap("<field>", exact=True, last=True)
    p.type("Run this on Sonnet.")
    p.tap("Choose model", exact=True, last=True)
    time.sleep(2)
    p.shot("early-picker")
    # Which agent the chat runs isn't known yet, so its models show once an agent is tapped.
    if not p.find("Sonnet 5", True):
        p.tap("Claude", exact=True)
        time.sleep(1)
        p.shot("early-picker-agent")
    p.tap("Sonnet 5", exact=True)
    time.sleep(2)
    if p.find("Close models"):
        p.tap("Close models")
        time.sleep(1)
    need("early: the button names the pick", p.find("Sonnet 5", True))
    p.tap("Send message", exact=True, last=True)
    time.sleep(12)
    p.shot("early-waiting")
    log = lambda: open(os.environ["SCREENS"] + "/requests.log").read()
    need("early: the message waits on screen", p.find("Run this on Sonnet."))
    need("early: nothing went out without the pick", "ASKED early" not in log())
    p.close()
    urllib.request.urlopen(urllib.request.Request("http://127.0.0.1:28700/standin", json.dumps({"early": False}).encode(), method="POST"))
    chat("Settings on their way", "early-reopened")
    time.sleep(8)
    p.shot("early-sent")
    need("early: it ran on the pick, once", re.findall(r"ASKED early .*", log()) == ["ASKED early claude-code claude-sonnet-5"])


def nolist():
    chat("No model list", "nolist")
    p.tap("<field>", exact=True, last=True)
    p.type("x")
    p.tap("Opus 5", exact=True, last=True)
    time.sleep(3)
    p.shot("nolist-opened")
    if need("no list: the picker says so and offers Retry", p.find("Retry", True)):
        urllib.request.urlopen(urllib.request.Request("http://127.0.0.1:28700/standin", json.dumps({"nolist": False}).encode(), method="POST"))
        p.tap("Retry", exact=True)
        time.sleep(3)
        p.shot("nolist-retried")
        need("no list: Retry brings the models", p.find("Sonnet 5"))


def kept():
    chat("Model not offered", "kept")
    write("Use the smaller model for this one.", "kept")
    time.sleep(5)
    p.shot("kept-note")


def credits():
    chat("Needs credits", "credits")
    need("credits: the reason shows and nothing thinks", p.find("credits are needed") and not p.find("Thinking"))


def live():
    """The connection to an awake computer: open once, and what needs it can be used."""
    chat("Computer awake", "live")
    time.sleep(20)
    p.shot("live-after-20s")
    log = re.findall(r"^GATEWAY live .*$", open(os.environ["SCREENS"] + "/requests.log").read(), re.M)
    p.say(f"gateway: {log[:6]}")
    need("live: the connection opens and stays", log == ["GATEWAY live OPEN"])
    need("live: where a message came from is no text", p.find("Thanks. Anything left?") and not p.find("MessageSource"))
    p.tap("<field>", exact=True, last=True)
    p.type("half a")
    for time_ in (1, 2):
        drop("live")
        end, gone = time.time() + 12, 0
        while time.time() < end:
            rows = [r[0] for r in p.seen()]
            gone += not (any("half a" in r for r in rows) and "Computer awake" in rows and any("Anything left?" in r for r in rows))
        p.shot(f"live-after-drop-{time_}")
        need(f"live: drop {time_}: the chat, its messages and what was typed stay on screen", not gone)
        need(f"live: drop {time_}: the keyboard stays open", keyboard())
    log = re.findall(r"^GATEWAY live .*$", open(os.environ["SCREENS"] + "/requests.log").read(), re.M)
    need("live: it came back after each drop", log == ["GATEWAY live OPEN", "GATEWAY live DROPPED", "GATEWAY live CLOSED"] * 2 + ["GATEWAY live OPEN"])
    p.say(f"gateway: {log}")
    if keyboard():
        p.back()
    p.tap("Chat actions")
    p.shot("live-actions")
    for label in ("Changes", "Ask for approval"):
        near = button(label, "live-" + label.replace(" ", "-"))
        p.say(f"{label}: {near}")
        need(f"live: {label} can be used", near and all("enabled=true" in a for a in near if a[2] == "clickable=true") and any(a[2] == "clickable=true" for a in near))


def drop(chat):
    urllib.request.urlopen(urllib.request.Request("http://127.0.0.1:28700/standin", json.dumps({"drop": chat}).encode(), method="POST"))


def stopped():
    """Stop right after sending: the words stay, away and back too, and Retry gets the answer."""
    text = "Stop this before it starts, then say the word stick spelled backwards."
    chat("Stopped early", "stopped")
    write(text, "stopped")
    need("stopped: Stop shows", p.wait("Stop response", 15))
    p.tap("Stop response", exact=True)
    need("stopped: it says so", p.wait("Message stopped", 15))
    p.shot("stopped-said")
    p.tap("Back to chats", exact=True)
    time.sleep(2)
    p.shot("stopped-left")
    need("stopped: left the chat", not p.find("Back to chats"))
    p.tap("Stopped early")
    time.sleep(3)
    p.shot("stopped-back")
    need("stopped: back in the chat, the words are there with why and Retry", p.find(text, True) and p.find("Message stopped") and p.find("Retry", True))
    p.tap("Retry", exact=True, last=True)
    need("stopped: Retry gets an answer", p.wait("kcits", 25))
    p.shot("stopped-answered")
    need("stopped: the words show once and nothing asks for Retry", len({tuple(r[1]) for r in p.find(text, True)}) == 1 and not p.find("Message stopped") and not p.find("Retry", True))


def intern():
    chat("Audit the sitemap", "intern-headers")
    need("intern: names and no header", p.find("Release lead") and p.find("Audit titles finished") and not p.find("[Message from"))


def queue():
    acts = asked("/act")
    chat("Waiting messages", "queue")
    need("queue: both messages wait", len(p.find("Queued: ")) >= 2)
    p.tap("Queued: ")
    p.shot("queue-row-tapped")
    need("queue: one was taken back", asked("/act") > acts)


def outage():
    chat("Cloud out of order", "outage")
    write("Does this get through?", "outage")
    time.sleep(12)
    p.shot("outage-after-12s")
    need("outage: the message still shows", p.find("Does this get through?"))
    p.close()
    p.open()
    time.sleep(3)
    p.tap("Cloud out of order", 30)
    time.sleep(4)
    p.shot("outage-reopened")
    need("outage: it is there after opening the app again", p.find("Does this get through?"))


def deleted():
    chat("Computer deleted", "deleted-before")
    urllib.request.urlopen(urllib.request.Request("http://127.0.0.1:28700/standin", json.dumps({"gone": True}).encode(), method="POST"))
    time.sleep(18)
    p.shot("deleted-while-open")
    need("deleted: the open chat says so", p.find("no longer available"))
    write("Are you still there?", "deleted", leaves=False)
    time.sleep(5)
    p.shot("deleted-after-5s")
    need("deleted: the words are kept and the chat still says so", p.find("Are you still there?") and p.find("no longer available"))


shell("settings put system font_scale 1.0")
for part in (home, normal, longtext, neverran, picker, early, nolist, kept, credits, live, stopped, intern, queue, outage, deleted):
    step(part)
print("could not find:", p.problems)
print("covered:", len(covered), "- not covered:", missed or "none")
sys.exit(1 if missed or p.problems else 0)

"""Every state staging can't be made to show, one chat each, against standin.py."""
import json, time, urllib.request
from phone import Phone, seed, b64, shell
from standin import CHATS, HISTORY, INTERN_HISTORY

p = Phone()
seed({"account": {"access_token": f"e30.{b64({'sub': 'user_test', 'email': 'ada@zuse.invalid', 'exp': 4102444800})}.test",
                  "refresh_token": "test", "user": {"first_name": "Sam"}},
      "chats": {f"w-{c}|s-{c}": INTERN_HISTORY if c == "intern" else HISTORY for c in CHATS}})


def chat(title, name):
    p.close()
    p.open()
    p.wait("Never ran", 40)
    if not p.find(title):
        p.tap("Show ")
    p.tap(title)
    time.sleep(4)
    p.shot(name)


def write(text, name, send=True):
    p.tap("<field>", exact=True, last=True)
    p.type(text)
    p.shot(name + "-typed")
    if send:
        p.tap("Send message", exact=True, last=True)
        time.sleep(1)
        p.shot(name + "-just-sent")
        # The exact word: "Don't allow" holds it too.
        if p.find("Allow", True):
            p.tap("Allow", exact=True)
            time.sleep(1)
            p.shot(name + "-allowed")


def step(what):
    try:
        what()
    except Exception as error:
        p.say(f"STEP FAILED {what.__name__}: {error!r}")
        p.shot("failed-" + what.__name__)


def home():
    p.open()
    p.wait("Never ran", 40)
    p.shot("chats")


def normal():
    chat("Fix the login redirect", "chat")
    write("Please also check the sign-up page.", "asleep")
    time.sleep(6)
    p.shot("asleep-after-6s")


def neverran():
    chat("Never ran", "never-ran")
    p.swipe()
    p.shot("never-ran-end")
    p.tap("Dismiss", last=True)
    time.sleep(3)
    p.shot("never-ran-dismissed")
    p.tap("Retry", last=True)
    time.sleep(3)
    p.shot("never-ran-retried")


def kept():
    chat("Model not offered", "kept")
    p.tap("<field>", exact=True, last=True)
    time.sleep(4)  # the keyboard moves the button while it opens
    p.tap("Opus 5", exact=True, last=True)
    time.sleep(2)
    p.shot("kept-picker")
    p.tap("Haiku 5", last=True)
    time.sleep(1)
    p.shot("kept-picked")
    if not p.find("<field>", True):
        p.back()
    write("Use the smaller model for this one.", "kept")
    time.sleep(5)
    p.shot("kept-note")


def credits():
    chat("Needs credits", "credits")


def intern():
    chat("Audit the sitemap", "intern-headers")


def queue():
    chat("Waiting messages", "queue")
    p.tap("Queued messages")
    p.shot("queue-tapped")
    p.tap("Queued: ")
    p.shot("queue-row-tapped")


def outage():
    chat("Cloud out of order", "outage")
    write("Does this get through?", "outage")
    time.sleep(12)
    p.shot("outage-after-12s")
    p.close()
    p.open()
    time.sleep(3)
    p.tap("Cloud out of order", 30)
    time.sleep(4)
    p.shot("outage-reopened")


def deleted():
    chat("Computer deleted", "deleted-before")
    urllib.request.urlopen(urllib.request.Request("http://127.0.0.1:28700/standin", json.dumps({"gone": True}).encode(), method="POST"))
    time.sleep(18)
    p.shot("deleted-while-open")
    write("Are you still there?", "deleted")
    time.sleep(5)
    p.shot("deleted-after-5s")


shell("settings put system font_scale 1.0")
for part in (home, normal, neverran, kept, credits, intern, queue, outage, deleted):
    step(part)
print("could not find:", p.problems)
